//! File operations: move, trash and undo. Every change is written to the
//! journal first so it can be reversed.

use crate::model::{now, Action, JournalEntry, Kind, Library};
use std::path::{Path, PathBuf};

/// A free path: adds " (2)", " (3)"... when the name is taken.
fn free_path(dest: &Path) -> PathBuf {
    if !dest.exists() {
        return dest.to_path_buf();
    }
    let stem = dest.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = dest.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let parent = dest.parent().map(Path::to_path_buf).unwrap_or_default();
    for n in 2.. {
        let p = parent.join(format!("{stem} ({n}){ext}"));
        if !p.exists() {
            return p;
        }
    }
    unreachable!()
}

pub fn move_file(from: &Path, to: &Path) -> Result<PathBuf, String> {
    if !from.exists() {
        return Err(format!("{} no longer exists", from.display()));
    }
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Can't create {}: {e}", dir.display()))?;
    }
    let dest = free_path(to);
    if std::fs::rename(from, &dest).is_ok() {
        return Ok(dest);
    }
    // Different disk: copy, check the size, then remove the original.
    std::fs::copy(from, &dest).map_err(|e| format!("Can't copy: {e}"))?;
    let ok = std::fs::metadata(from).map(|m| m.len()).ok() == std::fs::metadata(&dest).map(|m| m.len()).ok();
    if !ok {
        let _ = std::fs::remove_file(&dest);
        return Err("Copy was incomplete; original kept".into());
    }
    std::fs::remove_file(from).map_err(|e| format!("Copied, but can't remove the original: {e}"))?;
    Ok(dest)
}

#[cfg(not(target_os = "android"))]
fn to_trash(p: &Path) -> Result<(), String> {
    trash::delete(p).map_err(|e| e.to_string())
}

#[cfg(target_os = "android")]
fn to_trash(_p: &Path) -> Result<(), String> {
    Err("The trash is not available on this device yet".into())
}

pub struct Outcome {
    pub done: usize,
    pub errors: Vec<String>,
}

/// Apply an action to items. Sample items are never touched on disk.
pub fn apply(lib: &mut Library, ids: &[u64], action_override: Option<Action>) -> Outcome {
    let mut out = Outcome { done: 0, errors: vec![] };
    let mut removed = Vec::new();
    for &id in ids {
        let Some(it) = lib.item(id) else { continue };
        let action = match (&action_override, &it.suggestion) {
            (Some(a), _) => a.clone(),
            (None, Some(s)) => s.action.clone(),
            (None, None) => continue,
        };
        let from = it.path.clone();
        let demo = it.demo;
        let is_phone = it.origin.is_some();
        // An "exact copy" is checked byte for byte before it goes.
        if action == Action::Trash && !demo {
            if let (Some(g), Some(fp)) = (it.dup_group, it.fingerprint.clone()) {
                let original = lib
                    .items
                    .iter()
                    .find(|o| o.id == g && o.id != id && o.fingerprint.as_ref() == Some(&fp))
                    .map(|o| o.path.clone());
                if let Some(orig) = original {
                    if !crate::scan::files_identical(&from, &orig) {
                        out.errors.push(format!("{}: not identical after all, kept", it.name()));
                        continue;
                    }
                }
            }
        }
        // Phone files: removing only marks them; the phone is changed at the next sync.
        if action == Action::Trash && is_phone {
            if let Some(it) = lib.item_mut(id) {
                it.phone_delete = true;
                it.suggestion = None;
            }
            out.done += 1;
            continue;
        }
        match action {
            Action::Trash => {
                let res = if demo { Ok(()) } else { to_trash(&from) };
                match res {
                    Ok(()) => {
                        lib.journal.push(JournalEntry { when: now(), from, to: None, undone: false });
                        removed.push(id);
                        out.done += 1;
                    }
                    Err(e) => out.errors.push(format!("{}: {e}", from.display())),
                }
            }
            Action::Move { to } => {
                let res = if demo { Ok(to.clone()) } else { move_file(&from, &to) };
                match res {
                    Ok(dest) => {
                        lib.journal.push(JournalEntry { when: now(), from, to: Some(dest.clone()), undone: false });
                        if let Some(it) = lib.item_mut(id) {
                            it.path = dest;
                            it.suggestion = None;
                        }
                        out.done += 1;
                    }
                    Err(e) => out.errors.push(e),
                }
            }
        }
    }
    lib.items.retain(|i| !removed.contains(&i.id));
    for a in lib.albums.iter_mut() {
        a.items.retain(|i| !removed.contains(i));
    }
    out
}

/// Undo one journal entry. Moves are put back; trashed files must be restored
/// from the system trash by the person.
pub fn undo(lib: &mut Library, index: usize) -> Result<(), String> {
    let e = lib.journal.get(index).cloned().ok_or("Nothing to undo")?;
    if e.undone {
        return Err("Already undone".into());
    }
    let Some(to) = e.to.clone() else {
        return Err("This file is in the Trash: open the Trash and choose Put Back".into());
    };
    let is_demo = lib.is_demo;
    let back = if is_demo { e.from.clone() } else { move_file(&to, &e.from)? };
    if let Some(it) = lib.items.iter_mut().find(|i| i.path == to) {
        it.path = back;
    }
    lib.journal[index].undone = true;
    Ok(())
}

/// Open a file with its default app, or show it in the file manager.
pub fn reveal(path: &Path, select: bool) {
    #[cfg(target_os = "macos")]
    {
        let mut c = std::process::Command::new("open");
        if select {
            c.arg("-R");
        }
        let _ = c.arg(path).spawn();
    }
    #[cfg(target_os = "windows")]
    {
        let mut c = std::process::Command::new("explorer");
        if select {
            c.arg(format!("/select,{}", path.display()));
        } else {
            c.arg(path);
        }
        let _ = c.spawn();
    }
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "android")))]
    {
        let target = if select { path.parent().unwrap_or(path) } else { path };
        let _ = std::process::Command::new("xdg-open").arg(target).spawn();
    }
    let _ = (path, select, Kind::Other);
}
