//! Platform-independent data model. No UI code here, so the same core can be
//! reused by a future Android front end.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
pub enum Kind {
    Photo,
    Video,
    Document,
    Audio,
    Archive,
    Other,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Photo => "Photo",
            Kind::Video => "Video",
            Kind::Document => "Document",
            Kind::Audio => "Audio",
            Kind::Archive => "Archive",
            Kind::Other => "Other",
        }
    }

    pub fn from_path(path: &Path) -> Kind {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        match ext.as_str() {
            "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "tif" | "tiff" | "heic" | "heif"
            | "raw" | "cr2" | "cr3" | "nef" | "arw" | "dng" | "orf" | "rw2" => Kind::Photo,
            "mp4" | "mov" | "m4v" | "avi" | "mkv" | "wmv" | "3gp" | "webm" | "mts" | "m2ts" => {
                Kind::Video
            }
            "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "odt" | "ods" | "odp"
            | "txt" | "rtf" | "md" | "csv" | "pages" | "numbers" | "key" | "epub" | "html"
            | "htm" | "json" | "xml" => Kind::Document,
            "mp3" | "wav" | "flac" | "aac" | "m4a" | "ogg" | "opus" | "aiff" => Kind::Audio,
            "zip" | "rar" | "7z" | "tar" | "gz" | "bz2" | "xz" | "dmg" | "pkg" | "iso" | "exe"
            | "msi" | "apk" | "deb" | "rpm" => Kind::Archive,
            _ => Kind::Other,
        }
    }

    /// Formats the built-in decoder can make a thumbnail of.
    pub fn can_decode(path: &Path) -> bool {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        matches!(
            ext.as_str(),
            "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "tif" | "tiff"
        )
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Action {
    /// Move to the system trash (recoverable).
    Trash,
    /// Move into another folder.
    Move { to: PathBuf },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Suggestion {
    pub action: Action,
    pub reasons: Vec<String>,
    /// 0..1, how sure the rules (or AI) are.
    pub confidence: f32,
    /// Who suggested it: "rules" or "ai".
    pub source: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Decision {
    #[default]
    Undecided,
    /// The person said keep: never suggest again.
    Keep,
}

/// Where a file came from when it was copied off a phone for preview.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PhoneOrigin {
    pub device_id: String,
    pub device_name: String,
    pub storage_id: u64,
    /// Path on the phone, e.g. "DCIM/Camera/IMG_0001.jpg".
    pub phone_path: String,
    /// Size on the phone, checked again before anything is deleted there.
    pub size: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Item {
    pub id: u64,
    pub path: PathBuf,
    pub kind: Kind,
    pub size: u64,
    /// Unix seconds.
    pub modified: i64,
    /// Unix seconds, from photo metadata when present.
    pub taken: Option<i64>,
    pub width: u32,
    pub height: u32,
    pub camera: Option<String>,
    /// Perceptual hash for near-duplicate photos.
    pub phash: Option<u64>,
    /// Quick content fingerprint for exact duplicates.
    pub fingerprint: Option<String>,
    /// Higher is sharper. Laplacian variance on a small greyscale copy.
    pub sharpness: Option<f32>,
    /// 0..1 mean brightness.
    pub brightness: Option<f32>,
    pub is_screenshot: bool,
    /// Tags made by the rules (year, camera, screenshot...).
    pub auto_tags: BTreeSet<String>,
    /// Tags the person added (or accepted from AI).
    pub tags: BTreeSet<String>,
    pub favourite: bool,
    pub decision: Decision,
    pub suggestion: Option<Suggestion>,
    pub ai_caption: Option<String>,
    /// Which AI model described it.
    #[serde(default)]
    pub ai_by: Option<String>,
    /// Thumbnail file in the cache folder, if made.
    pub thumb: Option<PathBuf>,
    /// Members of the same duplicate group share this id.
    pub dup_group: Option<u64>,
    /// Set for files copied off a phone.
    #[serde(default)]
    pub origin: Option<PhoneOrigin>,
    /// The person agreed to delete this from the phone; happens at the next sync.
    #[serde(default)]
    pub phone_delete: bool,
    /// Sample data only: never touches real files.
    #[serde(default)]
    pub demo: bool,
    /// Sample data only: colour seed for the generated picture.
    #[serde(default)]
    pub demo_hue: f32,
}

impl Item {
    pub fn name(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    pub fn date(&self) -> i64 {
        self.taken.unwrap_or(self.modified)
    }

    pub fn all_tags(&self) -> impl Iterator<Item = &String> {
        self.tags.iter().chain(self.auto_tags.iter())
    }

    pub fn has_tag(&self, tag: &str) -> bool {
        self.tags.contains(tag) || self.auto_tags.contains(tag)
    }

    pub fn needs_review(&self) -> bool {
        self.decision != Decision::Keep && self.suggestion.is_some() && !self.phone_delete
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Album {
    pub id: u64,
    pub name: String,
    pub items: BTreeSet<u64>,
    /// What keeps this album up to date, once linked.
    #[serde(default)]
    pub rule: Option<AlbumRule>,
}

/// Which files belong in an album that keeps itself up to date.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum AlbumRule {
    /// Every file with this tag.
    Tag(String),
    /// Every photo taken in this time span (a trip or an event).
    Event { start: i64, end: i64 },
}

/// One proposed change to albums or tags, shown before it is applied.
#[derive(Clone, Debug, PartialEq)]
pub enum PlanStep {
    CreateAlbum { name: String, rule: AlbumRule, items: Vec<u64> },
    /// Add new matching files to an album that already has a rule.
    UpdateAlbum { album: u64, add: Vec<u64> },
    /// Give an existing album a rule (it matches a tag or event) and add what's missing.
    LinkAlbum { album: u64, rule: AlbumRule, add: Vec<u64> },
    /// Use one spelling for a tag that exists in several forms.
    LinkTag { from: String, to: String, items: Vec<u64> },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Settings {
    /// Where "organise" moves files to. Photos go to <root>/Photos/<year>/<month>.
    pub organise_root: Option<PathBuf>,
    pub photo_pattern_month: bool,
    pub blur_threshold: f32,
    pub dark_threshold: f32,
    pub large_video_mb: u64,
    pub old_download_days: i64,
    pub ai_enabled: bool,
    /// "builtin" (model inside the app) or "ollama".
    #[serde(default = "default_engine")]
    pub ai_engine: String,
    pub ai_endpoint: String,
    pub ai_model: String,
    /// Which built-in model is used (see `clip::MODELS`).
    #[serde(default = "default_builtin")]
    pub ai_builtin: String,
    /// Tag spellings linked to the one the person uses ("dog" -> "Pets").
    #[serde(default)]
    pub tag_aliases: BTreeMap<String, String>,
    /// Apply album and tag plans without asking.
    #[serde(default)]
    pub auto_albums: bool,
}

fn default_builtin() -> String {
    "clip-vit-b32".into()
}

fn default_engine() -> String {
    "builtin".into()
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            organise_root: None,
            photo_pattern_month: true,
            blur_threshold: 60.0,
            dark_threshold: 0.12,
            large_video_mb: 500,
            old_download_days: 365,
            ai_enabled: false,
            ai_engine: default_engine(),
            ai_builtin: default_builtin(),
            tag_aliases: BTreeMap::new(),
            auto_albums: false,
            ai_endpoint: "http://localhost:11434".into(),
            ai_model: "llava".into(),
        }
    }
}

/// One file operation, kept so it can be undone.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct JournalEntry {
    pub when: i64,
    pub from: PathBuf,
    /// None when it went to the system trash.
    pub to: Option<PathBuf>,
    pub undone: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Library {
    pub roots: Vec<PathBuf>,
    pub items: Vec<Item>,
    pub albums: Vec<Album>,
    pub settings: Settings,
    pub journal: Vec<JournalEntry>,
    pub next_id: u64,
    pub last_scan: Option<i64>,
    #[serde(skip)]
    pub is_demo: bool,
    /// Proposed album and tag changes (worked out again after each change).
    #[serde(skip)]
    pub plan: Vec<PlanStep>,
}

impl Library {
    pub fn new_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    pub fn item(&self, id: u64) -> Option<&Item> {
        self.items.iter().find(|i| i.id == id)
    }

    pub fn item_mut(&mut self, id: u64) -> Option<&mut Item> {
        self.items.iter_mut().find(|i| i.id == id)
    }

    pub fn all_tags(&self) -> Vec<(String, usize)> {
        let mut counts: std::collections::BTreeMap<String, usize> = Default::default();
        for it in &self.items {
            for t in it.all_tags() {
                *counts.entry(t.clone()).or_default() += 1;
            }
        }
        let mut v: Vec<_> = counts.into_iter().collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        v
    }

    pub fn data_dir() -> PathBuf {
        if let Some(d) = std::env::var_os("ORGANISER_DATA_DIR") {
            return PathBuf::from(d);
        }
        directories::ProjectDirs::from("app", "Organiser", "Organiser")
            .map(|d| d.data_dir().to_path_buf())
            .unwrap_or_else(|| std::env::temp_dir().join("organiser"))
    }

    pub fn thumb_dir() -> PathBuf {
        crate::storage::work_dir().join("thumbs")
    }

    fn file() -> PathBuf {
        Self::data_dir().join("library.json")
    }

    pub fn load() -> Library {
        std::fs::read(Self::file())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        if self.is_demo {
            return;
        }
        let dir = Self::data_dir();
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(json) = serde_json::to_vec(self) {
            let tmp = dir.join("library.json.tmp");
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(tmp, Self::file());
            }
        }
    }
}

pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{bytes} B")
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

pub fn fmt_date(ts: i64) -> String {
    chrono::DateTime::from_timestamp(ts, 0)
        .map(|d| d.with_timezone(&chrono::Local).format("%-d %b %Y").to_string())
        .unwrap_or_else(|| "unknown".into())
}
