//! Full run over the sample library: suggestions, duplicates, phone marks,
//! album and tag planning, applying and undoing, stopping a scan, moving the
//! working data, and drawing every screen and animation.

use organiser::model::{Action, AlbumRule, Kind, Library, PlanStep};
use organiser::{demo, ops, rules, scan, storage};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

/// Tests here share one private data folder and run one at a time.
fn setup() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    let g = LOCK.get_or_init(|| Mutex::new(())).lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("organiser-sample-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_var("ORGANISER_DATA_DIR", &dir);
    g
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("organiser-sample-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn sample_library_has_every_kind_of_suggestion() {
    let _g = setup();
    let lib = demo::library();
    assert!(lib.items.len() >= 40, "{} items", lib.items.len());
    let trash = lib.items.iter().filter(|i| i.needs_review() && matches!(i.suggestion.as_ref().map(|s| &s.action), Some(Action::Trash))).count();
    let moves = lib.items.iter().filter(|i| i.needs_review() && matches!(i.suggestion.as_ref().map(|s| &s.action), Some(Action::Move { .. }))).count();
    assert!(trash >= 5, "clean-up suggestions: {trash}");
    assert!(moves >= 10, "organise suggestions: {moves}");
    assert!(lib.items.iter().any(|i| i.dup_group.is_some()), "duplicates found");
    assert!(lib.items.iter().any(|i| i.is_screenshot));
    assert!(lib.items.iter().any(|i| i.has_tag("blurry")));
    assert!(lib.items.iter().any(|i| i.kind == Kind::Video));
    assert!(lib.items.iter().any(|i| i.suggestion.as_ref().map(|s| s.source == "ai").unwrap_or(false)), "an AI suggestion");
    // Every removal suggestion says why.
    for it in &lib.items {
        if let Some(s) = &it.suggestion {
            assert!(!s.reasons.is_empty(), "{} has a suggestion without a reason", it.name());
        }
    }
    // Duplicate groups keep exactly one best copy.
    let groups: std::collections::BTreeSet<u64> = lib.items.iter().filter_map(|i| i.dup_group).collect();
    for g in groups {
        assert!(lib.items.iter().any(|i| i.id == g && i.dup_group == Some(g)), "group {g} has its best copy");
    }
    // Phone items waiting to be deleted are not asked about again.
    let waiting: Vec<_> = lib.items.iter().filter(|i| i.phone_delete).collect();
    assert_eq!(waiting.len(), 4);
    assert!(waiting.iter().all(|i| i.origin.is_some() && !i.needs_review()));
}

#[test]
fn tag_keys_join_spellings_and_languages() {
    assert_eq!(rules::tag_key("Beach"), "beach");
    assert_eq!(rules::tag_key("strand"), "beach");
    assert_eq!(rules::tag_key("Dogs"), "pets");
    assert_eq!(rules::tag_key("hond"), "pets");
    assert_eq!(rules::tag_key("Bonnetje"), "receipt");
    assert_eq!(rules::tag_key("mountains"), "mountains");
    assert_eq!(rules::tag_key("Café"), "cafe");
    assert_eq!(rules::tag_key("glass"), "glass", "words ending in ss stay");
}

#[test]
fn album_plan_links_existing_and_creates_missing() {
    let _g = setup();
    let lib = demo::library();
    let plan = rules::plan_albums(&lib);
    let album_id = |name: &str| lib.albums.iter().find(|a| a.name == name).unwrap().id;

    // Other spellings of an existing tag are linked to it.
    let links: Vec<(String, String)> = plan.iter().filter_map(|s| match s {
        PlanStep::LinkTag { from, to, .. } => Some((from.clone(), to.clone())),
        _ => None,
    }).collect();
    assert!(links.contains(&("Beach".into(), "beach".into())), "{links:?}");
    assert!(links.contains(&("strand".into(), "beach".into())), "{links:?}");
    assert!(links.contains(&("Dog".into(), "pets".into())), "{links:?}");

    // "Family" matches the tag family; "Summer holiday" matches the weekend away.
    assert!(plan.iter().any(|s| matches!(s, PlanStep::LinkAlbum { album, rule: AlbumRule::Tag(t), .. } if *album == album_id("Family") && t == "family")));
    assert!(plan.iter().any(|s| matches!(s, PlanStep::LinkAlbum { album, rule: AlbumRule::Event { .. }, add } if *album == album_id("Summer holiday") && !add.is_empty())));
    // "Important papers" has no matching tag or event and is left alone.
    assert!(!plan.iter().any(|s| matches!(s, PlanStep::LinkAlbum { album, .. } | PlanStep::UpdateAlbum { album, .. } if *album == album_id("Important papers"))));

    // A subject on enough photos without an album gets one; technical tags never do.
    let created: Vec<String> = plan.iter().filter_map(|s| match s {
        PlanStep::CreateAlbum { name, .. } => Some(name.to_lowercase()),
        _ => None,
    }).collect();
    assert!(created.iter().any(|n| n == "pets"), "{created:?}");
    assert!(created.iter().any(|n| n == "beach"), "{created:?}");
    for bad in ["blurry", "dark", "landscape", "portrait", "2025", "pixel 8", "phone", "screenshot"] {
        assert!(!created.iter().any(|n| n == bad), "no album for {bad}: {created:?}");
    }
    // Nothing is planned twice for the same album name.
    let mut names = created.clone();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), created.len());
}

#[test]
fn applying_the_plan_is_complete_and_stable() {
    let _g = setup();
    let mut lib = demo::library();
    let plan = rules::plan_albums(&lib);
    let added = rules::apply_plan(&mut lib, &plan);
    assert!(added > 0);
    // Applying everything leaves nothing more to do.
    let again = rules::plan_albums(&lib);
    assert!(again.is_empty(), "plan after applying: {again:?}");
    // Spellings were unified and remembered for the AI.
    assert!(!lib.items.iter().any(|i| i.tags.contains("Beach") || i.tags.contains("strand") || i.tags.contains("Dog")));
    assert_eq!(lib.settings.tag_aliases.get("dog").map(String::as_str), Some("pets"));
    // Linked albums now hold every matching file.
    let family = lib.albums.iter().find(|a| a.name == "Family").unwrap();
    assert!(family.rule.is_some());
    for it in lib.items.iter().filter(|i| i.has_tag("family")) {
        assert!(family.items.contains(&it.id));
    }
    let pets = lib.albums.iter().find(|a| a.name.eq_ignore_ascii_case("pets")).expect("Pets album made");
    assert!(pets.items.len() >= rules::MIN_ALBUM);
    let pets_id = pets.id;

    // A new photo with a linked tag is offered as an update, not a new album.
    let mut new = lib.items.iter().find(|i| i.kind == Kind::Photo && !i.has_tag("pets")).unwrap().clone();
    new.id = lib.new_id();
    new.path = PathBuf::from("/Sample/Pictures/IMG_9999.jpg");
    new.tags.insert("kat".into());
    let new_id = new.id;
    lib.items.push(new);
    let plan = rules::plan_albums(&lib);
    assert!(plan.iter().any(|s| matches!(s, PlanStep::UpdateAlbum { album, add } if *album == pets_id && add.contains(&new_id))), "{plan:?}");
    assert!(plan.iter().any(|s| matches!(s, PlanStep::LinkTag { from, to, .. } if from == "kat" && to == "pets")), "{plan:?}");
}

#[test]
fn automatic_albums_apply_by_themselves() {
    let _g = setup();
    let mut lib = demo::library();
    assert!(!lib.plan.is_empty());
    lib.settings.auto_albums = true;
    rules::plan_refresh(&mut lib);
    assert!(lib.plan.is_empty());
    assert!(lib.albums.iter().filter(|a| a.rule.is_some()).count() >= 4);
}

#[test]
fn sample_actions_change_nothing_on_disk_and_undo() {
    let _g = setup();
    let mut lib = demo::library();
    let mover = lib.items.iter().find(|i| matches!(i.suggestion.as_ref().map(|s| &s.action), Some(Action::Move { .. }))).unwrap().clone();
    let out = ops::apply(&mut lib, &[mover.id], None);
    assert_eq!(out.done, 1, "{:?}", out.errors);
    let moved = lib.item(mover.id).unwrap();
    assert_ne!(moved.path, mover.path);
    assert!(!moved.path.exists(), "sample files are never written");
    let last = lib.journal.len() - 1;
    ops::undo(&mut lib, last).unwrap();
    assert_eq!(lib.item(mover.id).unwrap().path, mover.path);

    // Removing a file that came from a phone only marks it for the next sync.
    let ph = lib.items.iter().find(|i| i.origin.is_some() && !i.phone_delete).unwrap().id;
    let n = lib.items.len();
    let out = ops::apply(&mut lib, &[ph], Some(Action::Trash));
    assert_eq!(out.done, 1);
    assert_eq!(lib.items.len(), n, "phone file stays in the library until synced");
    assert!(lib.item(ph).unwrap().phone_delete);

    // Removing a sample file takes it out of the library and its albums.
    let victim = lib.items.iter().find(|i| i.origin.is_none() && lib.albums.iter().any(|a| a.items.contains(&i.id))).unwrap().id;
    ops::apply(&mut lib, &[victim], Some(Action::Trash));
    assert!(lib.item(victim).is_none());
    assert!(lib.albums.iter().all(|a| !a.items.contains(&victim)));
}

#[test]
fn stopping_a_scan_keeps_the_library() {
    let _g = setup();
    let dir = tmp("scan");
    for i in 0..400 {
        std::fs::write(dir.join(format!("note {i}.txt")), format!("file {i}")).unwrap();
    }
    let previous = demo::library().items;
    let (tx, rx) = std::sync::mpsc::channel();
    let h = scan::start(vec![dir.clone()], previous, 1000, tx, Arc::new(|| {}));
    h.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    let mut got_cancel = false;
    while let Ok(m) = rx.recv_timeout(std::time::Duration::from_secs(20)) {
        match m {
            scan::ScanMsg::Cancelled => {
                got_cancel = true;
                break;
            }
            scan::ScanMsg::Finished { .. } => panic!("a stopped scan must not report results"),
            _ => {}
        }
    }
    assert!(got_cancel);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn working_data_moves_to_another_folder() {
    let _g = setup();
    let from = tmp("work-from");
    let to = tmp("work-to").join("Organiser data");
    std::fs::create_dir_all(from.join("thumbs")).unwrap();
    std::fs::create_dir_all(from.join("phones/Pixel (abc123)/DCIM")).unwrap();
    std::fs::write(from.join("thumbs/1.jpg"), vec![7u8; 3000]).unwrap();
    std::fs::write(from.join("phones/Pixel (abc123)/DCIM/a.jpg"), vec![8u8; 5000]).unwrap();
    std::fs::write(from.join("library.json"), b"{}").unwrap();
    let seen = Mutex::new(0u64);
    storage::move_all(&from, &to, &|d, _, _| *seen.lock().unwrap() = d).unwrap();
    assert_eq!(std::fs::read(to.join("thumbs/1.jpg")).unwrap().len(), 3000);
    assert_eq!(std::fs::read(to.join("phones/Pixel (abc123)/DCIM/a.jpg")).unwrap().len(), 5000);
    assert!(!from.join("thumbs").exists() && !from.join("phones").exists(), "old copies removed");
    assert!(from.join("library.json").exists(), "the library list stays put");

    let mut p = from.join("phones/Pixel (abc123)/DCIM/a.jpg");
    storage::rebase(&mut p, &from.join("phones"), &to.join("phones"));
    assert_eq!(p, to.join("phones/Pixel (abc123)/DCIM/a.jpg"));
    // A target inside the current folder is refused.
    assert!(storage::move_all(&to, &to.join("inner"), &|_, _, _| {}).is_err());

    // Choosing a folder changes where thumbnails go; choosing nothing goes back.
    storage::set_chosen(Some(to.clone())).unwrap();
    assert_eq!(Library::thumb_dir(), to.join("thumbs"));
    storage::set_chosen(None).unwrap();
    assert_eq!(Library::thumb_dir(), Library::data_dir().join("thumbs"));
}

#[test]
fn drives_list_has_this_computer() {
    let d = storage::drives();
    assert!(d.iter().any(|x| x.internal && x.total > 0 && x.free <= x.total), "{d:?}");
    assert!(!d.iter().any(|x| x.name == "Recovery"), "system volumes are hidden");
}

#[test]
fn model_choices_are_described() {
    use organiser::clip;
    assert_eq!(clip::MODELS.len(), 3);
    assert_eq!(clip::spec("nope").id, clip::MODELS[0].id, "unknown ids fall back to the first");
    for m in clip::MODELS {
        assert!(!m.name.is_empty() && m.tech.starts_with("CLIP") && m.mb > 100);
    }
}

#[test]
fn every_screen_and_animation_draws() {
    let _g = setup();
    for view in ["all", "review", "duplicates", "organise", "documents", "phones", "albums", "settings", "history"] {
        let shapes = organiser::app::render_sample(view, None, 4);
        assert!(shapes > 20, "{view} drew {shapes} shapes");
    }
    for act in ["scan", "sort", "ai", "phone", "sync", "download", "move", "done"] {
        let shapes = organiser::app::render_sample("all", Some(act), 8);
        assert!(shapes > 20, "{act} drew {shapes} shapes");
    }
}

#[test]
fn promotion_films_play_to_the_end() {
    let _g = setup();
    for film in ["tour", "phone"] {
        let (frames, ok) = organiser::app::render_promo(film);
        assert!(frames > 30 * 30, "{film}: only {frames} frames");
        assert!(ok, "{film}: the acted-out work did not end where it should");
    }
}
