//! Where the app keeps its working data: thumbnails, preview copies of phone
//! photos and the built-in AI models. These can grow to many gigabytes, so the
//! person can put them on any drive. The library itself (a small file) always
//! stays in the app's own folder, so it is never lost when a drive is unplugged.

use crate::model::Library;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, RwLock};

/// The folders inside the working data folder, with a plain name for each.
pub const PARTS: &[(&str, &str)] = &[("thumbs", "Thumbnails"), ("phones", "Phone preview copies"), ("models", "AI models")];

static CACHE: RwLock<Option<PathBuf>> = RwLock::new(None);

#[derive(Serialize, Deserialize, Default)]
struct Location {
    work_dir: Option<PathBuf>,
}

fn location_file() -> PathBuf {
    Library::data_dir().join("location.json")
}

/// The folder the person chose, if any (it may be on a drive that isn't connected).
pub fn chosen() -> Option<PathBuf> {
    std::fs::read(location_file())
        .ok()
        .and_then(|b| serde_json::from_slice::<Location>(&b).ok())
        .and_then(|l| l.work_dir)
}

/// The chosen folder when its drive is not connected right now.
pub fn missing() -> Option<PathBuf> {
    chosen().filter(|p| !p.is_dir())
}

/// Where working data goes now: the chosen folder, or the app's own folder.
pub fn work_dir() -> PathBuf {
    if let Some(p) = CACHE.read().ok().and_then(|c| c.clone()) {
        return p;
    }
    let p = chosen().filter(|p| p.is_dir()).unwrap_or_else(Library::data_dir);
    if let Ok(mut c) = CACHE.write() {
        *c = Some(p.clone());
    }
    p
}

/// Remember a new working data folder (None: the app's own folder).
pub fn set_chosen(dir: Option<PathBuf>) -> Result<(), String> {
    let dir = dir.filter(|d| d != &Library::data_dir());
    std::fs::create_dir_all(Library::data_dir()).map_err(|e| e.to_string())?;
    let json = serde_json::to_vec_pretty(&Location { work_dir: dir }).map_err(|e| e.to_string())?;
    std::fs::write(location_file(), json).map_err(|e| e.to_string())?;
    if let Ok(mut c) = CACHE.write() {
        *c = None;
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub struct Drive {
    pub name: String,
    pub mount: PathBuf,
    pub free: u64,
    pub total: u64,
    pub internal: bool,
}

impl Drive {
    /// The folder the app would use on this drive.
    pub fn folder(&self) -> PathBuf {
        if self.internal {
            Library::data_dir()
        } else {
            self.mount.join("Organiser data")
        }
    }
}

#[cfg(unix)]
pub fn space(path: &Path) -> Option<(u64, u64)> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let c = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` is a valid NUL-terminated path and `s` a properly sized out-parameter.
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    let unit = s.f_frsize as u64;
    Some((s.f_bavail as u64 * unit, s.f_blocks as u64 * unit))
}

#[cfg(unix)]
fn read_only(path: &Path) -> bool {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = CString::new(path.as_os_str().as_bytes()) else { return true };
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: valid NUL-terminated path and a properly sized out-parameter.
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return true;
    }
    (s.f_flag as u64 & libc::ST_RDONLY as u64) != 0
}

#[cfg(not(unix))]
fn read_only(_path: &Path) -> bool {
    false
}

#[cfg(not(unix))]
pub fn space(_path: &Path) -> Option<(u64, u64)> {
    None
}

/// Drives the working data can go on: this computer and connected disks.
pub fn drives() -> Vec<Drive> {
    let mut out = Vec::new();
    if let Some((free, total)) = space(&Library::data_dir().ancestors().last().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("/"))) {
        out.push(Drive { name: "This computer".into(), mount: PathBuf::from("/"), free, total, internal: true });
    }
    let mut roots: Vec<PathBuf> = vec![PathBuf::from("/Volumes"), PathBuf::from("/mnt")];
    if let Some(user) = std::env::var_os("USER") {
        roots.push(PathBuf::from("/media").join(&user));
        roots.push(PathBuf::from("/run/media").join(user));
    }
    let root_dev = std::fs::canonicalize("/").ok();
    for r in roots {
        let Ok(rd) = std::fs::read_dir(&r) else { continue };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            // macOS system volumes are not places for the person's data.
            const SYSTEM: &[&str] = &["Recovery", "Preboot", "VM", "Update", "xarts", "iSCPreboot", "Hardware", "Data"];
            if name.starts_with('.') || name.starts_with("com.apple") || SYSTEM.contains(&name.as_str()) || read_only(&e.path()) {
                continue;
            }
            let path = e.path();
            // On a Mac the system disk also shows up here as a link to "/".
            if std::fs::canonicalize(&path).ok() == root_dev {
                continue;
            }
            if let Some((free, total)) = space(&path) {
                if total > 0 {
                    out.push(Drive { name, mount: path, free, total, internal: false });
                }
            }
        }
    }
    out
}

/// The drive a folder is on (longest matching mount point).
pub fn drive_of<'a>(drives: &'a [Drive], dir: &Path) -> Option<&'a Drive> {
    drives.iter().filter(|d| dir.starts_with(&d.mount)).max_by_key(|d| d.mount.as_os_str().len())
}

/// Bytes used by each part of the working data.
pub fn usage(dir: &Path) -> Vec<(&'static str, u64)> {
    PARTS.iter().map(|(p, label)| (*label, folder_size(&dir.join(p)))).collect()
}

fn folder_size(dir: &Path) -> u64 {
    walkdir::WalkDir::new(dir).into_iter().flatten().filter(|e| e.file_type().is_file()).filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum()
}

pub enum MoveMsg {
    Progress { done: u64, total: u64, file: String },
    Done,
    Failed(String),
}

/// Move the working data from `from` to `to` in the background. Files are copied
/// first; the old ones are removed only after everything arrived intact.
pub fn start_move(from: PathBuf, to: PathBuf, repaint: Arc<dyn Fn() + Send + Sync>) -> Receiver<MoveMsg> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let r = move_all(&from, &to, &|done, total, file| {
            let _ = tx.send(MoveMsg::Progress { done, total, file: file.to_string() });
            repaint();
        });
        let _ = tx.send(match r {
            Ok(()) => MoveMsg::Done,
            Err(e) => MoveMsg::Failed(e),
        });
        repaint();
    });
    rx
}

pub fn move_all(from: &Path, to: &Path, progress: &dyn Fn(u64, u64, &str)) -> Result<(), String> {
    if from == to {
        return Ok(());
    }
    if to.starts_with(from) || from.starts_with(to) {
        return Err("Choose a folder that is not inside the current one".into());
    }
    std::fs::create_dir_all(to).map_err(|e| format!("Can't use {}: {e}", to.display()))?;
    let probe = to.join(".organiser-write-test");
    std::fs::write(&probe, b"ok").map_err(|e| format!("Can't write to {}: {e}", to.display()))?;
    let _ = std::fs::remove_file(probe);

    let mut files = Vec::new();
    for (part, _) in PARTS {
        let src = from.join(part);
        // Same drive and nothing there yet: one quick rename.
        if src.is_dir() && !to.join(part).exists() && std::fs::rename(&src, to.join(part)).is_ok() {
            continue;
        }
        for e in walkdir::WalkDir::new(&src).into_iter().flatten().filter(|e| e.file_type().is_file()) {
            let rel = e.path().strip_prefix(from).unwrap().to_path_buf();
            let len = e.metadata().map(|m| m.len()).unwrap_or(0);
            files.push((rel, len));
        }
    }
    let total: u64 = files.iter().map(|f| f.1).sum();
    if let Some((free, _)) = space(to) {
        if free < total + (64 << 20) {
            return Err(format!("Not enough space: {} needed, {} free", crate::model::human_size(total), crate::model::human_size(free)));
        }
    }
    let mut done = 0u64;
    for (rel, len) in &files {
        let src = from.join(rel);
        let dst = to.join(rel);
        progress(done, total, &rel.to_string_lossy());
        let same = std::fs::metadata(&dst).map(|m| m.len() == *len).unwrap_or(false);
        if !same {
            if let Some(d) = dst.parent() {
                std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
            }
            let part = dst.with_file_name(format!("{}.moving", dst.file_name().unwrap().to_string_lossy()));
            let n = std::fs::copy(&src, &part).map_err(|e| format!("{}: {e}", rel.display()))?;
            if n != *len {
                let _ = std::fs::remove_file(&part);
                return Err(format!("{}: copied {n} of {len} bytes", rel.display()));
            }
            if let Ok(m) = std::fs::metadata(&src).and_then(|m| m.modified()) {
                if let Ok(f) = std::fs::File::options().write(true).open(&part) {
                    let _ = f.set_modified(m);
                }
            }
            std::fs::rename(&part, &dst).map_err(|e| e.to_string())?;
        }
        done += len;
    }
    progress(total, total, "");
    for (part, _) in PARTS {
        let _ = std::fs::remove_dir_all(from.join(part));
    }
    Ok(())
}

/// Point every stored path that lived under `from` to the same place under `to`.
pub fn rebase(p: &mut PathBuf, from: &Path, to: &Path) {
    if let Ok(rel) = p.strip_prefix(from) {
        let rel = rel.to_path_buf();
        *p = to.join(rel);
    }
}
