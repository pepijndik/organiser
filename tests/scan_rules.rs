//! End-to-end check of the scanner and rules on generated pictures.

use organiser::model::{Action, Library};
use std::sync::mpsc::channel;
use std::sync::Arc;

fn make_photo(path: &std::path::Path, seed: u32, blur: bool, dark: bool) {
    let mut img = image::RgbImage::from_fn(800, 600, |x, y| {
        let v = (((x / 20 + y / 20 + seed) % 2) * 200 + 30) as u8;
        let v = if dark { v / 20 } else { v };
        image::Rgb([v, (x % 256) as u8 / if dark { 20 } else { 1 }, (y % 256) as u8 / if dark { 20 } else { 1 }])
    });
    if blur {
        img = image::imageops::blur(&img, 12.0);
    }
    img.save(path).unwrap();
}

#[test]
fn scan_finds_duplicates_blur_dark_and_screenshots() {
    let dir = std::env::temp_dir().join(format!("organiser-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("Downloads")).unwrap();
    std::env::set_var("ORGANISER_DATA_DIR", dir.join(".data"));
    make_photo(&dir.join("sharp.png"), 0, false, false);
    std::fs::copy(dir.join("sharp.png"), dir.join("sharp copy.png")).unwrap();
    make_photo(&dir.join("blurry.png"), 1, true, false);
    make_photo(&dir.join("dark.png"), 2, false, true);
    make_photo(&dir.join("Screenshot 2020-01-01.png"), 3, false, false);
    std::fs::write(dir.join("Downloads/Invoice March.pdf"), b"%PDF-1.4 test").unwrap();
    std::fs::write(dir.join("empty.txt"), b"").unwrap();

    let (tx, rx) = channel();
    let _h = organiser::scan::start(vec![dir.clone()], vec![], 0, tx, Arc::new(|| {}));
    let items = loop {
        match rx.recv_timeout(std::time::Duration::from_secs(60)).expect("scan timed out") {
            organiser::scan::ScanMsg::Finished { items, .. } => break items,
            _ => {}
        }
    };
    let mut lib = Library { items, is_demo: true, ..Default::default() };
    lib.settings.organise_root = Some(dir.join("Organised"));
    organiser::rules::analyse(&mut lib);

    let get = |n: &str| lib.items.iter().find(|i| i.name() == n).unwrap_or_else(|| panic!("{n} missing"));
    let copy = get("sharp copy.png");
    let orig = get("sharp.png");
    assert!(copy.dup_group.is_some() && copy.dup_group == orig.dup_group, "copies grouped");
    assert_eq!(copy.suggestion.as_ref().map(|s| &s.action), Some(&Action::Trash), "copy suggested for removal");
    assert!(!matches!(orig.suggestion.as_ref().map(|s| &s.action), Some(Action::Trash)), "original kept");
    assert!(get("blurry.png").has_tag("blurry"), "blur detected: {:?}", get("blurry.png").sharpness);
    assert!(get("dark.png").has_tag("dark"), "dark detected: {:?}", get("dark.png").brightness);
    assert!(get("Screenshot 2020-01-01.png").is_screenshot);
    let inv = get("Invoice March.pdf");
    assert!(inv.has_tag("finance") && inv.has_tag("downloads"));
    match &inv.suggestion.as_ref().unwrap().action {
        Action::Move { to } => assert!(to.to_string_lossy().contains("Documents/Finance")),
        a => panic!("unexpected {a:?}"),
    }
    assert_eq!(get("empty.txt").suggestion.as_ref().map(|s| &s.action), Some(&Action::Trash));
    assert!(orig.thumb.as_ref().map(|t| t.exists()).unwrap_or(false), "thumbnail written");

    // Moving and undoing really changes the disk.
    let id = inv.id;
    let out = organiser::ops::apply(&mut lib, &[id], None);
    lib.is_demo = false;
    assert_eq!(out.done, 1, "{:?}", out.errors);
    let moved = lib.item(id).unwrap().path.clone();
    assert!(moved.exists());
    let last = lib.journal.len() - 1;
    organiser::ops::undo(&mut lib, last).unwrap();
    assert!(dir.join("Downloads/Invoice March.pdf").exists());
    let _ = std::fs::remove_dir_all(&dir);
}
