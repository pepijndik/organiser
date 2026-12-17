# Organiser

Organiser tidies up your photos, videos and documents on your own computer. It finds duplicates, blurry and dark shots, old screenshots and forgotten downloads, adds tags, builds albums and suggests where every file belongs. Nothing is deleted or moved until you agree, and removing always goes through the system Trash.

![Scanning a folder](docs/scan.jpg)

## What it does

* **Clean up suggestions.** Duplicates (it keeps the sharpest copy), blurry and almost black photos, screenshots older than three months, installers left in Downloads and very large videos.
* **Built in AI, fully local.** Pick one of three CLIP models (Fast, Balanced or Most accurate). It is downloaded once from Hugging Face and then runs on your computer only. Photos never leave your machine. Ollama vision models work too.
* **Albums and tags that keep themselves up to date.** Organiser sees which albums and tags you already have, links spellings that mean the same thing (Beach, beach and strand, Dog and pets), adds new files to existing albums and suggests new albums for trips and subjects.
* **Phone clean up.** Connect an Android phone with a cable (iPhones are experimental), copy its photos to your computer for a preview, agree to the clean up, then press Sync. Only what you agreed to is deleted on the phone, and a copy stays on your computer.
* **Choose where working data lives.** Thumbnails, phone preview copies and AI models can take gigabytes. Put them on any drive, an external SSD for example.
* **Undo.** Every move and removal is kept in History and can be undone.

| | |
|---|---|
| ![Settings](docs/settings.jpg) | ![Albums and tags](docs/albums.jpg) |
| ![Phone sync](docs/phone-sync.jpg) | |

Short films of the app are in [promo](promo/).

## Download

Get `Organiser-<version>-macos.zip` from the [releases page](../../releases), unzip it and drag Organiser to Applications. It runs on Apple silicon and Intel Macs with macOS 11 or newer.

The app is not notarised by Apple yet. The first time, right click Organiser and choose Open, then confirm. If macOS says the app is damaged, run this once in Terminal:

    xattr -dr com.apple.quarantine /Applications/Organiser.app

## Build it yourself

You need [Rust](https://rustup.rs).

    cargo run --release            # start the app
    cargo run --release -- --demo  # look around with sample data, nothing on disk is touched
    cargo test                     # the full test suite, on sample data

Package a universal Mac app (Apple silicon and Intel) into `dist/`:

    rustup target add aarch64-apple-darwin x86_64-apple-darwin
    ./scripts/package-macos.sh

Record the promotion films again (needs ffmpeg):

    cargo run --release -- --promo tour promo/organiser-tour.mp4
    cargo run --release -- --promo phone promo/organiser-phone.mp4

## How it is built

Rust with [egui](https://github.com/emilk/egui) for the interface, [candle](https://github.com/huggingface/candle) to run the CLIP models, and [mtp-rs](https://crates.io/crates/mtp-rs) to talk to phones over USB. The core (scanning, rules, file operations, AI) has no interface code, so an Android front end can reuse it.

## Status

This is an early release. Things that still need testing on real hardware: syncing a real Android phone and iPhone, moving the working data to an external drive and unplugging it, HEIC, RAW and video thumbnails, and an Android build.

## License

MIT, see [LICENSE](LICENSE). The CLIP models are made by OpenAI and published under the MIT license.
