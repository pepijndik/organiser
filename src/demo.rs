//! Sample library so the app can be explored without touching real files.

use crate::model::{Action, Album, Item, Kind, Library, Suggestion};
use std::path::PathBuf;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn f(&mut self) -> f32 {
        (self.next() % 10_000) as f32 / 10_000.0
    }
}

pub fn library() -> Library {
    let mut lib = Library { is_demo: true, ..Default::default() };
    lib.roots = vec![PathBuf::from("/Sample/Pictures"), PathBuf::from("/Sample/Downloads")];
    lib.settings.organise_root = Some(PathBuf::from("/Sample/Organised"));
    let mut r = Rng(0x9e3779b97f4a7c15);
    let base = 1_700_000_000i64;
    let cameras = ["iPhone 15 Pro", "Pixel 8", "Canon EOS R6"];
    let places = ["beach", "city", "nature", "food", "family", "pets", "mountains", "party"];

    let add = |lib: &mut Library, it: Item| {
        lib.items.push(it);
    };

    let mut weekend = Vec::new();
    for n in 0..34u64 {
        let id = lib.new_id();
        let mut taken = base + (r.next() % (900 * 86_400)) as i64;
        // A weekend away: photos a few hours apart.
        if (20..31).contains(&n) {
            taken = base + 500 * 86_400 + (n as i64 - 20) * 9_000;
        }
        let blurry = n % 11 == 5;
        let dark = n % 13 == 7;
        let shot = n % 9 == 4;
        let (w, h) = if shot { (1179, 2556) } else if n % 4 == 1 { (3024, 4032) } else { (4032, 3024) };
        let name = if shot { format!("Screenshot {}.png", 100 + n) } else { format!("IMG_{:04}.jpg", 2100 + n * 7) };
        let mut it = blank(id, PathBuf::from("/Sample/Pictures").join(name), Kind::Photo);
        it.taken = Some(taken);
        it.modified = taken;
        it.width = w;
        it.height = h;
        it.size = 1_800_000 + r.next() % 3_500_000;
        it.camera = if shot { None } else { Some(cameras[(n % 3) as usize].into()) };
        it.sharpness = Some(if blurry { 18.0 } else { 120.0 + r.f() * 400.0 });
        it.brightness = Some(if dark { 0.05 } else { 0.35 + r.f() * 0.4 });
        it.is_screenshot = shot;
        it.demo_hue = r.f();
        it.fingerprint = Some(format!("demo-{n}"));
        if n % 3 == 0 {
            it.tags.insert(places[(n as usize / 3) % places.len()].into());
        }
        if n % 7 == 0 {
            it.favourite = true;
        }
        if (20..31).contains(&n) && !shot {
            if n < 26 {
                weekend.push(id);
            }
            if n % 2 == 0 {
                it.tags.insert(if n == 24 { "Beach".into() } else if n == 26 { "strand".into() } else { "beach".into() });
            }
        }
        if n % 5 == 2 {
            it.tags.insert(if n == 17 { "Dog".into() } else { "pets".into() });
        }
        if n == 1 {
            it.ai_caption = Some("Two friends laughing on a sunny beach at sunset".into());
            it.tags.insert("friends".into());
            it.tags.insert("sunset".into());
        }
        add(&mut lib, it);
    }
    // Near-identical burst shots and an exact copy.
    let src: Vec<Item> = lib.items.iter().filter(|i| [2u64, 3, 9].contains(&i.id)).cloned().collect();
    for (k, s) in src.into_iter().enumerate() {
        let id = lib.new_id();
        let mut it = s.clone();
        it.id = id;
        it.favourite = false;
        it.tags.clear();
        it.path = s.path.with_file_name(format!("{} copy.jpg", s.path.file_stem().unwrap().to_string_lossy()));
        if k == 0 {
            it.sharpness = Some(40.0);
        }
        add(&mut lib, it);
    }

    for (n, (name, days)) in [("Holiday clip.mov", 200), ("Birthday party.mp4", 420), ("Drone flight.mp4", 30)].iter().enumerate() {
        let id = lib.new_id();
        let mut it = blank(id, PathBuf::from("/Sample/Pictures").join(name), Kind::Video);
        it.modified = base + days * 86_400;
        it.size = [380, 1240, 2900][n] * 1024 * 1024;
        it.demo_hue = 0.55 + n as f32 * 0.12;
        add(&mut lib, it);
    }

    let docs = [
        ("Invoice March 2024.pdf", 410),
        ("Huurcontract 2023.pdf", 700),
        ("Boarding pass AMS.pdf", 160),
        ("Payslip June.pdf", 230),
        ("Washing machine manual.pdf", 900),
        ("Notes.txt", 20),
        ("Tax return 2023.pdf", 330),
        ("Zoom installer.dmg", 120),
        ("Budget.xlsx", 60),
    ];
    for (name, days) in docs {
        let id = lib.new_id();
        let kind = Kind::from_path(&PathBuf::from(name));
        let mut it = blank(id, PathBuf::from("/Sample/Downloads").join(name), kind);
        it.modified = base + (900 - days) * 86_400;
        it.size = 80_000 + (days as u64 * 3_000);
        it.demo_hue = 0.1;
        add(&mut lib, it);
    }

    crate::rules::analyse(&mut lib);

    // Hand-made suggestions that show what the rules and the AI produce.
    let ids: Vec<u64> = lib.items.iter().map(|i| i.id).collect();
    let settings = lib.settings.clone();
    for id in ids {
        let it = lib.item_mut(id).unwrap();
        let mut reasons = Vec::new();
        let mut conf = 0.0f32;
        if it.dup_group.is_some() && it.name().contains("copy") {
            reasons.push("Almost the same as the original, which is sharper".to_string());
            conf = 0.7;
        }
        if it.auto_tags.contains("blurry") {
            reasons.push("Very blurry".into());
            conf = conf.max(0.65);
        }
        if it.auto_tags.contains("dark") {
            reasons.push("Almost black: probably taken by accident".into());
            conf = conf.max(0.6);
        }
        if it.is_screenshot {
            reasons.push("Screenshot older than 3 months".into());
            conf = conf.max(0.5);
        }
        if it.name().ends_with(".dmg") {
            reasons.push("Installer in Downloads you have probably used already".into());
            conf = 0.7;
        }
        if !reasons.is_empty() {
            it.suggestion = Some(Suggestion { action: Action::Trash, reasons, confidence: conf, source: "rules".into() });
        } else if let Some(to) = crate::rules::organise_target(it, &settings) {
            let reason = match it.kind {
                Kind::Document => match crate::rules::doc_category(it) {
                    Some(c) => format!("Looks like a {} document", c.to_lowercase()),
                    None => "Collect documents by year".into(),
                },
                _ => format!("Sort by date: taken {}", crate::model::fmt_date(it.date())),
            };
            it.suggestion = Some(Suggestion { action: Action::Move { to }, reasons: vec![reason], confidence: 0.8, source: "rules".into() });
        }
    }
    if let Some(it) = lib.items.iter_mut().find(|i| i.id == 12) {
        it.ai_caption = Some("A photo of a parking garage level sign".into());
        it.suggestion = Some(Suggestion {
            action: Action::Trash,
            reasons: vec!["AI: photo of temporary information (parking spot)".into()],
            confidence: 0.75,
            source: "ai".into(),
        });
    }

    // Photos that were copied from a sample phone; a few are already agreed to go.
    let mut marked = 0;
    for it in lib.items.iter_mut().filter(|i| i.kind == Kind::Photo && (i.camera.as_deref() == Some("Pixel 8") || i.is_screenshot)) {
        it.origin = Some(crate::model::PhoneOrigin {
            device_id: "sample-pixel".into(),
            device_name: "Sample Pixel 8".into(),
            storage_id: 1,
            phone_path: format!("DCIM/Camera/{}", it.name()),
            size: it.size,
        });
        it.auto_tags.insert("phone".into());
        it.auto_tags.insert("Sample Pixel 8".into());
        if marked < 4 && matches!(it.suggestion.as_ref().map(|s| &s.action), Some(Action::Trash)) {
            it.phone_delete = true;
            it.suggestion = None;
            marked += 1;
        }
    }

    let fav: Vec<u64> = lib.items.iter().filter(|i| i.kind == Kind::Photo && !i.is_screenshot).map(|i| i.id).collect();
    let a1 = lib.new_id();
    lib.albums.push(Album { id: a1, name: "Summer holiday".into(), items: weekend.iter().copied().collect(), rule: None });
    let a2 = lib.new_id();
    lib.albums.push(Album { id: a2, name: "Family".into(), items: fav.iter().skip(6).step_by(3).copied().collect(), rule: None });
    let a3 = lib.new_id();
    let docs: Vec<u64> = lib.items.iter().filter(|i| i.kind == Kind::Document).map(|i| i.id).take(4).collect();
    lib.albums.push(Album { id: a3, name: "Important papers".into(), items: docs.into_iter().collect(), rule: None });
    lib.last_scan = Some(crate::model::now());
    crate::rules::plan_refresh(&mut lib);
    lib
}

fn blank(id: u64, path: PathBuf, kind: Kind) -> Item {
    Item {
        id,
        path,
        kind,
        size: 0,
        modified: 0,
        taken: None,
        width: 0,
        height: 0,
        camera: None,
        phash: None,
        fingerprint: None,
        sharpness: None,
        brightness: None,
        is_screenshot: false,
        auto_tags: Default::default(),
        tags: Default::default(),
        favourite: false,
        decision: Default::default(),
        suggestion: None,
        ai_caption: None,
        ai_by: None,
        thumb: None,
        dup_group: None,
        origin: None,
        phone_delete: false,
        demo: true,
        demo_hue: 0.0,
    }
}
