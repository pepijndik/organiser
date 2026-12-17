//! Loads thumbnails (and larger previews) on background threads and turns
//! them into GPU textures a few per frame.

use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Key {
    pub id: u64,
    pub large: bool,
}

pub struct Thumbs {
    tex: HashMap<Key, TextureHandle>,
    failed: HashSet<Key>,
    pending: HashSet<Key>,
    tx: Sender<(Key, PathBuf)>,
    rx: Receiver<(Key, Option<ColorImage>)>,
}

impl Thumbs {
    pub fn new(ctx: &egui::Context) -> Self {
        let (tx, jrx) = std::sync::mpsc::channel::<(Key, PathBuf)>();
        let (rtx, rx) = std::sync::mpsc::channel();
        let jrx = Arc::new(Mutex::new(jrx));
        for _ in 0..3 {
            let jrx = jrx.clone();
            let rtx = rtx.clone();
            let ctx = ctx.clone();
            std::thread::spawn(move || loop {
                let job = { jrx.lock().unwrap().recv() };
                let Ok((key, path)) = job else { break };
                let img = load(&path, key.large);
                if rtx.send((key, img)).is_err() {
                    break;
                }
                ctx.request_repaint();
            });
        }
        Thumbs { tex: HashMap::new(), failed: HashSet::new(), pending: HashSet::new(), tx, rx }
    }

    /// Upload finished images (a few per frame so scrolling stays smooth).
    pub fn pump(&mut self, ctx: &egui::Context) {
        for _ in 0..24 {
            let Ok((key, img)) = self.rx.try_recv() else { break };
            self.pending.remove(&key);
            match img {
                Some(img) => {
                    let h = ctx.load_texture(format!("thumb-{}-{}", key.id, key.large), img, TextureOptions::LINEAR);
                    self.tex.insert(key, h);
                }
                None => {
                    self.failed.insert(key);
                }
            }
        }
        // Keep memory bounded: large previews are dropped first.
        if self.tex.len() > 3000 {
            self.tex.retain(|k, _| !k.large);
        }
    }

    pub fn get(&mut self, key: Key, path: Option<&PathBuf>) -> Option<&TextureHandle> {
        if !self.tex.contains_key(&key) && !self.failed.contains(&key) && !self.pending.contains(&key) {
            if let Some(p) = path {
                self.pending.insert(key);
                let _ = self.tx.send((key, p.clone()));
            }
        }
        self.tex.get(&key)
    }

    pub fn forget(&mut self, id: u64) {
        for large in [false, true] {
            let k = Key { id, large };
            self.tex.remove(&k);
            self.failed.remove(&k);
        }
    }
}

fn load(path: &PathBuf, large: bool) -> Option<ColorImage> {
    let img = crate::scan::open_oriented(path)?;
    let img = if large { img.thumbnail(1200, 1200) } else { img };
    let rgba = img.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Some(ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()))
}
