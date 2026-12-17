//! Folder scanning and per-file analysis (thumbnails, photo quality, dates).
//! Runs on a background thread; UI-free.

use crate::model::{Item, Kind};
use image::{DynamicImage, GenericImageView};
use rayon::prelude::*;
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;

pub enum ScanMsg {
    Found(usize),
    Progress { done: usize, total: usize, current: String },
    /// The scan was stopped; nothing changes.
    Cancelled,
    Finished { items: Vec<Item>, skipped: usize },
}

pub struct ScanHandle {
    pub cancel: Arc<AtomicBool>,
}

const SKIP_DIRS: &[&str] = &[
    "node_modules", "target", ".git", ".Trash", "Library", "$RECYCLE.BIN", "System Volume Information",
];

fn skip_entry(e: &walkdir::DirEntry) -> bool {
    let name = e.file_name().to_string_lossy();
    if e.depth() > 0 && name.starts_with('.') {
        return true;
    }
    if e.file_type().is_dir() {
        if SKIP_DIRS.iter().any(|s| *s == name) {
            return true;
        }
        // App bundles and photo-library packages are managed by their own apps.
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".app") || lower.ends_with(".photoslibrary") || lower.ends_with(".bundle") {
            return true;
        }
    }
    false
}

/// Start scanning in the background. `previous` items are reused when the file
/// hasn't changed, so tags, decisions and AI captions survive a rescan.
pub fn start(
    roots: Vec<PathBuf>,
    previous: Vec<Item>,
    mut next_id: u64,
    tx: Sender<ScanMsg>,
    repaint: Arc<dyn Fn() + Send + Sync>,
) -> ScanHandle {
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel2 = cancel.clone();
    std::thread::spawn(move || {
        let mut files = Vec::new();
        'walk: for root in &roots {
            for e in walkdir::WalkDir::new(root)
                .follow_links(false)
                .into_iter()
                .filter_entry(|e| !skip_entry(e))
                .flatten()
            {
                if cancel2.load(Ordering::Relaxed) {
                    break 'walk;
                }
                if e.file_type().is_file() {
                    files.push(e.into_path());
                    if files.len() % 500 == 0 {
                        let _ = tx.send(ScanMsg::Found(files.len()));
                        repaint();
                    }
                }
            }
        }
        if cancel2.load(Ordering::Relaxed) {
            let _ = tx.send(ScanMsg::Cancelled);
            repaint();
            return;
        }
        files.sort();
        files.dedup();
        let total = files.len();
        let _ = tx.send(ScanMsg::Found(total));

        let prev: HashMap<PathBuf, Item> =
            previous.into_iter().filter(|i| !i.demo).map(|i| (i.path.clone(), i)).collect();
        let thumb_dir = crate::model::Library::thumb_dir();
        let _ = std::fs::create_dir_all(&thumb_dir);
        let done = AtomicUsize::new(0);
        let skipped = AtomicUsize::new(0);

        let mut results: Vec<Item> = files
            .par_iter()
            .filter_map(|path| {
                if cancel2.load(Ordering::Relaxed) {
                    return None;
                }
                let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                if n % 8 == 0 || n == total {
                    let _ = tx.send(ScanMsg::Progress {
                        done: n,
                        total,
                        current: path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default(),
                    });
                    repaint();
                }
                let meta = std::fs::metadata(path).ok()?;
                let modified = meta
                    .modified()
                    .ok()
                    .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                if let Some(old) = prev.get(path) {
                    if old.size == meta.len() && old.modified == modified {
                        let mut old = old.clone();
                        let missing = match &old.thumb {
                            Some(t) => !t.exists(),
                            None => old.kind == Kind::Photo && Kind::can_decode(path),
                        };
                        if missing && matches!(old.kind, Kind::Photo | Kind::Video) {
                            old.thumb = make_thumb_only(path, old.kind, &thumb_dir, old.id);
                        }
                        return Some(old);
                    }
                }
                match analyse_file(path, meta.len(), modified, &thumb_dir) {
                    Some(mut it) => {
                        // Keep what the person decided about this path before.
                        if let Some(old) = prev.get(path) {
                            it.id = old.id;
                            it.tags = old.tags.clone();
                            it.favourite = old.favourite;
                            it.decision = old.decision;
                            it.origin = old.origin.clone();
                            it.phone_delete = old.phone_delete;
                        }
                        Some(it)
                    }
                    None => {
                        skipped.fetch_add(1, Ordering::Relaxed);
                        None
                    }
                }
            })
            .collect();
        // A stopped scan must never replace the library with half of it.
        if cancel2.load(Ordering::Relaxed) {
            let _ = tx.send(ScanMsg::Cancelled);
            repaint();
            return;
        }

        for it in results.iter_mut() {
            if it.id == 0 {
                next_id += 1;
                it.id = next_id;
                // Thumbnails were written with a temporary name; give them their id.
                if let Some(t) = it.thumb.take() {
                    let dest = thumb_dir.join(format!("{}.jpg", it.id));
                    it.thumb = std::fs::rename(&t, &dest).ok().map(|_| dest);
                }
            }
        }
        let _ = tx.send(ScanMsg::Finished { items: results, skipped: skipped.load(Ordering::Relaxed) });
        repaint();
    });
    ScanHandle { cancel }
}

fn tmp_thumb_name(path: &Path) -> String {
    format!("tmp-{:016x}.jpg", fnv1a(path.to_string_lossy().as_bytes(), 0xcbf29ce484222325))
}

fn analyse_file(path: &Path, size: u64, modified: i64, thumb_dir: &Path) -> Option<Item> {
    let kind = Kind::from_path(path);
    let mut it = Item {
        id: 0,
        path: path.to_path_buf(),
        kind,
        size,
        modified,
        taken: None,
        width: 0,
        height: 0,
        camera: None,
        phash: None,
        fingerprint: fingerprint(path, size),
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
        demo: false,
        demo_hue: 0.0,
    };

    if kind == Kind::Photo {
        let exif = read_exif(path);
        if let Some(ex) = &exif {
            it.taken = ex.taken;
            it.camera = ex.camera.clone();
        }
        if let Some(img) = decode_any(path, kind) {
            let (w, h) = img.dimensions();
            it.width = w;
            it.height = h;
            // A preview made by macOS is smaller than the photo: use the real size when known.
            if let Some((ew, eh)) = exif.as_ref().and_then(|e| e.size) {
                if !Kind::can_decode(path) {
                    let swap = (w > h) != (ew > eh);
                    (it.width, it.height) = if swap { (eh, ew) } else { (ew, eh) };
                }
            }
            let work = img.thumbnail(512, 512);
            let grey = work.to_luma8();
            it.sharpness = Some(laplacian_variance(&grey));
            it.brightness = Some(mean_brightness(&grey));
            it.phash = Some(dhash(&work));
            it.thumb = save_thumb(&work, &thumb_dir.join(tmp_thumb_name(path)));
        }
        it.is_screenshot = looks_like_screenshot(path, &it, exif.is_some());
    } else if kind == Kind::Video {
        if let Some(img) = decode_any(path, kind) {
            it.thumb = save_thumb(&img, &thumb_dir.join(tmp_thumb_name(path)));
        }
    }
    Some(it)
}

fn make_thumb_only(path: &Path, kind: Kind, thumb_dir: &Path, id: u64) -> Option<PathBuf> {
    let img = decode_any(path, kind)?;
    save_thumb(&img, &thumb_dir.join(format!("{id}.jpg")))
}

fn save_thumb(img: &DynamicImage, dest: &Path) -> Option<PathBuf> {
    img.thumbnail(320, 320).to_rgb8().save_with_format(dest, image::ImageFormat::Jpeg).ok()?;
    Some(dest.to_path_buf())
}

/// Decode a photo, or ask macOS for a preview of formats the built-in decoder
/// doesn't read (iPhone HEIC, camera RAW, videos).
pub fn decode_any(path: &Path, kind: Kind) -> Option<DynamicImage> {
    if kind == Kind::Photo && Kind::can_decode(path) {
        return open_oriented(path);
    }
    if matches!(kind, Kind::Photo | Kind::Video) {
        return system_preview(path, kind);
    }
    None
}

#[cfg(target_os = "macos")]
fn system_preview(path: &Path, kind: Kind) -> Option<DynamicImage> {
    use std::process::{Command, Stdio};
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!("organiser-preview-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&dir).ok()?;
    let mut cmd = if kind == Kind::Photo {
        let mut c = Command::new("/usr/bin/sips");
        c.args(["-s", "format", "jpeg", "-Z", "1024"]).arg(path).arg("--out").arg(dir.join("preview.jpg"));
        c
    } else {
        let mut c = Command::new("/usr/bin/qlmanage");
        c.args(["-t", "-s", "640", "-o"]).arg(&dir).arg(path);
        c
    };
    let ok = cmd.stdout(Stdio::null()).stderr(Stdio::null()).spawn().ok().map(|mut child| {
        let start = std::time::Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(st)) => return st.success(),
                Ok(None) if start.elapsed() < std::time::Duration::from_secs(20) => std::thread::sleep(std::time::Duration::from_millis(30)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return false;
                }
            }
        }
    });
    let img = if ok == Some(true) {
        std::fs::read_dir(&dir).ok()?.flatten().map(|e| e.path()).find(|p| p.is_file()).and_then(|p| open_oriented(&p))
    } else {
        None
    };
    let _ = std::fs::remove_dir_all(&dir);
    img
}

#[cfg(not(target_os = "macos"))]
fn system_preview(_path: &Path, _kind: Kind) -> Option<DynamicImage> {
    None
}

/// Fill in what a small preview can tell (used for phone files with only the phone's thumbnail).
pub fn analyse_thumb(it: &mut Item, thumb: &Path) {
    if let Some(img) = open_image(thumb) {
        let grey = img.to_luma8();
        it.brightness = Some(mean_brightness(&grey));
        it.phash = Some(dhash(&img));
        it.thumb = Some(thumb.to_path_buf());
    }
}

pub fn open_image(path: &Path) -> Option<DynamicImage> {
    image::ImageReader::open(path).ok()?.with_guessed_format().ok()?.decode().ok()
}

/// Open a picture and turn it upright using its camera orientation.
pub fn open_oriented(path: &Path) -> Option<DynamicImage> {
    let img = open_image(path)?;
    let o = read_exif(path).map(|e| e.orientation).unwrap_or(1);
    Some(apply_orientation(img, o))
}

struct ExifInfo {
    size: Option<(u32, u32)>,
    taken: Option<i64>,
    camera: Option<String>,
    orientation: u32,
}

fn read_exif(path: &Path) -> Option<ExifInfo> {
    let file = std::fs::File::open(path).ok()?;
    let mut reader = std::io::BufReader::new(file);
    let ex = exif::Reader::new().read_from_container(&mut reader).ok()?;
    let taken = ex
        .get_field(exif::Tag::DateTimeOriginal, exif::In::PRIMARY)
        .or_else(|| ex.get_field(exif::Tag::DateTime, exif::In::PRIMARY))
        .and_then(|f| match &f.value {
            exif::Value::Ascii(v) if !v.is_empty() => exif::DateTime::from_ascii(&v[0]).ok(),
            _ => None,
        })
        .and_then(|d| {
            chrono::NaiveDate::from_ymd_opt(d.year as i32, d.month as u32, d.day as u32)
                .and_then(|date| date.and_hms_opt(d.hour as u32, d.minute as u32, d.second as u32))
                .map(|dt| dt.and_utc().timestamp())
        });
    let model = ex
        .get_field(exif::Tag::Model, exif::In::PRIMARY)
        .map(|f| f.display_value().to_string().trim_matches('"').trim().to_string())
        .filter(|s| !s.is_empty());
    let make = ex
        .get_field(exif::Tag::Make, exif::In::PRIMARY)
        .map(|f| f.display_value().to_string().trim_matches('"').trim().to_string())
        .filter(|s| !s.is_empty());
    let camera = match (make, model) {
        (Some(mk), Some(md)) if md.to_lowercase().starts_with(&mk.to_lowercase()) => Some(md),
        (Some(mk), Some(md)) => Some(format!("{mk} {md}")),
        (None, Some(md)) => Some(md),
        (Some(mk), None) => Some(mk),
        _ => None,
    };
    let orientation = ex
        .get_field(exif::Tag::Orientation, exif::In::PRIMARY)
        .and_then(|f| f.value.get_uint(0))
        .unwrap_or(1);
    let dim = |t| ex.get_field(t, exif::In::PRIMARY).and_then(|f| f.value.get_uint(0));
    let size = match (dim(exif::Tag::PixelXDimension), dim(exif::Tag::PixelYDimension)) {
        (Some(w), Some(h)) if w > 0 && h > 0 => Some(if orientation >= 5 { (h, w) } else { (w, h) }),
        _ => None,
    };
    Some(ExifInfo { size, taken, camera, orientation })
}

fn apply_orientation(img: DynamicImage, o: u32) -> DynamicImage {
    match o {
        2 => img.fliph(),
        3 => img.rotate180(),
        4 => img.flipv(),
        5 => img.rotate90().fliph(),
        6 => img.rotate90(),
        7 => img.rotate270().fliph(),
        8 => img.rotate270(),
        _ => img,
    }
}

/// Variance of the Laplacian: low values mean few edges, i.e. a blurry picture.
pub fn laplacian_variance(g: &image::GrayImage) -> f32 {
    let (w, h) = g.dimensions();
    if w < 3 || h < 3 {
        return 0.0;
    }
    let mut sum = 0f64;
    let mut sum2 = 0f64;
    let mut n = 0f64;
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let c = g.get_pixel(x, y)[0] as f64;
            let l = g.get_pixel(x - 1, y)[0] as f64
                + g.get_pixel(x + 1, y)[0] as f64
                + g.get_pixel(x, y - 1)[0] as f64
                + g.get_pixel(x, y + 1)[0] as f64
                - 4.0 * c;
            sum += l;
            sum2 += l * l;
            n += 1.0;
        }
    }
    let mean = sum / n;
    (sum2 / n - mean * mean) as f32
}

fn mean_brightness(g: &image::GrayImage) -> f32 {
    let total: u64 = g.pixels().map(|p| p[0] as u64).sum();
    total as f32 / (g.width() * g.height()).max(1) as f32 / 255.0
}

/// Difference hash: 64 bits describing the picture's coarse structure.
pub fn dhash(img: &DynamicImage) -> u64 {
    let small = img.resize_exact(9, 8, image::imageops::FilterType::Triangle).to_luma8();
    let mut h = 0u64;
    for y in 0..8 {
        for x in 0..8 {
            h <<= 1;
            if small.get_pixel(x, y)[0] > small.get_pixel(x + 1, y)[0] {
                h |= 1;
            }
        }
    }
    h
}

fn looks_like_screenshot(path: &Path, it: &Item, has_exif: bool) -> bool {
    let name = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    const WORDS: &[&str] = &["screenshot", "screen shot", "schermafbeelding", "bildschirmfoto", "capture d", "screen_shot", "screencap"];
    if WORDS.iter().any(|w| name.contains(w)) {
        return true;
    }
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    // PNGs without camera data at common screen sizes.
    if ext == "png" && !has_exif && it.camera.is_none() {
        let (w, h) = (it.width.max(it.height), it.width.min(it.height));
        const SCREENS: &[(u32, u32)] = &[
            (1920, 1080), (2560, 1440), (2880, 1800), (3024, 1964), (3456, 2234), (1440, 900),
            (2532, 1170), (2778, 1284), (2556, 1179), (2796, 1290), (2340, 1080), (2400, 1080),
            (1334, 750), (2208, 1242), (3840, 2160), (5120, 2880),
        ];
        return SCREENS.contains(&(w, h));
    }
    false
}

fn fnv1a(bytes: &[u8], mut h: u64) -> u64 {
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// Size plus a hash of the first and last 64 KB: fast and good enough to find
/// exact copies (they're confirmed by a full compare before anything is removed).
fn fingerprint(path: &Path, size: u64) -> Option<String> {
    let mut f = std::fs::File::open(path).ok()?;
    let mut buf = vec![0u8; 65536];
    let n = f.read(&mut buf).ok()?;
    let mut h = fnv1a(&buf[..n], 0xcbf29ce484222325);
    if size > 131072 {
        f.seek(SeekFrom::End(-65536)).ok()?;
        let n = f.read(&mut buf).ok()?;
        h = fnv1a(&buf[..n], h);
    }
    Some(format!("{size:x}-{h:016x}"))
}

/// Byte-for-byte compare, used before trashing an "exact duplicate".
pub fn files_identical(a: &Path, b: &Path) -> bool {
    let (Ok(ma), Ok(mb)) = (std::fs::metadata(a), std::fs::metadata(b)) else { return false };
    if ma.len() != mb.len() {
        return false;
    }
    let (Ok(fa), Ok(fb)) = (std::fs::File::open(a), std::fs::File::open(b)) else { return false };
    let mut ra = std::io::BufReader::new(fa);
    let mut rb = std::io::BufReader::new(fb);
    let mut ba = vec![0u8; 65536];
    let mut bb = vec![0u8; 65536];
    loop {
        let na = match ra.read(&mut ba) { Ok(n) => n, Err(_) => return false };
        if na == 0 {
            return true;
        }
        if rb.read_exact(&mut bb[..na]).is_err() || ba[..na] != bb[..na] {
            return false;
        }
    }
}
