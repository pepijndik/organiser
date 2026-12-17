//! Phones over USB (MTP for Android, PTP for iPhone), following the same
//! approach as the DataHaven backup app.
//!
//! The flow is preview first:
//! 1. `import` copies the phone's photos and videos into a folder on this Mac.
//! 2. The normal scan and rules run on those copies, so the clean-up can be
//!    reviewed calmly on the Mac.
//! 3. Removals the person agrees to are only marked (`Item::phone_delete`).
//! 4. `sync` deletes exactly those files on the phone, after checking each
//!    one's size again. The Mac copy is kept in "Removed from phone".

use crate::model::PhoneOrigin;
use mtp_rs::mtp::{MtpDevice, Storage, StorageId};
use mtp_rs::ObjectHandle;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;

pub const BUSY_HINT: &str = "The phone is in use by another app";

const MEDIA: &[&str] = &[
    "jpg", "jpeg", "png", "heic", "heif", "webp", "gif", "dng", "mp4", "mov", "m4v", "3gp", "mkv", "webm",
];
const VIDEO: &[&str] = &["mp4", "mov", "m4v", "3gp", "mkv", "webm"];
const SKIP_FOLDERS: &[&str] = &[".thumbnails", ".trashed", ".trash", ".pending", "cache"];

#[derive(Clone, Debug, PartialEq)]
pub struct PhoneInfo {
    pub id: String,
    pub name: String,
    pub iphone: bool,
}

/// Folders offered for import. An iPhone shows everything under DCIM.
pub fn default_folders(iphone: bool) -> Vec<(&'static str, &'static str, bool)> {
    if iphone {
        vec![("Camera roll", "DCIM", true)]
    } else {
        vec![
            ("Camera", "DCIM/Camera", true),
            ("Screenshots", "DCIM/Screenshots", true),
            ("Screenshots (Pictures)", "Pictures/Screenshots", true),
            ("WhatsApp images", "Android/media/com.whatsapp/WhatsApp/Media/WhatsApp Images", true),
            ("WhatsApp images (old phones)", "WhatsApp/Media/WhatsApp Images", true),
            ("Pictures", "Pictures", false),
            ("Downloads", "Download", false),
        ]
    }
}

pub fn list() -> Result<Vec<PhoneInfo>, String> {
    MtpDevice::list_devices()
        .map(|devs| {
            devs.into_iter()
                .map(|d| {
                    let iphone = d.vendor_id == 0x05ac;
                    let name = match (&d.manufacturer, &d.product) {
                        (_, Some(p)) if iphone => p.clone(),
                        (Some(m), Some(p)) => format!("{m} {p}"),
                        (_, Some(p)) => p.clone(),
                        _ => if iphone { "iPhone".into() } else { "Android phone".into() },
                    };
                    PhoneInfo { id: d.serial_number.clone().unwrap_or_else(|| format!("mtp-{}", d.location_id)), name, iphone }
                })
                .collect()
        })
        .map_err(|e| friendly(&e))
}

pub fn friendly(e: &mtp_rs::Error) -> String {
    use mtp_rs::Error as E;
    match e {
        E::ExclusiveAccess => format!(
            "{BUSY_HINT}. Quit Android File Transfer, Image Capture or Photos and try again{}",
            if cfg!(target_os = "macos") { ", or press \"Free the phone\"." } else { "." }
        ),
        E::Disconnected => "The phone was disconnected. Reconnect it and unlock it.".into(),
        E::AccessDenied => "The phone refused access. Unlock it; on Android choose File transfer, on iPhone tap Trust.".into(),
        E::NotFound => "Phone not found. Reconnect it, unlock it and allow access.".into(),
        other => other.to_string(),
    }
}

/// The macOS camera service and Android File Transfer grab phones as soon as they connect.
pub fn free_device() {
    if cfg!(target_os = "macos") {
        for p in ["ptpcamerad", "Android File Transfer Agent", "Android File Transfer"] {
            let _ = std::process::Command::new("pkill").args(["-x", p]).status();
        }
    }
}

pub async fn open(device_id: &str) -> Result<MtpDevice, String> {
    match MtpDevice::open_by_serial(device_id).await {
        Ok(d) => Ok(d),
        Err(e) => match device_id.strip_prefix("mtp-").and_then(|x| x.parse::<u64>().ok()) {
            Some(loc) => MtpDevice::open_by_location(loc).await.map_err(|e| friendly(&e)),
            None => Err(friendly(&e)),
        },
    }
}

/// One file copied off a phone.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PhoneFile {
    pub origin: PhoneOrigin,
    pub local: PathBuf,
    /// The phone's own preview, for formats this app can't decode (HEIC).
    pub thumb: Option<PathBuf>,
}

/// Everything imported so far, so a second import only copies new files.
#[derive(Default, Serialize, Deserialize)]
pub struct Manifest {
    pub files: Vec<PhoneFile>,
}

impl Manifest {
    fn path() -> PathBuf {
        phones_dir().join("manifest.json")
    }
    pub fn load() -> Manifest {
        std::fs::read(Self::path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }
    pub fn save(&self) {
        let _ = std::fs::create_dir_all(phones_dir());
        if let Ok(j) = serde_json::to_vec_pretty(self) {
            let tmp = Self::path().with_extension("json.tmp");
            if std::fs::write(&tmp, j).is_ok() {
                let _ = std::fs::rename(tmp, Self::path());
            }
        }
    }
    pub fn merge(&mut self, files: Vec<PhoneFile>) {
        for f in files {
            self.files.retain(|o| !(o.origin.device_id == f.origin.device_id && o.origin.storage_id == f.origin.storage_id && o.origin.phone_path == f.origin.phone_path));
            self.files.push(f);
        }
    }
    pub fn by_local(&self) -> HashMap<PathBuf, &PhoneFile> {
        self.files.iter().map(|f| (f.local.clone(), f)).collect()
    }
    pub fn remove(&mut self, o: &PhoneOrigin) {
        self.files.retain(|f| !(f.origin.device_id == o.device_id && f.origin.storage_id == o.storage_id && f.origin.phone_path == o.phone_path));
    }
}

pub fn phones_dir() -> PathBuf {
    crate::storage::work_dir().join("phones")
}

fn safe(s: &str) -> String {
    s.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' || c == ' ' { c } else { '_' }).collect::<String>().trim().to_string()
}

/// Folder on the Mac holding the preview copies of one phone.
pub fn mirror_dir(device_name: &str, device_id: &str) -> PathBuf {
    phones_dir().join(format!("{} ({})", safe(device_name), safe(&device_id[device_id.len().saturating_sub(6)..])))
}

pub fn removed_dir(device_name: &str, device_id: &str) -> PathBuf {
    phones_dir().join("Removed from phone").join(safe(device_name).to_string() + &format!(" ({})", safe(&device_id[device_id.len().saturating_sub(6)..])))
}

fn ext_of(name: &str) -> String {
    name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default()
}

/// Find a folder by path, ignoring case.
async fn find_folder(storage: &Storage, path: &str) -> Result<Option<Option<ObjectHandle>>, String> {
    let mut parent = None;
    for part in path.split('/').filter(|p| !p.is_empty()) {
        let found = storage
            .list_objects(parent)
            .await
            .map_err(|e| friendly(&e))?
            .into_iter()
            .find(|o| o.is_folder() && o.filename.eq_ignore_ascii_case(part));
        match found {
            Some(f) => parent = Some(f.handle),
            None => return Ok(None),
        }
    }
    Ok(Some(parent))
}

struct Found {
    handle: ObjectHandle,
    path: String,
    size: u64,
    modified: i64,
}

async fn collect(storage: &Storage, start: Option<ObjectHandle>, prefix: &str, videos: bool, out: &mut Vec<Found>) -> Result<(), String> {
    let mut stack = vec![(start, prefix.to_string())];
    while let Some((h, pre)) = stack.pop() {
        for o in storage.list_objects(h).await.map_err(|e| friendly(&e))? {
            let path = if pre.is_empty() { o.filename.clone() } else { format!("{pre}/{}", o.filename) };
            if o.is_folder() {
                let lower = o.filename.to_lowercase();
                if !o.filename.starts_with('.') && !SKIP_FOLDERS.contains(&lower.as_str()) {
                    stack.push((Some(o.handle), path));
                }
            } else if o.is_file() && !o.filename.starts_with('.') {
                let ext = ext_of(&o.filename);
                if MEDIA.contains(&ext.as_str()) && (videos || !VIDEO.contains(&ext.as_str())) {
                    let modified = o.modified.as_ref().or(o.created.as_ref()).and_then(|d| d.to_unix_seconds()).unwrap_or(0);
                    out.push(Found { handle: o.handle, path, size: o.size, modified });
                }
            }
        }
    }
    Ok(())
}

pub enum PhoneMsg {
    Progress { done: usize, total: usize, file: String },
    Imported { files: Vec<PhoneFile>, errors: Vec<String> },
    Synced { deleted: Vec<PhoneOrigin>, errors: Vec<String> },
    Failed(String),
}

/// Copy media in `folders` off the phone into `mirror`. Files already copied
/// (same path and size) are not copied again.
pub async fn import_from(
    device: &MtpDevice,
    info: &PhoneInfo,
    folders: &[String],
    videos: bool,
    mirror: &Path,
    progress: &dyn Fn(usize, usize, &str),
) -> (Vec<PhoneFile>, Vec<String>) {
    let mut errors = Vec::new();
    let mut work: Vec<(usize, String, Found)> = Vec::new();
    let storages = match device.storages().await {
        Ok(s) => s,
        Err(e) => return (vec![], vec![friendly(&e)]),
    };
    let multi = storages.len() > 1;
    for (si, storage) in storages.iter().enumerate() {
        let label = safe(&storage.info().description);
        let mut found = Vec::new();
        for folder in folders {
            match find_folder(storage, folder).await {
                Ok(Some(h)) => {
                    if let Err(e) = collect(storage, h, folder.trim_matches('/'), videos, &mut found).await {
                        errors.push(format!("{folder}: {e}"));
                    }
                }
                Ok(None) => {}
                Err(e) => errors.push(format!("{folder}: {e}")),
            }
        }
        // A folder can be inside another chosen folder; keep each file once.
        found.sort_by(|a, b| a.path.cmp(&b.path));
        found.dedup_by(|a, b| a.path == b.path);
        for f in found {
            work.push((si, if multi { label.clone() } else { String::new() }, f));
        }
    }

    let total = work.len();
    let mut files = Vec::new();
    for (i, (si, label, f)) in work.into_iter().enumerate() {
        let storage = &storages[si];
        progress(i, total, &f.path);
        let local = if label.is_empty() { mirror.join(&f.path) } else { mirror.join(&label).join(&f.path) };
        let origin = PhoneOrigin {
            device_id: info.id.clone(),
            device_name: info.name.clone(),
            storage_id: storage.id().0,
            phone_path: f.path.clone(),
            size: f.size,
        };
        let have = std::fs::metadata(&local).map(|m| m.len() == f.size).unwrap_or(false);
        if !have {
            if let Err(e) = download(storage, f.handle, &local, f.size, f.modified).await {
                errors.push(format!("{}: {e}", f.path));
                continue;
            }
        }
        let mut thumb = None;
        if !crate::model::Kind::can_decode(&local) {
            let tpath = mirror.join(".thumbs").join(format!("{}.jpg", safe(&f.path.replace('/', "_"))));
            if tpath.exists() {
                thumb = Some(tpath);
            } else if let Ok(bytes) = storage.thumbnail(f.handle).await {
                if !bytes.is_empty() && std::fs::create_dir_all(tpath.parent().unwrap()).is_ok() && std::fs::write(&tpath, bytes).is_ok() {
                    thumb = Some(tpath);
                }
            }
        }
        files.push(PhoneFile { origin, local, thumb });
    }
    progress(total, total, "");
    (files, errors)
}

async fn download(storage: &Storage, handle: ObjectHandle, local: &Path, size: u64, modified: i64) -> Result<(), String> {
    if let Some(dir) = local.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let part = local.with_extension(format!("{}.part", local.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default()));
    let mut out = std::fs::File::create(&part).map_err(|e| e.to_string())?;
    let mut dl = storage.download_windowed_default(handle).await.map_err(|e| friendly(&e))?;
    let mut got = 0u64;
    while let Some(chunk) = dl.next_window().await {
        let chunk = chunk.map_err(|e| friendly(&e))?;
        got += chunk.len() as u64;
        out.write_all(&chunk).map_err(|e| e.to_string())?;
    }
    out.flush().map_err(|e| e.to_string())?;
    if got != size {
        let _ = std::fs::remove_file(&part);
        return Err(format!("copied {got} of {size} bytes"));
    }
    if modified > 0 {
        let _ = out.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(modified as u64));
    }
    drop(out);
    std::fs::rename(&part, local).map_err(|e| e.to_string())
}

/// Delete the given files on the phone. Each is found again by its path and
/// only deleted when its size still matches what was previewed.
pub async fn delete_on(device: &MtpDevice, targets: &[PhoneOrigin]) -> (Vec<PhoneOrigin>, Vec<String>) {
    let mut deleted = Vec::new();
    let mut errors = Vec::new();
    let mut storages: HashMap<u64, Storage> = HashMap::new();
    let mut listings: HashMap<(u64, String), Vec<mtp_rs::mtp::ObjectInfo>> = HashMap::new();
    for t in targets {
        if !storages.contains_key(&t.storage_id) {
            match device.storage(StorageId(t.storage_id)).await {
                Ok(s) => {
                    storages.insert(t.storage_id, s);
                }
                Err(e) => {
                    errors.push(format!("{}: {}", t.phone_path, friendly(&e)));
                    continue;
                }
            }
        }
        let storage = &storages[&t.storage_id];
        let (folder, name) = t.phone_path.rsplit_once('/').unwrap_or(("", t.phone_path.as_str()));
        let key = (t.storage_id, folder.to_lowercase());
        if !listings.contains_key(&key) {
            let parent = match find_folder(storage, folder).await {
                Ok(Some(h)) => h,
                Ok(None) => {
                    errors.push(format!("{}: folder is gone from the phone", t.phone_path));
                    continue;
                }
                Err(e) => {
                    errors.push(format!("{}: {e}", t.phone_path));
                    continue;
                }
            };
            match storage.list_objects(parent).await {
                Ok(l) => {
                    listings.insert(key.clone(), l);
                }
                Err(e) => {
                    errors.push(format!("{}: {}", t.phone_path, friendly(&e)));
                    continue;
                }
            }
        }
        let obj = listings[&key].iter().find(|o| o.is_file() && o.filename == name).cloned();
        match obj {
            None => {
                // Already gone: count it as done so the Mac side catches up.
                deleted.push(t.clone());
            }
            Some(o) if o.size != t.size => errors.push(format!("{}: changed on the phone since the preview, left alone", t.phone_path)),
            Some(o) => match storage.delete(o.handle).await {
                Ok(()) => deleted.push(t.clone()),
                Err(e) => errors.push(format!("{}: {}", t.phone_path, friendly(&e))),
            },
        }
    }
    (deleted, errors)
}

/// Background import from a real phone.
pub fn start_import(info: PhoneInfo, folders: Vec<String>, videos: bool, repaint: Arc<dyn Fn() + Send + Sync>) -> Receiver<PhoneMsg> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let tx2: Sender<PhoneMsg> = tx.clone();
        let r2 = repaint.clone();
        let progress = move |done: usize, total: usize, file: &str| {
            let _ = tx2.send(PhoneMsg::Progress { done, total, file: file.to_string() });
            r2();
        };
        let msg = futures::executor::block_on(async {
            let device = match open(&info.id).await {
                Ok(d) => d,
                Err(e) => return PhoneMsg::Failed(e),
            };
            let mirror = mirror_dir(&info.name, &info.id);
            let (files, errors) = import_from(&device, &info, &folders, videos, &mirror, &progress).await;
            let _ = device.close().await;
            PhoneMsg::Imported { files, errors }
        });
        let _ = tx.send(msg);
        repaint();
    });
    rx
}

/// Background sync (deletions) to a real phone.
pub fn start_sync(device_id: String, targets: Vec<PhoneOrigin>, repaint: Arc<dyn Fn() + Send + Sync>) -> Receiver<PhoneMsg> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let msg = futures::executor::block_on(async {
            let device = match open(&device_id).await {
                Ok(d) => d,
                Err(e) => return PhoneMsg::Failed(e),
            };
            let (deleted, errors) = delete_on(&device, &targets).await;
            let _ = device.close().await;
            PhoneMsg::Synced { deleted, errors }
        });
        let _ = tx.send(msg);
        repaint();
    });
    rx
}
