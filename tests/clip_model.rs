//! Runs only when CLIP_TEST_DIR points at a folder with the downloaded model.
use std::path::PathBuf;

#[test]
fn builtin_model_tags_and_judges_images() {
    let Ok(dir) = std::env::var("CLIP_TEST_DIR") else {
        eprintln!("CLIP_TEST_DIR not set, skipped");
        return;
    };
    let model = organiser::clip::LocalModel::load_from(&PathBuf::from(dir), &std::env::var("CLIP_TEST_MODEL").unwrap_or_else(|_| "clip-vit-b32".into())).expect("model loads");
    let tmp = std::env::temp_dir().join(format!("organiser-clip-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();

    // A black frame: looks like an accidental shot.
    let black = tmp.join("black.png");
    image::RgbImage::from_pixel(400, 300, image::Rgb([2, 2, 2])).save(&black).unwrap();
    // A "document": white page with lines of dark text-like bars.
    let doc = tmp.join("doc.png");
    let mut img = image::RgbImage::from_pixel(600, 800, image::Rgb([250, 250, 250]));
    for row in 0..30 {
        let y = 60 + row * 22;
        for x in 50..(300 + (row * 37) % 250) {
            for dy in 0..8 {
                img.put_pixel(x, y + dy, image::Rgb([20, 20, 20]));
            }
        }
    }
    img.save(&doc).unwrap();

    for p in [&black, &doc] {
        let a = model.analyse(p).expect("analysis runs");
        println!("{}: verdict={} tags={:?} reason={}", p.display(), a.verdict, a.tags, a.reason);
        assert!(["keep", "delete", "review"].contains(&a.verdict.as_str()));
    }
    let _ = std::fs::remove_dir_all(&tmp);
}
