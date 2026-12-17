//! Built-in cleanup and organise rules: automatic tags, duplicate groups and
//! suggestions. Works without any AI model.

use crate::model::{fmt_date, now, Action, Album, AlbumRule, Decision, Item, Kind, Library, PlanStep, Settings, Suggestion};
use chrono::Datelike;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

const DAY: i64 = 86_400;

/// Filename keywords (English and Dutch) that place a document in a category.
const DOC_CATEGORIES: &[(&str, &[&str])] = &[
    ("Finance", &["invoice", "factuur", "receipt", "bon", "nota", "bank", "afschrift", "statement", "payment", "betaling"]),
    ("Tax", &["tax", "belasting", "aangifte", "btw", "vat"]),
    ("Income", &["salary", "payslip", "loonstrook", "salaris", "jaaropgaaf"]),
    ("Contracts", &["contract", "agreement", "overeenkomst", "lease", "huur", "polis", "policy", "insurance", "verzekering"]),
    ("Health", &["medical", "huisarts", "ziekenhuis", "hospital", "doctor", "prescription", "recept", "zorg"]),
    ("Travel", &["ticket", "boarding", "booking", "reservation", "hotel", "itinerary", "flight", "vlucht"]),
    ("Work", &["cv", "resume", "sollicitatie", "application", "meeting", "report", "rapport", "presentation"]),
    ("Manuals", &["manual", "handleiding", "guide", "instructions", "warranty", "garantie"]),
    ("Home", &["energie", "energy", "gas", "water", "electric", "internet", "hypotheek", "mortgage"]),
    ("School", &["diploma", "certificate", "certificaat", "school", "study", "studie", "cijferlijst"]),
];

pub fn doc_category(item: &Item) -> Option<&'static str> {
    let name = item.name().to_lowercase();
    let words: Vec<&str> = name
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    for (cat, keys) in DOC_CATEGORIES {
        for k in *keys {
            // Short keys must match a whole word ("bon", "cv"); longer ones may be part of one.
            let hit = if k.len() <= 3 { words.contains(k) } else { name.contains(k) };
            if hit {
                return Some(cat);
            }
        }
    }
    None
}

fn in_downloads(p: &Path) -> bool {
    p.components().any(|c| {
        let s = c.as_os_str().to_string_lossy().to_lowercase();
        s == "downloads" || s == "download" || s == "overige downloads"
    })
}

fn is_installer(p: &Path) -> bool {
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    matches!(ext.as_str(), "dmg" | "pkg" | "exe" | "msi" | "apk" | "deb" | "rpm" | "iso")
}

fn month_name(m: u32) -> &'static str {
    ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"]
        [(m.clamp(1, 12) - 1) as usize]
}

/// Recompute automatic tags for one item.
pub fn auto_tags(it: &mut Item, s: &Settings) {
    let mut t = std::collections::BTreeSet::new();
    t.insert(it.kind.label().to_lowercase());
    if let Some(d) = chrono::DateTime::from_timestamp(it.date(), 0) {
        if d.year() > 1971 {
            t.insert(d.year().to_string());
        }
    }
    if let Some(cam) = &it.camera {
        t.insert(cam.clone());
    }
    if it.kind == Kind::Photo {
        if it.is_screenshot {
            t.insert("screenshot".into());
        }
        if let Some(sh) = it.sharpness {
            if sh < s.blur_threshold {
                t.insert("blurry".into());
            }
        }
        if let Some(b) = it.brightness {
            if b < s.dark_threshold {
                t.insert("dark".into());
            }
        }
        if it.width > 0 && it.height > 0 {
            let r = it.width as f32 / it.height as f32;
            t.insert(if r > 2.0 { "panorama" } else if r < 0.9 { "portrait" } else { "landscape" }.into());
        }
    }
    if it.kind == Kind::Video && it.size > s.large_video_mb * 1024 * 1024 {
        t.insert("large".into());
    } else if it.size > 1024 * 1024 * 1024 {
        t.insert("large".into());
    }
    if it.kind == Kind::Document {
        if let Some(c) = doc_category(it) {
            t.insert(c.to_lowercase());
        }
        if let Some(ext) = it.path.extension().and_then(|e| e.to_str()) {
            t.insert(ext.to_lowercase());
        }
    }
    if in_downloads(&it.path) {
        t.insert("downloads".into());
    }
    if let Some(o) = &it.origin {
        t.insert("phone".into());
        t.insert(o.device_name.clone());
    }
    if it.dup_group.is_some() {
        t.insert("duplicate".into());
    }
    it.auto_tags = t;
}

struct Dsu(Vec<usize>);
impl Dsu {
    fn find(&mut self, x: usize) -> usize {
        let mut r = x;
        while self.0[r] != r {
            r = self.0[r];
        }
        let mut c = x;
        while self.0[c] != r {
            let n = self.0[c];
            self.0[c] = r;
            c = n;
        }
        r
    }
    fn union(&mut self, a: usize, b: usize) {
        let (a, b) = (self.find(a), self.find(b));
        if a != b {
            self.0[b] = a;
        }
    }
}

/// Group exact copies (same fingerprint) and near-identical photos (similar
/// perceptual hash). Returns groups of item indexes with 2+ members.
fn duplicate_groups(items: &[Item]) -> Vec<Vec<usize>> {
    let mut dsu = Dsu((0..items.len()).collect());
    let mut by_fp: HashMap<&str, usize> = HashMap::new();
    for (i, it) in items.iter().enumerate() {
        if it.size == 0 {
            continue;
        }
        if let Some(fp) = &it.fingerprint {
            if let Some(&j) = by_fp.get(fp.as_str()) {
                dsu.union(j, i);
            } else {
                by_fp.insert(fp, i);
            }
        }
    }
    let photos: Vec<(usize, u64)> = items
        .iter()
        .enumerate()
        .filter(|(_, it)| it.kind == Kind::Photo && !it.is_screenshot)
        .filter_map(|(i, it)| it.phash.map(|h| (i, h)))
        .collect();
    for a in 0..photos.len() {
        for b in a + 1..photos.len() {
            if (photos[a].1 ^ photos[b].1).count_ones() <= 4 {
                // Only call photos near-identical when they were also taken close together,
                // so two different pictures of a plain sky don't get grouped.
                let (ia, ib) = (photos[a].0, photos[b].0);
                if (items[ia].date() - items[ib].date()).abs() <= 3 * DAY {
                    dsu.union(ia, ib);
                }
            }
        }
    }
    let mut groups: HashMap<usize, Vec<usize>> = HashMap::new();
    for i in 0..items.len() {
        let r = dsu.find(i);
        groups.entry(r).or_default().push(i);
    }
    groups.into_values().filter(|g| g.len() > 1).collect()
}

fn quality_score(it: &Item) -> f64 {
    let px = (it.width as f64 * it.height as f64).max(1.0);
    let sharp = it.sharpness.unwrap_or(100.0) as f64;
    let mut s = px.ln() * 10.0 + sharp.max(1.0).ln() * 6.0 + (it.size as f64).max(1.0).ln();
    if it.favourite {
        s += 1000.0;
    }
    s += it.tags.len() as f64 * 5.0;
    // Prefer the original over files named like copies ("x copy.jpg", "x (1).jpg", "x-1.jpg").
    let stem = it.path.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
    if stem.contains("copy") || stem.contains("kopie") || stem.ends_with(')') || stem.ends_with("-1") {
        s -= 50.0;
    }
    if it.decision == Decision::Keep {
        s += 500.0;
    }
    s
}

/// Where "organise" would put an item, or None if it is already there.
pub fn organise_target(it: &Item, s: &Settings) -> Option<PathBuf> {
    let root = s.organise_root.as_ref()?;
    let d = chrono::DateTime::from_timestamp(it.date(), 0)?.with_timezone(&chrono::Local);
    let year = d.year().to_string();
    let dir = match it.kind {
        Kind::Photo => {
            if it.is_screenshot {
                root.join("Screenshots").join(&year)
            } else if s.photo_pattern_month {
                root.join("Photos").join(&year).join(format!("{:02} {}", d.month(), month_name(d.month())))
            } else {
                root.join("Photos").join(&year)
            }
        }
        Kind::Video => root.join("Videos").join(&year),
        Kind::Document => root.join("Documents").join(doc_category(it).unwrap_or("Other")).join(&year),
        Kind::Audio => root.join("Audio"),
        Kind::Archive => root.join("Archives"),
        Kind::Other => return None,
    };
    let parent = it.path.parent()?;
    if parent == dir {
        return None;
    }
    Some(dir.join(it.path.file_name()?))
}

/// Recompute tags, duplicate groups and suggestions for the whole library.
pub fn analyse(lib: &mut Library) {
    let s = lib.settings.clone();
    let t_now = now();
    for it in lib.items.iter_mut() {
        it.dup_group = None;
    }
    let groups = duplicate_groups(&lib.items);
    let mut dup_best: HashMap<usize, usize> = HashMap::new();
    for g in &groups {
        let best = *g
            .iter()
            .max_by(|&&a, &&b| quality_score(&lib.items[a]).total_cmp(&quality_score(&lib.items[b])))
            .unwrap();
        let gid = lib.items[best].id;
        for &i in g {
            lib.items[i].dup_group = Some(gid);
            if i != best {
                dup_best.insert(i, best);
            }
        }
    }

    let names: Vec<(String, bool)> = lib
        .items
        .iter()
        .map(|i| (i.name(), i.fingerprint.is_some()))
        .collect();

    for idx in 0..lib.items.len() {
        let best = dup_best.get(&idx).copied();
        let best_info = best.map(|b| {
            let bi = &lib.items[b];
            (names[b].0.clone(), bi.fingerprint == lib.items[idx].fingerprint, bi.width, bi.height)
        });
        let it = &mut lib.items[idx];
        auto_tags(it, &s);
        if it.demo {
            continue;
        }
        if matches!(&it.suggestion, Some(sg) if sg.source == "ai") {
            if it.decision == Decision::Keep {
                it.suggestion = None;
            }
            continue;
        }
        it.suggestion = None;
        if it.decision == Decision::Keep {
            continue;
        }
        let mut trash: Vec<(String, f32)> = Vec::new();
        let age_days = (t_now - it.date()) / DAY;

        if it.size == 0 {
            trash.push(("Empty file (0 bytes)".into(), 0.9));
        }
        if let Some((name, exact, w, h)) = &best_info {
            if *exact {
                trash.push((format!("Exact copy of \"{name}\""), 0.9));
            } else {
                trash.push((format!("Almost the same as \"{name}\" ({w}x{h}), which looks better"), 0.7));
            }
        }
        if it.kind == Kind::Photo {
            if let Some(sh) = it.sharpness {
                if sh < s.blur_threshold * 0.5 {
                    trash.push(("Very blurry".into(), 0.65));
                } else if sh < s.blur_threshold {
                    trash.push(("Looks blurry".into(), 0.45));
                }
            }
            if let Some(b) = it.brightness {
                if b < s.dark_threshold {
                    trash.push(("Almost black: probably taken by accident".into(), 0.6));
                }
            }
            if it.is_screenshot && age_days > 90 {
                trash.push((format!("Screenshot from {}, older than 3 months", fmt_date(it.date())), 0.5));
            }
            if !it.is_screenshot && it.width > 0 && it.width.max(it.height) < 200 {
                trash.push(("Tiny picture (icon or thumbnail)".into(), 0.4));
            }
        }
        if is_installer(&it.path) && in_downloads(&it.path) && age_days > 30 {
            trash.push(("Installer in Downloads you have probably used already".into(), 0.7));
        }
        if it.kind == Kind::Other && in_downloads(&it.path) && age_days > s.old_download_days {
            let ext = it.path.extension().and_then(|e| e.to_str()).unwrap_or("");
            if matches!(ext, "tmp" | "part" | "crdownload" | "download" | "log") {
                trash.push(("Unfinished or temporary download".into(), 0.8));
            }
        }

        if !trash.is_empty() {
            let confidence = trash.iter().map(|t| t.1).fold(0.0, f32::max);
            it.suggestion = Some(Suggestion {
                action: Action::Trash,
                reasons: trash.into_iter().map(|t| t.0).collect(),
                confidence,
                source: "rules".into(),
            });
            continue;
        }

        if let Some(to) = organise_target(it, &s) {
            let mut reasons = Vec::new();
            match it.kind {
                Kind::Photo | Kind::Video => {
                    let src = if it.taken.is_some() { "taken" } else { "dated" };
                    reasons.push(format!("Sort by date: {src} {}", fmt_date(it.date())));
                }
                Kind::Document => match doc_category(it) {
                    Some(c) => reasons.push(format!("Looks like a {} document", c.to_lowercase())),
                    None => reasons.push("Collect documents by year".into()),
                },
                _ => reasons.push(format!("Keep {} files together", it.kind.label().to_lowercase())),
            }
            if in_downloads(&it.path) && age_days > s.old_download_days {
                reasons.push(format!("Has been in Downloads for {} days", age_days));
            }
            it.suggestion = Some(Suggestion {
                action: Action::Move { to },
                reasons,
                confidence: 0.8,
                source: "rules".into(),
            });
        }
    }
    let _ = names;
    plan_refresh(lib);
}

// ---------------------------------------------------------------- albums and tags

/// Tags that are about how a file is, not what is in it; these never become albums.
const TECHNICAL: &[&str] = &[
    "blurry", "dark", "large", "screenshot", "landscape", "portrait", "phone", "duplicate", "old download", "empty", "video",
    "document", "downloads", "selfie",
];

/// Different words for the same subject (English and Dutch), mapped to one key.
const SYNONYMS: &[(&str, &str)] = &[
    ("dog", "pets"), ("dogs", "pets"), ("cat", "pets"), ("cats", "pets"), ("puppy", "pets"), ("kitten", "pets"), ("pet", "pets"),
    ("hond", "pets"), ("kat", "pets"), ("huisdier", "pets"), ("huisdieren", "pets"),
    ("strand", "beach"), ("zee", "beach"), ("sea", "beach"),
    ("eten", "food"), ("meal", "food"), ("dinner", "food"),
    ("bon", "receipt"), ("bonnetje", "receipt"), ("kassabon", "receipt"), ("receipts", "receipt"),
    ("familie", "family"), ("vrienden", "friends"), ("friend", "friends"),
    ("vakantie", "holiday"), ("vacation", "holiday"), ("holidays", "holiday"), ("trip", "holiday"),
    ("bergen", "mountains"), ("mountain", "mountains"), ("berg", "mountains"),
    ("stad", "city"), ("natuur", "nature"), ("feest", "party"), ("zonsondergang", "sunset"),
];

/// The key two spellings of one tag share: lower case, no accents, singular, synonyms folded.
pub fn tag_key(t: &str) -> String {
    let mut k: String = t
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'ä' | 'â' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            '_' | '-' => ' ',
            c => c,
        })
        .collect();
    if let Some((_, to)) = SYNONYMS.iter().find(|(f, _)| *f == k) {
        return to.to_string();
    }
    if k.len() > 4 && k.ends_with('s') && !k.ends_with("ss") {
        let single = k[..k.len() - 1].to_string();
        if let Some((_, to)) = SYNONYMS.iter().find(|(f, _)| *f == single) {
            return to.to_string();
        }
        k = single;
    }
    k
}

fn title_case(t: &str) -> String {
    let mut c = t.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

fn has_key(it: &Item, key: &str) -> bool {
    it.all_tags().any(|t| tag_key(t) == key)
}

/// Which files a rule takes in.
pub fn rule_matches(rule: &AlbumRule, it: &Item) -> bool {
    match rule {
        AlbumRule::Tag(t) => has_key(it, &tag_key(t)),
        AlbumRule::Event { start, end } => it.kind == Kind::Photo && !it.is_screenshot && (*start..=*end).contains(&it.date()),
    }
}

/// Smallest number of files before a subject or trip gets its own album.
pub const MIN_ALBUM: usize = 4;

/// Work out which albums and tags already exist and should be linked, which
/// need new files added and which should be made. Nothing is changed here.
pub fn plan_albums(lib: &Library) -> Vec<PlanStep> {
    let mut plan = Vec::new();
    let live = |it: &&Item| !it.phone_delete;

    // 1. One spelling per tag: the most used spelling of the person's own tags wins.
    let mut spellings: BTreeMap<String, BTreeMap<String, Vec<u64>>> = BTreeMap::new();
    for it in lib.items.iter().filter(live) {
        for t in &it.tags {
            spellings.entry(tag_key(t)).or_default().entry(t.clone()).or_default().push(it.id);
        }
    }
    for forms in spellings.values() {
        if forms.len() < 2 {
            continue;
        }
        let to = forms.iter().max_by(|a, b| a.1.len().cmp(&b.1.len()).then(b.0.cmp(a.0))).unwrap().0.clone();
        for (from, items) in forms {
            if *from != to {
                plan.push(PlanStep::LinkTag { from: from.clone(), to: to.clone(), items: items.clone() });
            }
        }
    }

    // 2. Albums that already exist.
    let mut covered_keys: Vec<String> = Vec::new();
    let mut linked: BTreeSet<u64> = BTreeSet::new();
    let mut covered_events: Vec<(i64, i64)> = Vec::new();
    for a in &lib.albums {
        let rule = a.rule.clone().or_else(|| {
            let key = tag_key(&a.name);
            let exists = lib.items.iter().any(|i| has_key(i, &key));
            (exists && !TECHNICAL.contains(&key.as_str())).then(|| AlbumRule::Tag(key))
        });
        let Some(rule) = rule else { continue };
        linked.insert(a.id);
        match &rule {
            AlbumRule::Tag(t) => covered_keys.push(tag_key(t)),
            AlbumRule::Event { start, end } => covered_events.push((*start, *end)),
        }
        let add: Vec<u64> = lib.items.iter().filter(live).filter(|i| rule_matches(&rule, i) && !a.items.contains(&i.id)).map(|i| i.id).collect();
        if a.rule.is_some() {
            if !add.is_empty() {
                plan.push(PlanStep::UpdateAlbum { album: a.id, add });
            }
        } else {
            plan.push(PlanStep::LinkAlbum { album: a.id, rule, add });
        }
    }

    // 3. Trips and events: many photos close together in time.
    let mut photos: Vec<&Item> = lib.items.iter().filter(live).filter(|i| i.kind == Kind::Photo && !i.is_screenshot && i.taken.is_some()).collect();
    photos.sort_by_key(|i| i.date());
    let mut clusters: Vec<Vec<&Item>> = Vec::new();
    for it in photos {
        match clusters.last_mut() {
            Some(c) if it.date() - c.last().unwrap().date() < 12 * 3600 => c.push(it),
            _ => clusters.push(vec![it]),
        }
    }
    for c in clusters.into_iter().filter(|c| c.len() >= MIN_ALBUM * 2) {
        let (start, end) = (c[0].date(), c.last().unwrap().date());
        // An album that already holds most of these photos is the same event.
        let ids: BTreeSet<u64> = c.iter().map(|i| i.id).collect();
        if covered_events.iter().any(|(s, e)| *s <= end && start <= *e) {
            continue;
        }
        let rule = AlbumRule::Event { start: start - 3600, end: end + 3600 };
        // An album without a rule that already holds a good part of these photos is this event.
        if let Some(a) = lib.albums.iter().find(|a| !linked.contains(&a.id) && a.items.intersection(&ids).count() * 10 >= ids.len() * 4) {
            linked.insert(a.id);
            let add: Vec<u64> = ids.iter().copied().filter(|i| !a.items.contains(i)).collect();
            plan.push(PlanStep::LinkAlbum { album: a.id, rule, add });
            continue;
        }
        if lib.albums.iter().any(|a| a.items.intersection(&ids).count() * 10 >= ids.len() * 6) {
            continue;
        }
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for it in &c {
            for t in it.all_tags() {
                let k = tag_key(t);
                if !TECHNICAL.contains(&k.as_str()) && !k.chars().all(|ch| ch.is_ascii_digit()) && it.camera.as_deref().map(|cam| tag_key(cam) != k).unwrap_or(true) {
                    *counts.entry(k).or_default() += 1;
                }
            }
        }
        let topic = counts.into_iter().max_by_key(|x| x.1).map(|x| title_case(&x.0)).unwrap_or_else(|| "Photos".into());
        let (d0, d1) = (fmt_date(start), fmt_date(end));
        let when = if d0 == d1 { d0 } else { format!("{d0} to {d1}") };
        plan.push(PlanStep::CreateAlbum {
            name: format!("{topic}, {when}"),
            rule,
            items: ids.into_iter().collect(),
        });
    }

    // 4. Subjects that deserve an album: a tag on enough files without one yet.
    let mut by_key: BTreeMap<String, (String, Vec<u64>)> = BTreeMap::new();
    for it in lib.items.iter().filter(live) {
        for t in it.all_tags() {
            let k = tag_key(t);
            let e = by_key.entry(k).or_insert_with(|| (t.clone(), vec![]));
            if !e.1.contains(&it.id) {
                e.1.push(it.id);
            }
        }
    }
    let cameras: BTreeSet<String> = lib.items.iter().filter_map(|i| i.camera.as_deref()).map(tag_key).collect();
    for (k, (shown, items)) in by_key {
        let technical = TECHNICAL.contains(&k.as_str()) || k.chars().all(|c| c.is_ascii_digit()) || cameras.contains(&k);
        let phone_name = lib.items.iter().any(|i| i.origin.as_ref().map(|o| tag_key(&o.device_name) == k).unwrap_or(false));
        if technical || phone_name || items.len() < MIN_ALBUM || covered_keys.contains(&k) {
            continue;
        }
        let name = title_case(lib.settings.tag_aliases.get(&k).map(String::as_str).unwrap_or(&shown));
        plan.push(PlanStep::CreateAlbum { name, rule: AlbumRule::Tag(k), items });
    }
    plan
}

/// Carry out plan steps. Returns how many files were added to albums.
pub fn apply_plan(lib: &mut Library, steps: &[PlanStep]) -> usize {
    let mut added = 0;
    for step in steps {
        match step {
            PlanStep::CreateAlbum { name, rule, items } => {
                let id = lib.new_id();
                added += items.len();
                lib.albums.push(Album { id, name: name.clone(), items: items.iter().copied().collect(), rule: Some(rule.clone()) });
            }
            PlanStep::UpdateAlbum { album, add } => {
                if let Some(a) = lib.albums.iter_mut().find(|a| a.id == *album) {
                    added += add.len();
                    a.items.extend(add.iter().copied());
                }
            }
            PlanStep::LinkAlbum { album, rule, add } => {
                if let Some(a) = lib.albums.iter_mut().find(|a| a.id == *album) {
                    added += add.len();
                    a.rule = Some(rule.clone());
                    a.items.extend(add.iter().copied());
                }
            }
            PlanStep::LinkTag { from, to, items } => {
                for id in items {
                    if let Some(it) = lib.item_mut(*id) {
                        if it.tags.remove(from) {
                            it.tags.insert(to.clone());
                        }
                    }
                }
                lib.settings.tag_aliases.insert(from.to_lowercase(), to.clone());
            }
        }
    }
    added
}

/// Work the plan out again; apply it straight away when the person chose that.
pub fn plan_refresh(lib: &mut Library) {
    lib.plan = plan_albums(lib);
    if lib.settings.auto_albums && !lib.plan.is_empty() {
        let steps = std::mem::take(&mut lib.plan);
        apply_plan(lib, &steps);
        lib.plan = plan_albums(lib);
    }
}

/// One line describing a step, for the plan page.
pub fn describe(lib: &Library, step: &PlanStep) -> (String, String) {
    let album_name = |id: &u64| lib.albums.iter().find(|a| a.id == *id).map(|a| a.name.clone()).unwrap_or_default();
    let rule_text = |r: &AlbumRule| match r {
        AlbumRule::Tag(t) => format!("every file tagged \"{t}\""),
        AlbumRule::Event { start, end } => format!("photos taken {} to {}", fmt_date(*start), fmt_date(*end)),
    };
    match step {
        PlanStep::CreateAlbum { name, rule, items } => (format!("Create album \"{name}\""), format!("{} file(s): {}", items.len(), rule_text(rule))),
        PlanStep::UpdateAlbum { album, add } => (format!("Update album \"{}\"", album_name(album)), format!("Add {} new matching file(s)", add.len())),
        PlanStep::LinkAlbum { album, rule, add } => (
            format!("Link album \"{}\"", album_name(album)),
            if add.is_empty() { format!("Keep it up to date with {}", rule_text(rule)) } else { format!("Keep it up to date with {}; adds {} file(s) now", rule_text(rule), add.len()) },
        ),
        PlanStep::LinkTag { from, to, items } => (format!("Link tag \"{from}\" to \"{to}\""), format!("Same subject; {} file(s) get the tag \"{to}\"", items.len())),
    }
}

/// Files a step is about (for previews).
pub fn step_items(step: &PlanStep) -> &[u64] {
    match step {
        PlanStep::CreateAlbum { items, .. } | PlanStep::LinkTag { items, .. } => items,
        PlanStep::UpdateAlbum { add, .. } | PlanStep::LinkAlbum { add, .. } => add,
    }
}
