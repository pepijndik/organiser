// Hide the console window on Windows release builds.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::path::PathBuf;

fn main() -> eframe::Result {
    let mut args = std::env::args().skip(1);
    let mut screenshot = None;
    let mut demo = false;
    let mut view = None;
    let mut film = None;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--screenshot" => screenshot = args.next().map(PathBuf::from),
            "--demo" => demo = true,
            "--view" => view = args.next(),
            "--promo" => {
                let kind = args.next().unwrap_or_default();
                let Some(f) = organiser::app::Film::parse(&kind) else {
                    eprintln!("--promo needs tour or phone, then the film to write (film.mp4)");
                    std::process::exit(2);
                };
                let out = args.next().map(PathBuf::from).unwrap_or_else(|| PathBuf::from(format!("organiser-{kind}.mp4")));
                film = Some((f, out));
            }
            "--write-icon" => {
                let out = args.next().map(PathBuf::from).unwrap_or_else(|| PathBuf::from("icon.png"));
                if let Err(e) = organiser::app::write_icon(&out, 1024) {
                    eprintln!("could not write the icon: {e}");
                    std::process::exit(1);
                }
                return Ok(());
            }
            "--help" | "-h" => {
                println!("organiser [--demo] [--view review|duplicates|organise|documents|settings|history] [--screenshot <file.png>] [--promo tour|phone <film.mp4>]");
                return Ok(());
            }
            _ => {}
        }
    }
    let scratch = film.as_ref().map(|_| std::env::temp_dir().join(format!("organiser-promo-{}", std::process::id())));
    if let Some(dir) = &scratch {
        // A film never touches the real library or working data.
        let _ = std::fs::create_dir_all(dir);
        std::env::set_var("ORGANISER_DATA_DIR", dir);
    }
    let result = organiser::run(screenshot, demo, view, film);
    if let Some(dir) = scratch {
        let _ = std::fs::remove_dir_all(dir);
    }
    result
}
