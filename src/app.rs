//! The egui front end.

use crate::ai::{self, AiMsg, AiWorker};
use crate::model::{fmt_date, human_size, Action, Album, Decision, Item, Kind, Library, Suggestion};
use crate::scan::{self, ScanHandle, ScanMsg};
use crate::theme::{self, ACCENT, CARD, CARD_HOVER, DANGER, GOLD, MOVE, MUTED, OK, TEXT};
use crate::thumbs::{Key, Thumbs};
use crate::phone::{self, PhoneInfo, PhoneMsg};
use crate::anim::{self, Activity, Scene};
use crate::storage::{self, Drive, MoveMsg};
use crate::{clip, ops, rules};
use eframe::egui::{self, pos2, vec2, Align, Color32, CornerRadius, Layout, Pos2, Rect, RichText, Sense, Stroke, StrokeKind};
use std::collections::{BTreeSet, HashMap, VecDeque};

mod promo;
pub use promo::Film;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::Arc;

#[derive(Clone, PartialEq, Debug)]
enum View {
    All,
    Photos,
    Videos,
    Documents,
    Other,
    Favourites,
    Review,
    Duplicates,
    Blurry,
    Screenshots,
    Large,
    Organise,
    Phones,
    Plan,
    Album(u64),
    Tag(String),
    History,
    Settings,
}

impl View {
    fn title(&self, lib: &Library) -> String {
        match self {
            View::All => "All files".into(),
            View::Photos => "Photos".into(),
            View::Videos => "Videos".into(),
            View::Documents => "Documents".into(),
            View::Other => "Other files".into(),
            View::Favourites => "Favourites".into(),
            View::Review => "Clean-up suggestions".into(),
            View::Duplicates => "Duplicates".into(),
            View::Blurry => "Blurry & dark".into(),
            View::Screenshots => "Screenshots".into(),
            View::Large => "Large files".into(),
            View::Organise => "Organise into folders".into(),
            View::Phones => "Phones".into(),
            View::Plan => "Albums & tags".into(),
            View::Album(id) => lib.albums.iter().find(|a| a.id == *id).map(|a| a.name.clone()).unwrap_or_default(),
            View::Tag(t) => format!("Tag: {t}"),
            View::History => "History".into(),
            View::Settings => "Settings".into(),
        }
    }

    fn matches(&self, it: &Item, lib: &Library) -> bool {
        match self {
            View::All => true,
            View::Photos => it.kind == Kind::Photo,
            View::Videos => it.kind == Kind::Video,
            View::Documents => it.kind == Kind::Document,
            View::Other => matches!(it.kind, Kind::Other | Kind::Audio | Kind::Archive),
            View::Favourites => it.favourite,
            View::Review => it.needs_review() && matches!(it.suggestion.as_ref().map(|s| &s.action), Some(Action::Trash)),
            View::Duplicates => it.dup_group.is_some(),
            View::Blurry => it.has_tag("blurry") || it.has_tag("dark"),
            View::Screenshots => it.is_screenshot,
            View::Large => it.has_tag("large"),
            View::Organise => it.needs_review() && matches!(it.suggestion.as_ref().map(|s| &s.action), Some(Action::Move { .. })),
            View::Album(id) => lib.albums.iter().any(|a| a.id == *id && a.items.contains(&it.id)),
            View::Tag(t) => it.has_tag(t),
            View::History | View::Settings | View::Phones | View::Plan => false,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Sort {
    Newest,
    Oldest,
    Name,
    Size,
}

enum Confirm {
    Apply(Vec<u64>),
    Trash(Vec<u64>),
    MoveTo(Vec<u64>, PathBuf),
    DeleteAlbum(u64),
}

struct Shot {
    path: PathBuf,
    requested: bool,
    done: Arc<AtomicBool>,
}

pub struct App {
    lib: Library,
    view: View,
    search: String,
    sort: Sort,
    selected: BTreeSet<u64>,
    anchor: Option<u64>,
    thumbs: Thumbs,
    thumb_size: f32,
    list_mode: bool,
    scan_rx: Option<Receiver<ScanMsg>>,
    scan_handle: Option<ScanHandle>,
    scan_done: usize,
    scan_total: usize,
    scan_current: String,
    ai: Option<AiWorker>,
    ai_pending: usize,
    ai_status: String,
    ai_models: Vec<String>,
    toast: Option<(String, f64, bool)>,
    confirm: Option<Confirm>,
    new_tag: String,
    new_album: String,
    adding_album: bool,
    rename_album: Option<(u64, String)>,
    review_filter_sure: bool,
    dirty: bool,
    last_save: f64,
    rev: u64,
    cache: Option<(u64, View, String, Sort, Vec<u64>)>,
    shot: Option<Shot>,
    frame_no: u64,
    styled: bool,
    phones: Vec<PhoneInfo>,
    phone_sel: Option<String>,
    phone_folders: Vec<(String, String, bool)>,
    phone_videos: bool,
    phone_rx: Option<Receiver<PhoneMsg>>,
    phone_task: String,
    phone_progress: (usize, usize, String),
    phone_error: String,
    phones_checked: f64,
    model_dl: Option<(Receiver<Result<(u64, u64), String>>, Arc<AtomicBool>)>,
    model_progress: (u64, u64),
    model_dl_id: String,
    ai_batch: usize,
    ai_words: Vec<String>,
    /// Short finishing animations: (start, seconds, scene, title, detail).
    celebrations: VecDeque<(f64, f64, Scene, String, String)>,
    last_acts: Vec<Activity>,
    storage_rx: Option<Receiver<MoveMsg>>,
    storage_progress: (u64, u64, String),
    storage_move: Option<(PathBuf, PathBuf)>,
    drives: Vec<Drive>,
    drives_checked: f64,
    usage_rx: Option<Receiver<Vec<(&'static str, u64)>>>,
    usage: Vec<(&'static str, u64)>,
    preview_activity: Option<String>,
    /// Folders added since the last finished scan.
    pending_roots: Vec<PathBuf>,
    plan_off: BTreeSet<usize>,
    plan_due: bool,
    plan_at: f64,
    /// A promotion film being recorded (see promo.rs).
    promo: Option<promo::Promo>,
    /// Where key buttons were drawn this frame, for the film's pointer.
    spots: HashMap<String, Rect>,
    settings_scroll: Option<f32>,
}

impl App {
    fn new(ctx: &egui::Context, screenshot: Option<PathBuf>, demo: bool, start_view: Option<String>, film: Option<promo::Promo>) -> Self {
        theme::apply(ctx);
        let use_demo = demo || screenshot.is_some() || film.is_some();
        let lib = if use_demo { crate::demo::library() } else { Library::load() };
        let mut app = App {
            lib,
            view: View::All,
            search: String::new(),
            sort: Sort::Newest,
            selected: BTreeSet::new(),
            anchor: None,
            thumbs: Thumbs::new(ctx),
            thumb_size: 150.0,
            list_mode: false,
            scan_rx: None,
            scan_handle: None,
            scan_done: 0,
            scan_total: 0,
            scan_current: String::new(),
            ai: None,
            ai_pending: 0,
            ai_status: String::new(),
            ai_models: vec![],
            toast: None,
            confirm: None,
            new_tag: String::new(),
            new_album: String::new(),
            adding_album: false,
            rename_album: None,
            review_filter_sure: false,
            dirty: false,
            last_save: 0.0,
            rev: 1,
            cache: None,
            shot: screenshot.map(|path| Shot { path, requested: false, done: Arc::new(AtomicBool::new(false)) }),
            frame_no: 0,
            styled: true,
            phones: vec![],
            phone_sel: None,
            phone_folders: vec![],
            phone_videos: true,
            phone_rx: None,
            phone_task: String::new(),
            phone_progress: (0, 0, String::new()),
            phone_error: String::new(),
            phones_checked: -10.0,
            model_dl: None,
            model_progress: (0, 0),
            model_dl_id: String::new(),
            ai_batch: 0,
            ai_words: vec![],
            celebrations: VecDeque::new(),
            last_acts: vec![],
            storage_rx: None,
            storage_progress: (0, 0, String::new()),
            storage_move: None,
            drives: vec![],
            drives_checked: -10.0,
            usage_rx: None,
            usage: vec![],
            preview_activity: std::env::var("ORGANISER_PREVIEW_ACTIVITY").ok(),
            pending_roots: vec![],
            plan_off: BTreeSet::new(),
            plan_due: false,
            plan_at: 0.0,
            promo: None,
            spots: HashMap::new(),
            settings_scroll: std::env::var("ORGANISER_SETTINGS_SCROLL").ok().and_then(|v| v.parse::<f32>().ok()),
        };
        app.view = match start_view.as_deref() {
            Some("review") => View::Review,
            Some("duplicates") => View::Duplicates,
            Some("organise") => View::Organise,
            Some("documents") => View::Documents,
            Some("settings") => View::Settings,
            Some("history") => View::History,
            Some("phones") => View::Phones,
            Some("albums") => View::Plan,
            _ => View::All,
        };
        if use_demo && app.view == View::All {
            app.selected.insert(2);
            app.anchor = Some(2);
        }
        if let Some(mut p) = film {
            promo::prepare(&mut app, &mut p);
            app.promo = Some(p);
        }
        app
    }

    fn changed(&mut self) {
        self.rev += 1;
        self.dirty = true;
        self.plan_due = true;
    }

    /// Queue a short finishing animation in the activity card.
    fn celebrate(&mut self, ctx: &egui::Context, secs: f64, scene: Scene, title: &str, detail: &str) {
        let now = ctx.input(|i| i.time);
        let start = self.celebrations.back().map(|c| (c.0 + c.1).max(now)).unwrap_or(now);
        self.celebrations.push_back((start, secs, scene, title.to_string(), detail.to_string()));
        ctx.request_repaint();
    }

    fn model_ready(&self, id: &str) -> bool {
        match &self.promo {
            Some(p) => p.have_models.contains(id),
            None => clip::is_downloaded(id),
        }
    }

    fn apply_plan_now(&mut self, ctx: &egui::Context) {
        let steps: Vec<_> = self.lib.plan.iter().enumerate().filter(|(i, _)| !self.plan_off.contains(i)).map(|(_, s)| s.clone()).collect();
        let added = rules::apply_plan(&mut self.lib, &steps);
        self.plan_off.clear();
        rules::plan_refresh(&mut self.lib);
        self.changed();
        self.celebrate(ctx, 1.6, Scene::Sort, "Updating albums and tags", &format!("{} change(s)", steps.len()));
        self.celebrate(ctx, 2.6, Scene::Done, "Albums and tags up to date", &format!("{} change(s), {added} file(s) placed in albums", steps.len()));
    }

    /// The AI in use, in plain words.
    fn ai_label(&self) -> String {
        let s = &self.lib.settings;
        if !s.ai_enabled {
            return "AI off (built-in checks only)".into();
        }
        if s.ai_engine == "builtin" {
            let m = clip::spec(&s.ai_builtin);
            let note = if self.model_ready(&s.ai_builtin) { "" } else { ", not downloaded yet" };
            format!("AI: {} ({}, built-in{note})", m.name, m.tech)
        } else {
            format!("AI: Ollama {}", s.ai_model)
        }
    }

    /// Everything that is going on right now, most important first.
    fn activities(&mut self, now: f64) -> Vec<Activity> {
        let mut acts = Vec::new();
        if let Some(fake) = self.preview_activity.clone() {
            let (scene, title, detail, prog) = match fake.as_str() {
                "sort" => (Scene::Sort, "Sorting 24 file(s)", "Putting each file where it belongs", Some(0.6)),
                "ai" => (Scene::Ai, "AI is looking at your photos", "Balanced (CLIP ViT-B/16) · 18 left", Some(0.45)),
                "phone" => (Scene::PhoneIn, "Copying from Pixel 8", "DCIM/Camera/PXL_20250812_101512.jpg", Some(0.3)),
                "sync" => (Scene::PhoneOut, "Deleting on Pixel 8", "4 agreed file(s)", Some(0.5)),
                "download" => (Scene::Download, "Downloading Balanced AI model", "212 MB of 570 MB", Some(0.37)),
                "move" => (Scene::Move, "Moving working data", "To Samsung T7 · thumbs/1203.jpg", Some(0.7)),
                "done" => (Scene::Done, "Library ready", "1 204 files · 87 suggestions · 12 duplicate groups", Some(1.0)),
                _ => (Scene::Search, "Looking at each file", "Pictures/2024/IMG_2231.HEIC", Some(0.42)),
            };
            acts.push(Activity { id: "preview", scene, title: title.into(), detail: detail.into(), progress: prog, color: ACCENT, can_stop: scene != Scene::Done, age: (now % 4.0) as f32 });
        }
        if self.scan_rx.is_some() {
            let looking = self.scan_done == 0;
            acts.push(Activity {
                id: "scan",
                scene: Scene::Search,
                title: if looking { "Finding your files".into() } else { "Looking at each file".into() },
                detail: if looking { format!("{} found so far", self.scan_total) } else { format!("{} of {} · {}", self.scan_done, self.scan_total, self.scan_current) },
                progress: (!looking && self.scan_total > 0).then(|| self.scan_done as f32 / self.scan_total as f32),
                color: ACCENT,
                can_stop: true,
                age: 0.0,
            });
        }
        if self.ai_pending > 0 {
            let done = self.ai_batch.saturating_sub(self.ai_pending);
            acts.push(Activity {
                id: "ai",
                scene: Scene::Ai,
                title: "AI is looking at your photos".into(),
                detail: format!("{} · {} left", self.ai_label().trim_start_matches("AI: "), self.ai_pending),
                progress: (self.ai_batch > 0).then(|| done as f32 / self.ai_batch as f32),
                color: Color32::from_rgb(170, 140, 255),
                can_stop: true,
                age: 0.0,
            });
        }
        if self.phone_rx.is_some() {
            let (d, t, f) = self.phone_progress.clone();
            let out = self.phone_task.starts_with("Deleting");
            acts.push(Activity {
                id: "phone",
                scene: if out { Scene::PhoneOut } else { Scene::PhoneIn },
                title: self.phone_task.trim_end_matches('…').to_string(),
                detail: if f.is_empty() { format!("{d} of {t}") } else { f },
                progress: (t > 0).then(|| d as f32 / t as f32),
                color: if out { DANGER } else { MOVE },
                can_stop: false,
                age: 0.0,
            });
        }
        if self.model_dl.is_some() {
            let (d, t) = self.model_progress;
            let m = clip::spec(&self.model_dl_id);
            acts.push(Activity {
                id: "download",
                scene: Scene::Download,
                title: format!("Downloading the {} AI model", m.name),
                detail: format!("{} · {} of {}", m.tech, human_size(d), human_size(t.max(1))),
                progress: (t > 0).then(|| d as f32 / t as f32),
                color: ACCENT,
                can_stop: true,
                age: 0.0,
            });
        }
        if self.storage_rx.is_some() {
            let (d, t, f) = self.storage_progress.clone();
            let to = self.storage_move.as_ref().map(|m| m.1.display().to_string()).unwrap_or_default();
            acts.push(Activity {
                id: "move",
                scene: Scene::Move,
                title: "Moving working data".into(),
                detail: if f.is_empty() { format!("To {to}") } else { format!("{} of {} · {f}", human_size(d), human_size(t)) },
                progress: (t > 0).then(|| d as f32 / t as f32),
                color: OK,
                can_stop: false,
                age: 0.0,
            });
        }
        while let Some(c) = self.celebrations.front() {
            if now > c.0 + c.1 {
                self.celebrations.pop_front();
            } else {
                break;
            }
        }
        if let Some((start, _, scene, title, detail)) = self.celebrations.front().filter(|c| now >= c.0) {
            let a = Activity {
                id: "done",
                scene: *scene,
                title: title.clone(),
                detail: detail.clone(),
                progress: if *scene == Scene::Done { Some(1.0) } else { Some(((now - start) / 1.6).min(1.0) as f32) },
                color: if *scene == Scene::Done { OK } else { ACCENT },
                can_stop: false,
                age: (now - start) as f32,
            };
            if acts.is_empty() {
                acts.push(a);
            }
        }
        acts
    }

    fn activity_card(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        let acts = self.activities(now);
        let busy = !acts.is_empty();
        if busy {
            self.last_acts = acts;
        }
        let shown = ctx.animate_bool_with_time(egui::Id::unique("activity-shown"), busy, 0.3);
        if shown <= 0.0 {
            return;
        }
        let words = self.ai_words.clone();
        let stop = anim::card(ctx, &self.last_acts, shown, now as f32, &words);
        match stop {
            Some("scan") => self.stop_scan(ctx, true),
            Some("ai") => {
                self.ai = None;
                self.ai_pending = 0;
                self.ai_batch = 0;
                self.ai_status = "AI stopped".into();
            }
            Some("download") => {
                if let Some((_, c)) = &self.model_dl {
                    c.store(true, Ordering::Relaxed);
                }
            }
            Some("preview") => self.preview_activity = None,
            _ => {}
        }
        ctx.request_repaint();
    }

    /// Big animation while the very first scan runs.
    fn hero(&mut self, ui: &mut egui::Ui) {
        let t = ui.input(|i| i.time) as f32;
        ui.add_space(60.0);
        ui.vertical_centered(|ui| {
            let looking = self.scan_done == 0;
            ui.label(RichText::new(if looking { "Finding your photos and documents" } else { "Looking at each file" }).size(24.0).strong());
            ui.add_space(4.0);
            ui.label(RichText::new("Checking sharpness, brightness, dates and duplicates. Nothing is changed yet.").color(MUTED));
            ui.add_space(16.0);
            let (r, _) = ui.allocate_exact_size(vec2(560.0, 200.0), Sense::hover());
            anim::scene(ui.painter(), r, t, Scene::Search, ACCENT, &[]);
            ui.add_space(12.0);
            let frac = (!looking && self.scan_total > 0).then(|| self.scan_done as f32 / self.scan_total as f32);
            anim::progress_bar(ui, frac, t, ACCENT, 420.0);
            ui.add_space(6.0);
            let txt = if looking { format!("{} files found so far", self.scan_total) } else { format!("{} of {}", self.scan_done, self.scan_total) };
            ui.label(RichText::new(txt).color(MUTED));
            ui.label(RichText::new(truncate(&self.scan_current, 80)).small().color(MUTED));
        });
        ui.ctx().request_repaint();
    }

    // ------------------------------------------------------------------ storage

    fn poll_storage(&mut self, ctx: &egui::Context) {
        let t = ctx.input(|i| i.time);
        if self.view == View::Settings && (t - self.drives_checked > 5.0 || self.drives_checked < 0.0) && self.storage_rx.is_none() && self.promo.is_none() {
            self.drives_checked = t;
            self.drives = storage::drives();
            if self.usage_rx.is_none() {
                let (tx, rx) = std::sync::mpsc::channel();
                let dir = storage::work_dir();
                let c = ctx.clone();
                std::thread::spawn(move || {
                    let _ = tx.send(storage::usage(&dir));
                    c.request_repaint();
                });
                self.usage_rx = Some(rx);
            }
        }
        if let Some(rx) = &self.usage_rx {
            if let Ok(u) = rx.try_recv() {
                self.usage = u;
            }
        }
        let mut done = None;
        if let Some(rx) = &self.storage_rx {
            while let Ok(m) = rx.try_recv() {
                match m {
                    MoveMsg::Progress { done, total, file } => self.storage_progress = (done, total, file),
                    other => done = Some(other),
                }
            }
        }
        let Some(m) = done else { return };
        self.storage_rx = None;
        let Some((from, to)) = self.storage_move.take() else { return };
        match m {
            MoveMsg::Done => {
                if let Err(e) = storage::set_chosen(Some(to.clone())) {
                    self.notify(ctx, e, true);
                    return;
                }
                for (part, _) in storage::PARTS {
                    let (f, n) = (from.join(part), to.join(part));
                    for it in self.lib.items.iter_mut() {
                        storage::rebase(&mut it.path, &f, &n);
                        if let Some(th) = it.thumb.as_mut() {
                            storage::rebase(th, &f, &n);
                        }
                    }
                    for r in self.lib.roots.iter_mut() {
                        storage::rebase(r, &f, &n);
                    }
                    for j in self.lib.journal.iter_mut() {
                        storage::rebase(&mut j.from, &f, &n);
                        if let Some(x) = j.to.as_mut() {
                            storage::rebase(x, &f, &n);
                        }
                    }
                }
                let mut m = phone::Manifest::load();
                for pf in m.files.iter_mut() {
                    storage::rebase(&mut pf.local, &from.join("phones"), &to.join("phones"));
                    if let Some(th) = pf.thumb.as_mut() {
                        storage::rebase(th, &from.join("phones"), &to.join("phones"));
                    }
                }
                m.save();
                self.ai = None;
                self.usage_rx = None;
                self.drives_checked = -10.0;
                self.changed();
                self.lib.save();
                self.celebrate(ctx, 3.0, Scene::Done, "Working data moved", &format!("Now on {}", to.display()));
            }
            MoveMsg::Failed(e) => self.notify(ctx, format!("Could not move the working data: {e}. Nothing was removed."), true),
            MoveMsg::Progress { .. } => {}
        }
    }

    fn start_storage_move(&mut self, ctx: &egui::Context, to: PathBuf) {
        if self.lib.is_demo {
            self.notify(ctx, "Sample data: choose \"Use my own folders\" first", true);
            return;
        }
        if self.scan_rx.is_some() || self.phone_rx.is_some() || self.model_dl.is_some() || self.ai_pending > 0 {
            self.notify(ctx, "Wait until the current task has finished", true);
            return;
        }
        let from = storage::work_dir();
        if from == to {
            return;
        }
        self.lib.save();
        let c = ctx.clone();
        self.storage_rx = Some(storage::start_move(from.clone(), to.clone(), Arc::new(move || c.request_repaint())));
        self.storage_progress = (0, 0, String::new());
        self.storage_move = Some((from, to));
    }

    fn storage_card(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let card = card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width().min(720.0));
            ui.label(RichText::new("Where working data is kept").strong().color(ACCENT));
            ui.label(RichText::new("Thumbnails, preview copies of phone photos and the AI models can take many gigabytes. Put them on any drive; your library list always stays on this computer.").color(MUTED).small());
            ui.add_space(4.0);
            let current = self.promo.as_ref().map(|p| p.work.clone()).unwrap_or_else(storage::work_dir);
            if let Some(m) = storage::missing().filter(|_| self.promo.is_none()) {
                ui.label(RichText::new(format!("The chosen drive is not connected ({}). Using this computer until it is back.", m.display())).color(GOLD).small());
            }
            ui.horizontal(|ui| {
                ui.label("Now:");
                ui.label(RichText::new(current.display().to_string()).monospace().small());
            });
            if !self.usage.is_empty() {
                let total: u64 = self.usage.iter().map(|u| u.1).sum();
                ui.label(RichText::new(format!("{} in total: {}", human_size(total), self.usage.iter().map(|(l, b)| format!("{l} {}", human_size(*b))).collect::<Vec<_>>().join(" · "))).small().color(MUTED));
            }
            ui.add_space(6.0);
            let busy = self.storage_rx.is_some();
            let drives = self.drives.clone();
            let here = storage::drive_of(&drives, &current).map(|d| d.mount.clone());
            for d in &drives {
                let active = here.as_ref() == Some(&d.mount);
                egui::Frame::new().fill(if active { theme::ACCENT_SOFT } else { CARD }).corner_radius(10.0).inner_margin(egui::Margin::symmetric(12, 8)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(30.0, 22.0), Sense::hover());
                        drive_icon(ui.painter(), r, if d.internal { MUTED } else { MOVE });
                        ui.vertical(|ui| {
                            ui.label(RichText::new(&d.name).strong());
                            let used = 1.0 - d.free as f32 / d.total.max(1) as f32;
                            let (br, _) = ui.allocate_exact_size(vec2(220.0, 5.0), Sense::hover());
                            ui.painter().rect_filled(br, 3.0, Color32::from_rgb(20, 21, 27));
                            ui.painter().rect_filled(Rect::from_min_size(br.min, vec2(br.width() * used, br.height())), 3.0, if used > 0.9 { DANGER } else { ACCENT });
                            ui.label(RichText::new(format!("{} free of {}", human_size(d.free), human_size(d.total))).small().color(MUTED));
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if active {
                                ui.label(RichText::new("In use").color(OK));
                            } else {
                                let resp = ui.add_enabled(!busy, egui::Button::new("Use this drive"));
                                self.spots.insert(format!("drive:{}", d.name), resp.rect);
                                if resp.on_hover_text(d.folder().display().to_string()).clicked() {
                                    self.start_storage_move(&ctx, d.folder());
                                }
                            }
                        });
                    });
                });
                ui.add_space(4.0);
            }
            #[cfg(not(target_os = "android"))]
            if ui.add_enabled(!busy, egui::Button::new("Choose another folder…")).clicked() {
                if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                    self.start_storage_move(&ctx, dir);
                }
            }
        });
        self.spots.insert("storage-card".into(), card.response.rect);
    }

    // ------------------------------------------------------------------ albums & tags plan

    fn plan_page(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.label(RichText::new("Albums & tags").size(22.0).strong());
        ui.label(RichText::new("Organiser checks which albums and tags you already have. It links matching ones, adds new files to albums that keep themselves up to date, and suggests new albums for trips and subjects.").color(MUTED));
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let n = self.lib.plan.len() - self.plan_off.iter().filter(|i| **i < self.lib.plan.len()).count();
            let resp = ui.add_enabled(n > 0, egui::Button::new(RichText::new(format!("Apply {n} change(s)")).color(Color32::WHITE)).fill(ACCENT));
            self.spots.insert("plan-apply".into(), resp.rect);
            if resp.clicked() {
                self.apply_plan_now(&ctx);
            }
            if ui.checkbox(&mut self.lib.settings.auto_albums, "Do this automatically from now on").changed() {
                rules::plan_refresh(&mut self.lib);
                self.changed();
            }
        });
        ui.add_space(8.0);
        if self.lib.plan.is_empty() {
            card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("Everything is up to date.").color(OK));
                let linked = self.lib.albums.iter().filter(|a| a.rule.is_some()).count();
                ui.label(RichText::new(format!("{linked} album(s) keep themselves up to date. New files are added after each scan.")).small().color(MUTED));
            });
            return;
        }
        let plan = self.lib.plan.clone();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for (i, step) in plan.iter().enumerate() {
                let (title, detail) = rules::describe(&self.lib, step);
                let (icon, col) = match step {
                    crate::model::PlanStep::CreateAlbum { .. } => ("plus", OK),
                    crate::model::PlanStep::UpdateAlbum { .. } => ("album", MOVE),
                    crate::model::PlanStep::LinkAlbum { .. } => ("album", ACCENT),
                    crate::model::PlanStep::LinkTag { .. } => ("tag", GOLD),
                };
                card_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let mut on = !self.plan_off.contains(&i);
                        if ui.checkbox(&mut on, "").changed() {
                            if on {
                                self.plan_off.remove(&i);
                            } else {
                                self.plan_off.insert(i);
                            }
                        }
                        let (r, _) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::hover());
                        ui.painter().circle_filled(r.center(), 11.0, col.gamma_multiply(0.25));
                        draw_icon(ui.painter(), r.center(), icon, col);
                        ui.vertical(|ui| {
                            ui.label(RichText::new(title).strong());
                            ui.label(RichText::new(detail).small().color(MUTED));
                        });
                    });
                    let ids: Vec<u64> = rules::step_items(step).iter().copied().take(8).collect();
                    if !ids.is_empty() {
                        ui.horizontal(|ui| {
                            ui.add_space(30.0);
                            for id in &ids {
                                if let Some(it) = self.lib.item(*id).cloned() {
                                    let (r, resp) = ui.allocate_exact_size(vec2(46.0, 46.0), Sense::click());
                                    let p = ui.painter_at(r);
                                    self.paint_thumb(ui, &p, &it, r, false);
                                    if resp.on_hover_text(it.name()).clicked() {
                                        self.selected = [*id].into_iter().collect();
                                        self.view = View::All;
                                    }
                                }
                            }
                            let more = rules::step_items(step).len().saturating_sub(ids.len());
                            if more > 0 {
                                ui.label(RichText::new(format!("+{more}")).color(MUTED));
                            }
                        });
                    }
                });
                ui.add_space(6.0);
            }
        });
    }


    fn notify(&mut self, ctx: &egui::Context, msg: impl Into<String>, error: bool) {
        self.toast = Some((msg.into(), ctx.input(|i| i.time) + 4.0, error));
    }

    fn visible(&mut self) -> Vec<u64> {
        let q = self.search.trim().to_lowercase();
        if let Some((rev, v, s, sort, ids)) = &self.cache {
            if *rev == self.rev && *v == self.view && *s == q && *sort == self.sort {
                return ids.clone();
            }
        }
        let lib = &self.lib;
        let mut items: Vec<&Item> = lib
            .items
            .iter()
            .filter(|it| self.view.matches(it, lib))
            .filter(|it| {
                q.is_empty()
                    || it.name().to_lowercase().contains(&q)
                    || it.all_tags().any(|t| t.to_lowercase().contains(&q))
                    || it.ai_caption.as_ref().map(|c| c.to_lowercase().contains(&q)).unwrap_or(false)
            })
            .collect();
        match self.sort {
            Sort::Newest => items.sort_by(|a, b| b.date().cmp(&a.date())),
            Sort::Oldest => items.sort_by(|a, b| a.date().cmp(&b.date())),
            Sort::Name => items.sort_by_key(|a| a.name().to_lowercase()),
            Sort::Size => items.sort_by(|a, b| b.size.cmp(&a.size)),
        }
        if self.view == View::Duplicates {
            items.sort_by_key(|a| (a.dup_group, std::cmp::Reverse(a.size)));
        }
        let ids: Vec<u64> = items.iter().map(|i| i.id).collect();
        self.cache = Some((self.rev, self.view.clone(), q, self.sort, ids.clone()));
        ids
    }

    // ------------------------------------------------------------------ actions

    fn leave_demo(&mut self) {
        if self.lib.is_demo {
            self.lib = Library::load();
            self.selected.clear();
            self.view = View::All;
            self.changed();
        }
    }

    #[cfg(not(target_os = "android"))]
    fn add_folder(&mut self, ctx: &egui::Context) {
        if let Some(dir) = rfd::FileDialog::new().set_title("Choose a folder to organise").pick_folder() {
            self.leave_demo();
            // A scan that is still running is stopped and started again with the new folder.
            if self.scan_rx.is_some() {
                self.stop_scan(ctx, false);
            }
            if !self.lib.roots.contains(&dir) {
                self.lib.roots.push(dir.clone());
                self.pending_roots.push(dir);
            }
            self.start_scan(ctx);
        }
    }

    #[cfg(target_os = "android")]
    fn add_folder(&mut self, _ctx: &egui::Context) {}

    /// Stop the running scan. Folders added for it that were never scanned are
    /// dropped again (when `drop_new`), so they are not used next time.
    fn stop_scan(&mut self, ctx: &egui::Context, drop_new: bool) {
        if let Some(h) = self.scan_handle.take() {
            h.cancel.store(true, Ordering::Relaxed);
        }
        self.scan_rx = None;
        self.scan_done = 0;
        self.scan_total = 0;
        self.scan_current.clear();
        if drop_new && !self.pending_roots.is_empty() {
            let names: Vec<String> = self.pending_roots.iter().map(|r| r.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()).collect();
            let pending = std::mem::take(&mut self.pending_roots);
            self.lib.roots.retain(|r| !pending.contains(r));
            self.changed();
            self.notify(ctx, format!("Scan stopped. {} was not added.", names.join(", ")), false);
        } else if drop_new {
            self.notify(ctx, "Scan stopped. Nothing was changed.", false);
        }
    }

    fn start_scan(&mut self, ctx: &egui::Context) {
        if self.scan_rx.is_some() || self.lib.is_demo || self.lib.roots.is_empty() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let c = ctx.clone();
        let handle = scan::start(
            self.lib.roots.clone(),
            self.lib.items.clone(),
            self.lib.next_id,
            tx,
            Arc::new(move || c.request_repaint()),
        );
        self.scan_rx = Some(rx);
        self.scan_handle = Some(handle);
        self.scan_done = 0;
        self.scan_total = 0;
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let mut finished = None;
        let mut cancelled = false;
        if let Some(rx) = &self.scan_rx {
            while let Ok(m) = rx.try_recv() {
                match m {
                    ScanMsg::Found(n) => self.scan_total = n,
                    ScanMsg::Progress { done, total, current } => {
                        self.scan_done = done;
                        self.scan_total = total;
                        self.scan_current = current;
                    }
                    ScanMsg::Finished { items, skipped } => finished = Some((items, skipped)),
                    ScanMsg::Cancelled => cancelled = true,
                }
            }
        }
        if cancelled {
            self.scan_rx = None;
            self.scan_handle = None;
        }
        if let Some((items, skipped)) = finished {
            self.scan_rx = None;
            self.scan_handle = None;
            self.pending_roots.clear();
            let n = items.len();
            self.lib.next_id = self.lib.next_id.max(items.iter().map(|i| i.id).max().unwrap_or(0));
            let ids: BTreeSet<u64> = items.iter().map(|i| i.id).collect();
            self.lib.items = items;
            for a in self.lib.albums.iter_mut() {
                a.items.retain(|i| ids.contains(i));
            }
            self.lib.last_scan = Some(crate::model::now());
            attach_phone_origins(&mut self.lib);
            rules::analyse(&mut self.lib);
            self.changed();
            let review = self.lib.items.iter().filter(|i| i.needs_review()).count();
            let groups: BTreeSet<u64> = self.lib.items.iter().filter_map(|i| i.dup_group).collect();
            self.celebrate(ctx, 1.8, Scene::Sort, "Sorting your library", "Grouping duplicates, picking the best copies, making suggestions");
            self.celebrate(ctx, 3.0, Scene::Done, "Library ready", &format!("{n} files · {review} suggestions · {} duplicate groups", groups.len()));
            let extra = if skipped > 0 { format!(", {skipped} unreadable") } else { String::new() };
            self.notify(ctx, format!("Scan finished: {n} files, {review} suggestions{extra}"), false);
        }

        let mut answers = Vec::new();
        if let Some(w) = &self.ai {
            while let Ok(m) = w.answers.try_recv() {
                answers.push(m);
            }
        }
        for m in answers {
            match m {
                AiMsg::Answer { id, answer } => {
                    self.ai_pending = self.ai_pending.saturating_sub(1);
                    let by = self.ai_label();
                    for t in &answer.tags {
                        if !self.ai_words.contains(t) {
                            self.ai_words.push(t.clone());
                        }
                    }
                    if self.ai_words.len() > 12 {
                        let extra = self.ai_words.len() - 12;
                        self.ai_words.drain(..extra);
                    }
                    let aliases = self.lib.settings.tag_aliases.clone();
                    if let Some(it) = self.lib.item_mut(id) {
                        it.ai_caption = Some(answer.caption.clone()).filter(|c| !c.is_empty());
                        it.ai_by = Some(by);
                        for t in answer.tags {
                            it.tags.insert(aliases.get(&t.to_lowercase()).cloned().unwrap_or(t));
                        }
                        if answer.verdict == "delete" && it.decision != Decision::Keep {
                            it.suggestion = Some(Suggestion {
                                action: Action::Trash,
                                reasons: vec![format!("AI: {}", if answer.reason.is_empty() { "looks like junk" } else { &answer.reason })],
                                confidence: 0.7,
                                source: "ai".into(),
                            });
                        }
                    }
                    self.ai_status = format!("AI answered ({} left)", self.ai_pending);
                    if self.ai_pending == 0 {
                        let n = self.ai_batch;
                        self.celebrate(ctx, 3.0, Scene::Done, "AI is done", &format!("Looked at {n} photo(s) with {}", self.ai_label()));
                        rules::plan_refresh(&mut self.lib);
                    }
                    self.changed();
                }
                AiMsg::Failed { id, error } => {
                    self.ai_pending = self.ai_pending.saturating_sub(1);
                    if self.ai_pending == 0 {
                        self.ai_batch = 0;
                    }
                    let name = self.lib.item(id).map(|i| i.name()).unwrap_or_default();
                    self.ai_status = format!("{name}: {error}");
                }
                AiMsg::Status(t) => self.ai_status = t,
                AiMsg::Idle => {}
            }
        }
    }

    fn ask_ai(&mut self, ctx: &egui::Context, ids: Vec<u64>) {
        if self.lib.is_demo {
            self.notify(ctx, "AI works on your own folders, not on the sample data", true);
            return;
        }
        let s = &self.lib.settings;
        if !s.ai_enabled {
            self.notify(ctx, "Turn on the AI in Settings first", true);
            return;
        }
        if s.ai_engine == "builtin" && !clip::is_downloaded(&s.ai_builtin) {
            self.notify(ctx, "Download the built-in AI model first (Settings)", true);
            return;
        }
        if s.ai_engine != "builtin" && !ai::is_local(&s.ai_endpoint) {
            self.notify(ctx, "For privacy the Ollama address must be on this computer (localhost)", true);
            return;
        }
        if self.ai.is_none() {
            let c = ctx.clone();
            let model = if s.ai_engine == "builtin" { s.ai_builtin.clone() } else { s.ai_model.clone() };
            self.ai = Some(ai::spawn_worker(s.ai_engine.clone(), s.ai_endpoint.clone(), model, Arc::new(move || c.request_repaint())));
        }
        let mut n = 0;
        for id in ids {
            if let Some(it) = self.lib.item(id) {
                if it.kind != Kind::Photo {
                    continue;
                }
                // HEIC and RAW are read through their preview.
                let src = if Kind::can_decode(&it.path) { Some(it.path.clone()) } else { it.thumb.clone() };
                if let Some(src) = src {
                    let _ = self.ai.as_ref().unwrap().jobs.send((id, src));
                    n += 1;
                }
            }
        }
        if self.ai_pending == 0 {
            self.ai_batch = 0;
        }
        self.ai_pending += n;
        self.ai_batch += n;
        self.ai_status = format!("Asking AI about {} photo(s)…", self.ai_pending);
        if n == 0 {
            self.notify(ctx, "AI can look at photos only", true);
        }
    }

    fn start_model_download(&mut self, ctx: &egui::Context, id: &str) {
        if self.model_dl.is_some() || self.storage_rx.is_some() {
            return;
        }
        self.model_dl_id = id.to_string();
        self.model_progress = (0, clip::spec(id).mb << 20);
        let id = id.to_string();
        let (tx, rx) = std::sync::mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let c2 = cancel.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let t2 = tx.clone();
            let cx = ctx.clone();
            let r = clip::download(&id, &move |d, t| {
                let _ = t2.send(Ok((d, t)));
                cx.request_repaint();
            }, &c2);
            let _ = tx.send(r.map(|_| (u64::MAX, u64::MAX)));
            ctx.request_repaint();
        });
        self.model_dl = Some((rx, cancel));
    }

    fn poll_phone(&mut self, ctx: &egui::Context) {
        let t = ctx.input(|i| i.time);
        if (self.view == View::Phones && t - self.phones_checked > 3.0 && self.phone_rx.is_none()) || self.phones_checked < 0.0 {
            self.phones_checked = t;
            if !self.lib.is_demo {
                match phone::list() {
                    Ok(p) => {
                        self.phones = p;
                        if self.phone_sel.as_ref().map(|s| !self.phones.iter().any(|p| &p.id == s)).unwrap_or(true) {
                            self.phone_sel = self.phones.first().map(|p| p.id.clone());
                            self.phone_folders = self.phones.first().map(|p| phone::default_folders(p.iphone).into_iter().map(|(a, b, c)| (a.to_string(), b.to_string(), c)).collect()).unwrap_or_default();
                        }
                    }
                    Err(e) => self.phone_error = e,
                }
            }
            if self.view == View::Phones {
                ctx.request_repaint_after(std::time::Duration::from_secs(3));
            }
        }
        // model download progress
        let mut finished_dl = None;
        if let Some((rx, _)) = &self.model_dl {
            while let Ok(m) = rx.try_recv() {
                match m {
                    Ok((d, t)) if d == u64::MAX && t == u64::MAX => finished_dl = Some(Ok(())),
                    Ok(p) => self.model_progress = p,
                    Err(e) => finished_dl = Some(Err(e)),
                }
            }
        }
        if let Some(r) = finished_dl {
            self.model_dl = None;
            match r {
                Ok(()) => {
                    self.lib.settings.ai_enabled = true;
                    self.lib.settings.ai_engine = "builtin".into();
                    self.lib.settings.ai_builtin = self.model_dl_id.clone();
                    self.ai = None;
                    self.dirty = true;
                    self.usage_rx = None;
                    self.drives_checked = -10.0;
                    let m = clip::spec(&self.model_dl_id);
                    self.celebrate(ctx, 3.0, Scene::Done, "AI model ready", &format!("{} ({}) runs on this Mac, also offline", m.name, m.tech));
                }
                Err(e) => self.notify(ctx, e, true),
            }
        }

        let mut done = None;
        if let Some(rx) = &self.phone_rx {
            while let Ok(m) = rx.try_recv() {
                match m {
                    PhoneMsg::Progress { done, total, file } => self.phone_progress = (done, total, file),
                    other => done = Some(other),
                }
            }
        }
        let Some(m) = done else { return };
        self.phone_rx = None;
        self.phone_task.clear();
        match m {
            PhoneMsg::Imported { files, errors } => {
                let n = files.len();
                if let Some(first) = files.first() {
                    let root = phone::mirror_dir(&first.origin.device_name, &first.origin.device_id);
                    if !self.lib.roots.contains(&root) {
                        self.lib.roots.push(root);
                    }
                }
                let mut m = phone::Manifest::load();
                m.merge(files);
                m.save();
                self.phone_error = errors.join("\n");
                self.celebrate(ctx, 2.5, Scene::Done, "Copied from the phone", &format!("{n} file(s) ready for the preview"));
                if !errors.is_empty() {
                    self.notify(ctx, format!("Copied {n} file(s); {} problem(s), see Phones", errors.len()), true);
                }
                self.start_scan(ctx);
            }
            PhoneMsg::Synced { deleted, errors } => {
                let n = deleted.len();
                let mut manifest = phone::Manifest::load();
                for o in &deleted {
                    manifest.remove(o);
                    let Some(pos) = self.lib.items.iter().position(|i| i.origin.as_ref() == Some(o)) else { continue };
                    let it = self.lib.items.remove(pos);
                    // Keep the Mac copy as a safety net.
                    let keep = phone::removed_dir(&o.device_name, &o.device_id).join(&o.phone_path);
                    if let Ok(dest) = ops::move_file(&it.path, &keep) {
                        self.lib.journal.push(crate::model::JournalEntry { when: crate::model::now(), from: it.path.clone(), to: Some(dest), undone: false });
                    }
                }
                manifest.save();
                rules::analyse(&mut self.lib);
                self.changed();
                self.phone_error = errors.join("\n");
                if errors.is_empty() {
                    self.celebrate(ctx, 3.0, Scene::Done, "Phone synced", &format!("{n} file(s) deleted on the phone; copies kept on this Mac"));
                } else {
                    self.notify(ctx, format!("Deleted {n}; {} could not be deleted (see Phones)", errors.len()), true);
                }
            }
            PhoneMsg::Failed(e) => {
                self.phone_error = e.clone();
                self.notify(ctx, e, true);
            }
            PhoneMsg::Progress { .. } => {}
        }
    }

    fn run_confirm(&mut self, ctx: &egui::Context, c: Confirm) {
        let (out, verb) = match c {
            Confirm::Apply(ids) => (ops::apply(&mut self.lib, &ids, None), "Done"),
            Confirm::Trash(ids) => (ops::apply(&mut self.lib, &ids, Some(Action::Trash)), "Moved to Trash"),
            Confirm::MoveTo(ids, dir) => {
                let mut out = ops::Outcome { done: 0, errors: vec![] };
                for id in ids {
                    if let Some(it) = self.lib.item(id) {
                        let to = dir.join(it.path.file_name().unwrap_or_default());
                        let o = ops::apply(&mut self.lib, &[id], Some(Action::Move { to }));
                        out.done += o.done;
                        out.errors.extend(o.errors);
                    }
                }
                (out, "Moved")
            }
            Confirm::DeleteAlbum(id) => {
                self.lib.albums.retain(|a| a.id != id);
                if self.view == View::Album(id) {
                    self.view = View::All;
                }
                self.changed();
                return;
            }
        };
        self.selected.retain(|id| self.lib.item(*id).is_some());
        // Organised files stay in the library on the next scan.
        if let Some(root) = self.lib.settings.organise_root.clone() {
            let moved_there = self.lib.items.iter().any(|i| i.path.starts_with(&root));
            if moved_there && !self.lib.roots.iter().any(|r| root.starts_with(r)) && !self.lib.is_demo {
                self.lib.roots.push(root);
            }
        }
        rules::analyse(&mut self.lib);
        self.changed();
        if out.errors.is_empty() {
            if out.done > 0 {
                self.celebrate(ctx, 1.6, Scene::Sort, &format!("Sorting {} file(s)", out.done), "Putting each file where it belongs");
                self.celebrate(ctx, 2.6, Scene::Done, verb, &format!("{} file(s). You can undo this in History.", out.done));
            }
        } else {
            self.notify(ctx, format!("{verb}: {}. Problems: {}", out.done, out.errors.join("; ")), true);
        }
    }

    fn keep(&mut self, ids: &[u64]) {
        for id in ids {
            if let Some(it) = self.lib.item_mut(*id) {
                it.decision = Decision::Keep;
                it.suggestion = None;
            }
        }
        self.changed();
    }

    fn click_item(&mut self, ui: &egui::Ui, id: u64, visible: &[u64]) {
        let m = ui.input(|i| i.modifiers);
        if m.shift {
            if let Some(a) = self.anchor {
                let (pa, pb) = (visible.iter().position(|x| *x == a), visible.iter().position(|x| *x == id));
                if let (Some(pa), Some(pb)) = (pa, pb) {
                    let (lo, hi) = (pa.min(pb), pa.max(pb));
                    for x in &visible[lo..=hi] {
                        self.selected.insert(*x);
                    }
                    return;
                }
            }
        }
        if m.command {
            if !self.selected.remove(&id) {
                self.selected.insert(id);
            }
        } else {
            self.selected.clear();
            self.selected.insert(id);
        }
        self.anchor = Some(id);
    }

    // ------------------------------------------------------------------ panels

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::hover());
            logo(ui.painter(), r);
            ui.label(RichText::new("Organiser").size(18.0).strong());
            ui.add_space(14.0);
            let resp = ui.button("+  Add folder");
            self.spots.insert("add-folder".into(), resp.rect);
            if resp.on_hover_text("Choose a folder with photos or documents").clicked() {
                self.add_folder(&ctx);
            }
            let can_scan = !self.lib.roots.is_empty() && self.scan_rx.is_none() && !self.lib.is_demo;
            if ui.add_enabled(can_scan, egui::Button::new("Rescan")).clicked() {
                self.start_scan(&ctx);
            }
            ui.add_space(10.0);
            let te = egui::TextEdit::singleline(&mut self.search)
                .hint_text("Search names, tags, descriptions…")
                .desired_width(280.0);
            if ui.add(te).changed() {
                self.selected.clear();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.selectable_label(self.list_mode, "List").clicked() {
                    self.list_mode = true;
                }
                if ui.selectable_label(!self.list_mode, "Grid").clicked() {
                    self.list_mode = false;
                }
                if !self.list_mode {
                    ui.add(egui::Slider::new(&mut self.thumb_size, 90.0..=260.0).show_value(false));
                }
                egui::ComboBox::from_id_salt("sort")
                    .selected_text(match self.sort {
                        Sort::Newest => "Newest first",
                        Sort::Oldest => "Oldest first",
                        Sort::Name => "Name",
                        Sort::Size => "Biggest first",
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.sort, Sort::Newest, "Newest first");
                        ui.selectable_value(&mut self.sort, Sort::Oldest, "Oldest first");
                        ui.selectable_value(&mut self.sort, Sort::Name, "Name");
                        ui.selectable_value(&mut self.sort, Sort::Size, "Biggest first");
                    });
            });
        });
        if self.lib.is_demo && self.promo.is_none() {
            ui.horizontal(|ui| {
                ui.label(RichText::new("You are looking at sample data. Nothing on your disk is changed.").color(GOLD).small());
                if ui.small_button("Use my own folders").clicked() {
                    self.leave_demo();
                }
            });
        }
        ui.add_space(4.0);
    }

    fn nav(&mut self, ui: &mut egui::Ui, icon: &str, label: &str, count: Option<usize>, view: View) {
        let active = self.view == view;
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::click());
        self.spots.insert(label.to_string(), rect);
        let hover = ui.ctx().animate_bool_with_time(resp.id.with("hover"), resp.hovered() || active, 0.15);
        if hover > 0.0 {
            let fill = if active { theme::ACCENT_SOFT } else { CARD };
            let grow = (1.0 - hover) * 6.0;
            ui.painter().rect_filled(rect.shrink2(vec2(grow, 0.0)), 6.0, fill.gamma_multiply(hover));
        }
        if active {
            ui.painter().rect_filled(Rect::from_min_size(rect.left_top() + vec2(0.0, 5.0), vec2(3.0, rect.height() - 10.0)), 2.0, ACCENT);
        }
        let col = if active { TEXT } else { Color32::from_rgb(200, 201, 210) };
        draw_icon(ui.painter(), rect.left_center() + vec2(14.0, 0.0), icon, if active { ACCENT } else { MUTED });
        ui.painter().text(rect.left_center() + vec2(30.0, 0.0), egui::Align2::LEFT_CENTER, label, egui::FontId::proportional(13.5), col);
        if let Some(c) = count {
            ui.painter().text(rect.right_center() - vec2(8.0, 0.0), egui::Align2::RIGHT_CENTER, c.to_string(), egui::FontId::proportional(12.0), MUTED);
        }
        if resp.clicked() {
            self.view = view;
            self.selected.clear();
        }
    }

    fn section(ui: &mut egui::Ui, title: &str) {
        ui.add_space(10.0);
        ui.label(RichText::new(title).size(11.0).color(MUTED).strong());
        ui.add_space(2.0);
    }

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        let count = |f: &dyn Fn(&Item) -> bool, lib: &Library| lib.items.iter().filter(|i| f(i)).count();
        let lib = &self.lib;
        let c_all = lib.items.len();
        let c_ph = count(&|i| i.kind == Kind::Photo, lib);
        let c_vi = count(&|i| i.kind == Kind::Video, lib);
        let c_do = count(&|i| i.kind == Kind::Document, lib);
        let c_ot = count(&|i| matches!(i.kind, Kind::Other | Kind::Audio | Kind::Archive), lib);
        let c_fav = count(&|i| i.favourite, lib);
        let c_rev = count(&|i| View::Review.matches(i, lib), lib);
        let c_dup = count(&|i| i.dup_group.is_some(), lib);
        let c_blur = count(&|i| i.has_tag("blurry") || i.has_tag("dark"), lib);
        let c_ss = count(&|i| i.is_screenshot, lib);
        let c_large = count(&|i| i.has_tag("large"), lib);
        let c_org = count(&|i| View::Organise.matches(i, lib), lib);
        let c_phone = count(&|i| i.phone_delete, lib);
        let albums: Vec<(u64, String, usize)> = lib.albums.iter().map(|a| (a.id, a.name.clone(), a.items.len())).collect();
        let tags: Vec<(String, usize)> = lib
            .all_tags()
            .into_iter()
            .filter(|(t, _)| !matches!(t.as_str(), "photo" | "video" | "document" | "other" | "audio" | "archive"))
            .take(14)
            .collect();

        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            Self::section(ui, "LIBRARY");
            self.nav(ui, "all", "All files", Some(c_all), View::All);
            self.nav(ui, "photo", "Photos", Some(c_ph), View::Photos);
            self.nav(ui, "video", "Videos", Some(c_vi), View::Videos);
            self.nav(ui, "doc", "Documents", Some(c_do), View::Documents);
            self.nav(ui, "other", "Other", Some(c_ot), View::Other);
            self.nav(ui, "star", "Favourites", Some(c_fav), View::Favourites);

            Self::section(ui, "CLEAN UP");
            self.nav(ui, "spark", "Suggestions", Some(c_rev), View::Review);
            self.nav(ui, "dup", "Duplicates", Some(c_dup), View::Duplicates);
            self.nav(ui, "blur", "Blurry & dark", Some(c_blur), View::Blurry);
            self.nav(ui, "screen", "Screenshots", Some(c_ss), View::Screenshots);
            self.nav(ui, "large", "Large files", Some(c_large), View::Large);
            self.nav(ui, "move", "Organise", Some(c_org), View::Organise);

            Self::section(ui, "PHONES");
            self.nav(ui, "screen", if c_phone > 0 { "Phone sync (waiting)" } else { "Phones & sync" }, Some(c_phone), View::Phones);

            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("ALBUMS").size(11.0).color(MUTED).strong());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.small_button("+").on_hover_text("New album").clicked() {
                        self.adding_album = true;
                    }
                });
            });
            if self.adding_album {
                let r = ui.add(egui::TextEdit::singleline(&mut self.new_album).hint_text("Album name, then Enter"));
                r.request_focus();
                if r.lost_focus() {
                    let name = self.new_album.trim().to_string();
                    if !name.is_empty() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        let id = self.lib.new_id();
                        let items = self.selected.clone();
                        self.lib.albums.push(Album { id, name, items, rule: None });
                        self.changed();
                    }
                    self.new_album.clear();
                    self.adding_album = false;
                }
            }
            let n_plan = self.lib.plan.len();
            if n_plan > 0 || self.view == View::Plan {
                self.nav(ui, "smart", if n_plan > 0 { "Smart suggestions" } else { "Smart albums" }, Some(n_plan), View::Plan);
            }
            if albums.is_empty() && !self.adding_album {
                ui.label(RichText::new("No albums yet").color(MUTED).small());
            }
            for (id, name, n) in albums {
                if let Some((rid, text)) = &mut self.rename_album {
                    if *rid == id {
                        let r = ui.text_edit_singleline(text);
                        r.request_focus();
                        if r.lost_focus() {
                            let t = text.trim().to_string();
                            if let Some(a) = self.lib.albums.iter_mut().find(|a| a.id == id) {
                                if !t.is_empty() {
                                    a.name = t;
                                }
                            }
                            self.rename_album = None;
                            self.changed();
                        }
                        continue;
                    }
                }
                self.nav(ui, "album", &name, Some(n), View::Album(id));
            }
            if let View::Album(id) = self.view.clone() {
                ui.horizontal(|ui| {
                    if ui.small_button("Rename").clicked() {
                        let name = self.lib.albums.iter().find(|a| a.id == id).map(|a| a.name.clone()).unwrap_or_default();
                        self.rename_album = Some((id, name));
                    }
                    if ui.small_button("Delete album").clicked() {
                        self.confirm = Some(Confirm::DeleteAlbum(id));
                    }
                });
            }

            Self::section(ui, "TAGS");
            if tags.is_empty() {
                ui.label(RichText::new("Tags appear after a scan").color(MUTED).small());
            }
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                for (t, n) in tags {
                    let active = self.view == View::Tag(t.clone());
                    if chip(ui, &format!("{t} {n}"), active, None).clicked() {
                        self.view = View::Tag(t);
                        self.selected.clear();
                    }
                }
            });

            Self::section(ui, "FOLDERS");
            let mut remove = None;
            for (i, r) in self.lib.roots.iter().enumerate() {
                ui.horizontal(|ui| {
                    let name = r.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| r.display().to_string());
                    ui.label(RichText::new(name.clone()).small()).on_hover_text(r.display().to_string());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if !self.lib.is_demo && ui.small_button("x").on_hover_text("Stop watching this folder (files stay on disk)").clicked() {
                            remove = Some(i);
                        }
                    });
                });
            }
            if let Some(i) = remove {
                if self.scan_rx.is_some() {
                    self.stop_scan(&ui.ctx().clone(), false);
                }
                let root = self.lib.roots.remove(i);
                self.pending_roots.retain(|r| r != &root);
                self.lib.items.retain(|it| !it.path.starts_with(&root));
                rules::analyse(&mut self.lib);
                self.changed();
            }
            ui.add_space(10.0);
            ui.separator();
            self.nav(ui, "history", "History & undo", Some(self.lib.journal.iter().filter(|j| !j.undone).count()), View::History);
            self.nav(ui, "settings", "Settings", None, View::Settings);
            ui.add_space(8.0);
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let total: u64 = self.lib.items.iter().map(|i| i.size).sum();
            let reclaim: u64 = self
                .lib
                .items
                .iter()
                .filter(|i| View::Review.matches(i, &self.lib))
                .map(|i| i.size)
                .sum();
            ui.label(RichText::new(format!("{} files · {}", self.lib.items.len(), human_size(total))).small().color(MUTED));
            if reclaim > 0 {
                ui.label(RichText::new(format!("· {} could be freed", human_size(reclaim))).small().color(GOLD));
            }
            if let Some(t) = self.lib.last_scan {
                ui.label(RichText::new(format!("· last scan {}", fmt_date(t))).small().color(MUTED));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let col = if self.lib.settings.ai_enabled { OK } else { MUTED };
                let (r, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                if self.lib.settings.ai_enabled && self.ai_pending > 0 {
                    let t = ui.input(|i| i.time) as f32;
                    ui.painter().circle_filled(r.center(), 3.0 + (t * 5.0).sin().abs() * 1.5, col);
                } else {
                    ui.painter().circle_filled(r.center(), 3.5, col);
                }
                if ui.add(egui::Label::new(RichText::new(self.ai_label()).small().color(col)).sense(Sense::click())).on_hover_text("Change in Settings").clicked() {
                    self.view = View::Settings;
                }
                if !self.ai_status.is_empty() {
                    ui.label(RichText::new(&self.ai_status).small().color(MUTED));
                }
            });
        });
    }

    // ------------------------------------------------------------------ centre

    fn central(&mut self, ui: &mut egui::Ui) {
        if self.lib.items.is_empty() && self.scan_rx.is_none() && !matches!(self.view, View::Settings | View::History | View::Phones | View::Plan) {
            self.welcome(ui);
            return;
        }
        if self.lib.items.is_empty() && self.scan_rx.is_some() && !matches!(self.view, View::Settings | View::History | View::Phones | View::Plan) {
            self.hero(ui);
            return;
        }
        match self.view.clone() {
            View::Settings => return self.settings(ui),
            View::Phones => return self.phones_page(ui),
            View::Plan => return self.plan_page(ui),
            View::History => return self.history(ui),
            _ => {}
        }
        let ids = self.visible();
        let ctx = ui.ctx().clone();
        // Header
        ui.horizontal(|ui| {
            ui.label(RichText::new(self.view.title(&self.lib)).size(22.0).strong());
            let size: u64 = ids.iter().filter_map(|id| self.lib.item(*id)).map(|i| i.size).sum();
            ui.label(RichText::new(format!("{} items · {}", ids.len(), human_size(size))).color(MUTED));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                match self.view {
                    View::Review => {
                        let sure: Vec<u64> = ids
                            .iter()
                            .copied()
                            .filter(|id| self.lib.item(*id).and_then(|i| i.suggestion.as_ref()).map(|s| s.confidence >= 0.7).unwrap_or(false))
                            .collect();
                        let resp = ui.add_enabled(!ids.is_empty(), egui::Button::new(RichText::new(format!("Move all {} to Trash", ids.len())).color(Color32::WHITE)).fill(DANGER));
                        self.spots.insert("review-trash".into(), resp.rect);
                        if resp.clicked() {
                            self.confirm = Some(Confirm::Apply(ids.clone()));
                        }
                        if ui.add_enabled(!sure.is_empty(), egui::Button::new(format!("Only the sure ones ({})", sure.len()))).clicked() {
                            self.confirm = Some(Confirm::Apply(sure));
                        }
                        ui.checkbox(&mut self.review_filter_sure, "Hide unsure");
                    }
                    View::Organise => {
                        if ui.add_enabled(!ids.is_empty(), egui::Button::new(RichText::new(format!("Move all {} files", ids.len())).color(Color32::WHITE)).fill(MOVE)).clicked() {
                            self.confirm = Some(Confirm::Apply(ids.clone()));
                        }
                    }
                    View::Duplicates => {
                        let extra: Vec<u64> = ids
                            .iter()
                            .copied()
                            .filter(|id| self.lib.item(*id).map(|i| i.dup_group != Some(i.id) && i.needs_review()).unwrap_or(false))
                            .collect();
                        if ui.add_enabled(!extra.is_empty(), egui::Button::new(RichText::new(format!("Keep best, trash {} copies", extra.len())).color(Color32::WHITE)).fill(DANGER)).clicked() {
                            self.confirm = Some(Confirm::Apply(extra));
                        }
                    }
                    View::Photos | View::All | View::Album(_) | View::Tag(_) | View::Favourites => {
                        if self.lib.settings.ai_enabled && ui.button("Ask AI about these photos").clicked() {
                            self.ask_ai(&ctx, ids.clone());
                        }
                    }
                    _ => {}
                }
            });
        });
        ui.add_space(4.0);
        if self.view == View::Organise && self.lib.settings.organise_root.is_none() {
            card_frame().show(ui, |ui| {
                ui.label(RichText::new("Choose where organised files should go").strong());
                ui.label(RichText::new("Photos are sorted into Photos/Year/Month, documents into Documents/Type/Year. You'll see every move before anything happens.").color(MUTED));
                #[cfg(not(target_os = "android"))]
                if ui.button("Choose a folder…").clicked() {
                    if let Some(d) = rfd::FileDialog::new().pick_folder() {
                        self.lib.settings.organise_root = Some(d);
                        rules::analyse(&mut self.lib);
                        self.changed();
                    }
                }
            });
            return;
        }
        if ids.is_empty() {
            ui.add_space(60.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("Nothing here").size(18.0).color(MUTED));
                ui.label(RichText::new(match self.view {
                    View::Review => "No clean-up suggestions. Nice and tidy!",
                    View::Organise => "Everything is already in its place.",
                    View::Album(_) => "Select files, then add them to this album from the details panel.",
                    _ => "Try another view or clear the search.",
                }).color(MUTED));
            });
            return;
        }
        match self.view {
            View::Review | View::Organise => self.review_list(ui, &ids),
            View::Duplicates => self.duplicates(ui, &ids),
            _ if self.list_mode => self.list(ui, &ids),
            _ => self.grid(ui, &ids),
        }
    }

    fn welcome(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.add_space(70.0);
        ui.vertical_centered(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(64.0, 64.0), Sense::hover());
            logo(ui.painter(), r);
            ui.add_space(10.0);
            ui.label(RichText::new("Tidy up your photos and documents").size(26.0).strong());
            ui.add_space(6.0);
            ui.label(RichText::new("Add a folder. Organiser finds duplicates, blurry and dark shots, old screenshots and forgotten downloads,\nadds tags and suggests where everything belongs. Nothing is deleted or moved until you say so.").color(MUTED));
            ui.add_space(18.0);
            ui.horizontal(|ui| {
                let w = 420.0;
                ui.add_space((ui.available_width() - w).max(0.0) / 2.0);
                if ui.add(egui::Button::new(RichText::new("+  Add a folder").size(16.0).color(Color32::WHITE)).fill(ACCENT).min_size(vec2(200.0, 40.0))).clicked() {
                    self.add_folder(&ctx);
                }
                if ui.add(egui::Button::new(RichText::new("Explore sample data").size(16.0)).min_size(vec2(200.0, 40.0))).clicked() {
                    self.lib = crate::demo::library();
                    self.changed();
                }
            });
            ui.add_space(30.0);
            ui.horizontal(|ui| {
                let w = 3.0 * 250.0 + 2.0 * 12.0;
                ui.add_space((ui.available_width() - w).max(0.0) / 2.0);
                for (title, text) in [
                    ("Clean up", "Duplicates, blurry, black and tiny pictures, old screenshots and installers go to a review list first."),
                    ("Organise", "Sort into Year/Month folders and document types like invoices, contracts and tax."),
                    ("Tags & albums", "Automatic tags (year, camera, type) plus your own tags and albums. Optional local AI describes photos."),
                ] {
                    card_frame().show(ui, |ui| {
                        ui.set_width(226.0);
                        ui.set_height(90.0);
                        ui.label(RichText::new(title).strong().color(ACCENT));
                        ui.label(RichText::new(text).color(MUTED).small());
                    });
                }
            });
        });
    }

    fn grid(&mut self, ui: &mut egui::Ui, ids: &[u64]) {
        let size = self.thumb_size;
        let gap = 10.0;
        let card_h = size + 38.0;
        let avail = ui.available_width() - 4.0;
        let cols = ((avail + gap) / (size + gap)).floor().max(1.0) as usize;
        let rows = ids.len().div_ceil(cols);
        let ids_owned = ids.to_vec();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, card_h + gap, rows, |ui, range| {
            for row in range {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for c in 0..cols {
                        let i = row * cols + c;
                        let Some(&id) = ids_owned.get(i) else { break };
                        let resp = self.card(ui, id, vec2(size, card_h));
                        if resp.clicked() {
                            self.click_item(ui, id, &ids_owned);
                        }
                        if resp.double_clicked() {
                            if let Some(it) = self.lib.item(id) {
                                if !it.demo {
                                    ops::reveal(&it.path, false);
                                }
                            }
                        }
                    }
                });
                ui.add_space(gap - ui.spacing().item_spacing.y);
            }
        });
    }

    fn card(&mut self, ui: &mut egui::Ui, id: u64, size: egui::Vec2) -> egui::Response {
        let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
        if !ui.is_rect_visible(rect) {
            return resp;
        }
        let Some(it) = self.lib.item(id).cloned() else { return resp };
        let selected = self.selected.contains(&id);
        let p = ui.painter_at(rect.expand(2.0));
        p.rect_filled(rect, 10.0, if resp.hovered() { CARD_HOVER } else { CARD });
        let img_rect = Rect::from_min_size(rect.min + vec2(6.0, 6.0), vec2(size.x - 12.0, size.x - 12.0));
        self.paint_thumb(ui, &p, &it, img_rect, false);
        // Badges
        if it.favourite {
            star(&p, img_rect.right_top() + vec2(-14.0, 14.0), 8.0, GOLD);
        }
        if it.origin.is_some() {
            let c = img_rect.right_top() + vec2(if it.favourite { -38.0 } else { -14.0 }, 14.0);
            p.circle_filled(c, 11.0, Color32::from_black_alpha(150));
            draw_icon(&p, c, "screen", Color32::WHITE);
        }
        if it.phone_delete {
            pill(&p, img_rect.left_top() + vec2(6.0, 6.0), "Delete from phone", DANGER);
        }
        if let Some(s) = it.suggestion.as_ref().filter(|_| it.decision != Decision::Keep) {
            let (txt, col) = match s.action {
                Action::Trash => ("Remove?", DANGER),
                Action::Move { .. } => ("Move", MOVE),
            };
            pill(&p, img_rect.left_top() + vec2(6.0, 6.0), txt, col);
        }
        if it.dup_group.is_some() {
            let best = it.dup_group == Some(it.id);
            pill(&p, img_rect.left_bottom() + vec2(6.0, -22.0), if best { "Best copy" } else { "Duplicate" }, if best { OK } else { Color32::from_rgb(160, 110, 230) });
        }
        if it.ai_caption.is_some() {
            pill(&p, img_rect.right_bottom() + vec2(-30.0, -22.0), "AI", ACCENT);
        }
        let name = truncate(&it.name(), ((size.x - 12.0) / 6.6) as usize);
        p.text(pos2(rect.left() + 8.0, img_rect.bottom() + 6.0), egui::Align2::LEFT_TOP, name, egui::FontId::proportional(12.5), TEXT);
        let sub = format!("{} · {}", fmt_date(it.date()), human_size(it.size));
        p.text(pos2(rect.left() + 8.0, img_rect.bottom() + 21.0), egui::Align2::LEFT_TOP, sub, egui::FontId::proportional(11.0), MUTED);
        if selected {
            p.rect_stroke(rect, 10.0, Stroke::new(2.5, ACCENT), StrokeKind::Inside);
        }
        resp.on_hover_text(it.path.display().to_string())
    }

    fn paint_thumb(&mut self, ui: &egui::Ui, p: &egui::Painter, it: &Item, rect: Rect, large: bool) {
        p.rect_filled(rect, 7.0, Color32::from_rgb(22, 23, 29));
        if it.demo {
            demo_picture(p, rect, it);
            return;
        }
        let src = if large && it.kind == Kind::Photo && Kind::can_decode(&it.path) { Some(it.path.clone()) } else { it.thumb.clone() };
        let key = Key { id: it.id, large: large && src.as_ref() == Some(&it.path) };
        if it.kind == Kind::Photo || (it.kind == Kind::Video && it.thumb.is_some()) {
            let tex = self.thumbs.get(key, src.as_ref()).cloned().or_else(|| if large { self.thumbs.get(Key { id: it.id, large: false }, it.thumb.as_ref()).cloned() } else { None });
            let fid = egui::Id::unique(("thumb-fade", it.id, large));
            let shown = ui.ctx().animate_bool_with_time(fid, tex.is_some(), 0.35);
            if tex.is_none() && src.is_some() {
                let t = ui.input(|i| i.time) as f32;
                anim::shimmer(p, rect, t + (it.id % 7) as f32 * 0.1);
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(40));
                return;
            }
            if let Some(tex) = tex {
                let ts = tex.resolution_vec2();
                let uv = if large { Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)) } else { cover_uv(ts, rect.size()) };
                let target = if large { fit(ts, rect) } else { rect };
                let target = target.shrink((1.0 - shown) * 6.0);
                egui::Image::new((tex.id(), target.size())).uv(uv).tint(Color32::WHITE.gamma_multiply(shown)).corner_radius(CornerRadius::same(7)).paint_at(ui, target);
                if it.kind == Kind::Video {
                    let c = target.center();
                    let s = target.width().min(target.height()) * 0.12;
                    p.circle_filled(c, s * 1.6, Color32::from_black_alpha(130));
                    p.add(egui::Shape::convex_polygon(vec![c + vec2(-s * 0.6, -s), c + vec2(s, 0.0), c + vec2(-s * 0.6, s)], Color32::WHITE, Stroke::NONE));
                }
                return;
            }
        }
        file_icon(p, rect, it);
    }

    fn list(&mut self, ui: &mut egui::Ui, ids: &[u64]) {
        let ids_owned = ids.to_vec();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, 46.0, ids.len(), |ui, range| {
            for i in range {
                let id = ids_owned[i];
                let Some(it) = self.lib.item(id).cloned() else { continue };
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::click());
                let p = ui.painter_at(rect);
                let sel = self.selected.contains(&id);
                if sel || resp.hovered() {
                    p.rect_filled(rect, 6.0, if sel { theme::ACCENT_SOFT } else { CARD });
                }
                let tr = Rect::from_min_size(rect.min + vec2(6.0, 4.0), vec2(34.0, 34.0));
                self.paint_thumb(ui, &p, &it, tr, false);
                p.text(pos2(tr.right() + 10.0, rect.top() + 6.0), egui::Align2::LEFT_TOP, it.name(), egui::FontId::proportional(13.0), TEXT);
                let tags: Vec<String> = it.all_tags().take(5).cloned().collect();
                p.text(pos2(tr.right() + 10.0, rect.top() + 23.0), egui::Align2::LEFT_TOP, tags.join(" · "), egui::FontId::proportional(11.0), MUTED);
                let right = rect.right() - 10.0;
                p.text(pos2(right, rect.center().y), egui::Align2::RIGHT_CENTER, human_size(it.size), egui::FontId::proportional(12.0), MUTED);
                p.text(pos2(right - 90.0, rect.center().y), egui::Align2::RIGHT_CENTER, fmt_date(it.date()), egui::FontId::proportional(12.0), MUTED);
                p.text(pos2(right - 200.0, rect.center().y), egui::Align2::RIGHT_CENTER, it.kind.label(), egui::FontId::proportional(12.0), MUTED);
                if resp.clicked() {
                    self.click_item(ui, id, &ids_owned);
                }
                if resp.double_clicked() && !it.demo {
                    ops::reveal(&it.path, false);
                }
            }
        });
    }

    fn review_list(&mut self, ui: &mut egui::Ui, ids: &[u64]) {
        let ctx = ui.ctx().clone();
        let ids: Vec<u64> = ids
            .iter()
            .copied()
            .filter(|id| {
                !self.review_filter_sure
                    || self.view != View::Review
                    || self.lib.item(*id).and_then(|i| i.suggestion.as_ref()).map(|s| s.confidence >= 0.6).unwrap_or(false)
            })
            .collect();
        let mut keep = None;
        let mut apply = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, 92.0, ids.len(), |ui, range| {
            for i in range {
                let id = ids[i];
                let Some(it) = self.lib.item(id).cloned() else { continue };
                let Some(s) = it.suggestion.clone() else { continue };
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 86.0), Sense::click());
                let sel = self.selected.contains(&id);
                let p = ui.painter_at(rect);
                p.rect_filled(rect, 10.0, if sel { theme::ACCENT_SOFT } else if resp.hovered() { CARD_HOVER } else { CARD });
                let tr = Rect::from_min_size(rect.min + vec2(8.0, 8.0), vec2(70.0, 70.0));
                self.paint_thumb(ui, &p, &it, tr, false);
                let x = tr.right() + 14.0;
                p.text(pos2(x, rect.top() + 10.0), egui::Align2::LEFT_TOP, it.name(), egui::FontId::proportional(14.0), TEXT);
                let reason = s.reasons.join(" · ");
                let col = match s.action { Action::Trash => Color32::from_rgb(245, 140, 140), Action::Move { .. } => Color32::from_rgb(130, 185, 240) };
                p.text(pos2(x, rect.top() + 31.0), egui::Align2::LEFT_TOP, truncate(&reason, 90), egui::FontId::proportional(12.5), col);
                let detail = match &s.action {
                    Action::Trash => format!("{} · {} · suggested by {}", human_size(it.size), fmt_date(it.date()), if s.source == "ai" { "local AI" } else { "built-in checks" }),
                    Action::Move { to } => format!("to {}", to.parent().map(|p| p.display().to_string()).unwrap_or_default()),
                };
                p.text(pos2(x, rect.top() + 52.0), egui::Align2::LEFT_TOP, truncate(&detail, 100), egui::FontId::proportional(11.5), MUTED);
                // Confidence bar
                let bar = Rect::from_min_size(pos2(x, rect.bottom() - 12.0), vec2(120.0, 4.0));
                p.rect_filled(bar, 2.0, Color32::from_rgb(50, 51, 62));
                p.rect_filled(Rect::from_min_size(bar.min, vec2(120.0 * s.confidence, 4.0)), 2.0, if s.confidence >= 0.7 { col } else { MUTED });
                p.text(bar.right_center() + vec2(6.0, 0.0), egui::Align2::LEFT_CENTER, format!("{:.0}% sure", s.confidence * 100.0), egui::FontId::proportional(10.5), MUTED);

                let bw = vec2(92.0, 28.0);
                let b1 = Rect::from_min_size(pos2(rect.right() - 2.0 * bw.x - 22.0, rect.center().y - bw.y / 2.0), bw);
                let b2 = Rect::from_min_size(pos2(rect.right() - bw.x - 12.0, rect.center().y - bw.y / 2.0), bw);
                // Child uis so the buttons don't move the list's own cursor.
                let mut c1 = ui.new_child(egui::UiBuilder::new().max_rect(b1));
                if c1.add_sized(bw, egui::Button::new("Keep")).on_hover_text("Keep it and don't ask again").clicked() {
                    keep = Some(id);
                }
                let (label, fill) = match s.action { Action::Trash => ("Remove", DANGER), Action::Move { .. } => ("Move", MOVE) };
                let mut c2 = ui.new_child(egui::UiBuilder::new().max_rect(b2));
                if c2.add_sized(bw, egui::Button::new(RichText::new(label).color(Color32::WHITE)).fill(fill)).clicked() {
                    apply = Some(id);
                }
                if resp.clicked() {
                    self.click_item(ui, id, &ids);
                }
                ui.add_space(6.0);
            }
        });
        if let Some(id) = keep {
            self.keep(&[id]);
            self.notify(&ctx, "Kept. It won't be suggested again.", false);
        }
        if let Some(id) = apply {
            self.run_confirm(&ctx, Confirm::Apply(vec![id]));
        }
    }

    fn duplicates(&mut self, ui: &mut egui::Ui, ids: &[u64]) {
        let mut groups: Vec<(u64, Vec<u64>)> = Vec::new();
        for id in ids {
            let Some(g) = self.lib.item(*id).and_then(|i| i.dup_group) else { continue };
            match groups.iter_mut().find(|(gid, _)| *gid == g) {
                Some((_, v)) => v.push(*id),
                None => groups.push((g, vec![*id])),
            }
        }
        let ctx = ui.ctx().clone();
        let mut apply = None;
        let all = ids.to_vec();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for (n, (g, members)) in groups.iter().enumerate() {
                card_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("Group {} · {} copies", n + 1, members.len())).strong());
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let others: Vec<u64> = members.iter().copied().filter(|m| m != g).collect();
                            if ui.button("Keep best, remove others").clicked() {
                                apply = Some(others);
                            }
                        });
                    });
                    ui.horizontal_wrapped(|ui| {
                        for m in members {
                            let resp = self.card(ui, *m, vec2(140.0, 178.0));
                            if resp.clicked() {
                                self.click_item(ui, *m, &all);
                            }
                        }
                    });
                });
                ui.add_space(8.0);
            }
        });
        if let Some(ids) = apply {
            self.run_confirm(&ctx, Confirm::Apply(ids));
        }
    }

    fn history(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.label(RichText::new("History & undo").size(22.0).strong());
        ui.label(RichText::new("Every move is recorded here. Moves can be undone; removed files are in your system Trash.").color(MUTED));
        ui.add_space(8.0);
        if self.lib.journal.is_empty() {
            ui.label(RichText::new("Nothing has been changed yet.").color(MUTED));
            return;
        }
        let mut undo = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for (i, e) in self.lib.journal.iter().enumerate().rev() {
                card_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let name = e.from.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        let what = match &e.to {
                            Some(to) => format!("Moved to {}", to.parent().map(|p| p.display().to_string()).unwrap_or_default()),
                            None => "Moved to Trash".into(),
                        };
                        ui.vertical(|ui| {
                            ui.label(RichText::new(name).strong());
                            ui.label(RichText::new(format!("{what} · {}", fmt_date(e.when))).small().color(MUTED));
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if e.undone {
                                ui.label(RichText::new("Undone").color(MUTED));
                            } else if e.to.is_some() {
                                if ui.button("Undo").clicked() {
                                    undo = Some(i);
                                }
                            } else {
                                ui.label(RichText::new("Restore from Trash").color(MUTED).small());
                            }
                        });
                    });
                });
            }
        });
        if let Some(i) = undo {
            match ops::undo(&mut self.lib, i) {
                Ok(()) => {
                    rules::analyse(&mut self.lib);
                    self.changed();
                    self.notify(&ctx, "Moved back", false);
                }
                Err(e) => self.notify(&ctx, e, true),
            }
        }
    }

    fn settings(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.label(RichText::new("Settings").size(22.0).strong());
        ui.add_space(8.0);
        let mut reanalyse = false;
        let mut area = egui::ScrollArea::vertical().auto_shrink([false, false]);
        // For screenshots of the lower part of Settings.
        if let Some(y) = self.settings_scroll {
            area = area.vertical_scroll_offset(y);
        }
        area.show(ui, |ui| {
            card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width().min(720.0));
                ui.label(RichText::new("Organise").strong().color(ACCENT));
                ui.horizontal(|ui| {
                    ui.label("Organised files go to:");
                    let txt = self.lib.settings.organise_root.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "not chosen".into());
                    ui.label(RichText::new(txt).monospace());
                    #[cfg(not(target_os = "android"))]
                    if ui.button("Choose…").clicked() {
                        if let Some(d) = rfd::FileDialog::new().pick_folder() {
                            self.lib.settings.organise_root = Some(d);
                            reanalyse = true;
                        }
                    }
                });
                reanalyse |= ui.checkbox(&mut self.lib.settings.photo_pattern_month, "Sort photos into month folders (Photos/2024/03 March)").changed();
            });
            ui.add_space(8.0);
            card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width().min(720.0));
                ui.label(RichText::new("Clean-up checks").strong().color(ACCENT));
                let s = &mut self.lib.settings;
                reanalyse |= ui.add(egui::Slider::new(&mut s.blur_threshold, 10.0..=200.0).text("Blur sensitivity (higher finds more)")).changed();
                reanalyse |= ui.add(egui::Slider::new(&mut s.dark_threshold, 0.02..=0.3).text("Dark photo limit")).changed();
                reanalyse |= ui.add(egui::Slider::new(&mut s.large_video_mb, 50..=5000).text("Large video (MB)")).changed();
                reanalyse |= ui.add(egui::Slider::new(&mut s.old_download_days, 30..=1500).text("Old download (days)")).changed();
            });
            ui.add_space(8.0);
            card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width().min(720.0));
                ui.label(RichText::new("AI (optional, runs on this Mac)").strong().color(ACCENT));
                ui.label(RichText::new("The AI looks at each photo, adds tags like beach, food, pets or receipt, and points out accidental shots, receipts, screenshots and memes. Photos never leave your computer.").color(MUTED).small());
                ui.add_space(4.0);
                let mut reset = false;
                {
                    let s = &mut self.lib.settings;
                    reset |= ui.checkbox(&mut s.ai_enabled, "Use AI for tags and clean-up suggestions").changed();
                    ui.horizontal(|ui| {
                        reset |= ui.radio_value(&mut s.ai_engine, "builtin".to_string(), "Built-in model (CLIP, inside the app)").changed();
                        reset |= ui.radio_value(&mut s.ai_engine, "ollama".to_string(), "Ollama (bigger models, separate app)").changed();
                    });
                }
                if reset {
                    self.ai = None;
                    self.dirty = true;
                }
                ui.add_space(4.0);
                if self.lib.settings.ai_engine == "builtin" {
                    ui.label(RichText::new("Pick a model. Each is downloaded once from Hugging Face and then runs on this computer only.").small().color(MUTED));
                    let busy = self.model_dl.is_some();
                    let mut pick = None;
                    let mut download = None;
                    let mut delete = None;
                    for m in clip::MODELS {
                        let have = self.model_ready(m.id);
                        let in_use = self.lib.settings.ai_builtin == m.id;
                        egui::Frame::new().fill(if in_use { theme::ACCENT_SOFT } else { CARD }).corner_radius(10.0).inner_margin(egui::Margin::symmetric(12, 8)).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                if ui.radio(in_use, "").clicked() {
                                    pick = Some(m.id);
                                }
                                ui.vertical(|ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new(m.name).strong());
                                        ui.label(RichText::new(m.tech).small().color(MUTED));
                                        if in_use {
                                            ui.label(RichText::new("in use").small().color(OK));
                                        }
                                    });
                                    ui.label(RichText::new(format!("{} · about {} MB · ~{:.1} s per photo", m.blurb, m.mb, m.secs)).small().color(MUTED));
                                    if busy && self.model_dl_id == m.id {
                                        let (d, t) = self.model_progress;
                                        let tm = ui.input(|i| i.time) as f32;
                                        anim::progress_bar(ui, (t > 0).then(|| d as f32 / t as f32), tm, ACCENT, 300.0);
                                        ui.label(RichText::new(format!("{} of {}", human_size(d), human_size(t.max(1)))).small().color(MUTED));
                                    }
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if busy && self.model_dl_id == m.id {
                                        if ui.small_button("Cancel").clicked() {
                                            if let Some((_, c)) = &self.model_dl {
                                                c.store(true, Ordering::Relaxed);
                                            }
                                        }
                                    } else if have {
                                        if ui.small_button("Delete").on_hover_text("Free the space; download again any time").clicked() {
                                            delete = Some(m.id);
                                        }
                                        ui.label(RichText::new("installed").small().color(OK));
                                    } else {
                                        let resp = ui.add_enabled(!busy, egui::Button::new("Download"));
                                        self.spots.insert(format!("dl:{}", m.id), resp.rect);
                                        if resp.clicked() {
                                            download = Some(m.id);
                                        }
                                    }
                                });
                            });
                        });
                        ui.add_space(4.0);
                    }
                    if let Some(id) = pick {
                        self.lib.settings.ai_builtin = id.to_string();
                        self.ai = None;
                        self.dirty = true;
                    }
                    if let Some(id) = download {
                        self.start_model_download(&ctx, id);
                    }
                    if let Some(id) = delete {
                        if self.lib.settings.ai_builtin == id {
                            self.ai = None;
                        }
                        match clip::remove(id) {
                            Ok(()) => self.notify(&ctx, format!("Removed the {} model", clip::spec(id).name), false),
                            Err(e) => self.notify(&ctx, e, true),
                        }
                        self.usage_rx = None;
                        self.drives_checked = -10.0;
                    }
                    ui.label(RichText::new(format!("Now: {}", self.ai_label())).small().color(if self.lib.settings.ai_enabled { OK } else { MUTED }));
                    return;
                }
                let s = &mut self.lib.settings;
                ui.label(RichText::new("Install Ollama (ollama.com), run `ollama pull llava`, then test below.").color(MUTED).small());
                ui.horizontal(|ui| {
                    ui.label("Address");
                    if ui.text_edit_singleline(&mut s.ai_endpoint).changed() {
                        self.ai = None;
                        self.dirty = true;
                    }
                });
                let mut pick_model = None;
                ui.horizontal(|ui| {
                    ui.label("Model");
                    if ui.text_edit_singleline(&mut s.ai_model).changed() {
                        self.ai = None;
                        self.dirty = true;
                    }
                    for m in &self.ai_models {
                        if ui.small_button(m).clicked() {
                            pick_model = Some(m.clone());
                        }
                    }
                });
                if let Some(m) = pick_model {
                    self.lib.settings.ai_model = m;
                    self.ai = None;
                    self.dirty = true;
                }
                if ui.button("Test connection").clicked() {
                    match ai::list_models(&self.lib.settings.ai_endpoint) {
                        Ok(m) if m.is_empty() => self.notify(&ctx, "Ollama answers, but no models are installed. Run: ollama pull llava", true),
                        Ok(m) => {
                            self.notify(&ctx, format!("Connected. Models: {}", m.join(", ")), false);
                            self.ai_models = m;
                        }
                        Err(e) => self.notify(&ctx, e, true),
                    }
                }
            });
            ui.add_space(8.0);
            self.storage_card(ui);
            ui.add_space(8.0);
            card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width().min(720.0));
                ui.label(RichText::new("About your data").strong().color(ACCENT));
                let list_dir = if self.promo.is_some() { PathBuf::from("/Library/Application Support/Organiser") } else { Library::data_dir() };
                ui.label(RichText::new(format!("The library list is stored in {}", list_dir.display())).small().color(MUTED));
                ui.label(RichText::new("Removing always uses the system Trash, so you can put files back. Files from a phone are only deleted on the phone when you press Sync, and a copy stays on this Mac.").small().color(MUTED));
            });
        });
        if reanalyse {
            rules::analyse(&mut self.lib);
            self.changed();
        }
    }

    fn phones_page(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.label(RichText::new("Phones").size(22.0).strong());
        ui.label(RichText::new("1. Connect a phone with a cable and copy its photos here for a preview.   2. Review the clean-up on this Mac.   3. Press Sync: only what you agreed to is deleted on the phone.").color(MUTED));
        ui.add_space(8.0);
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            // Waiting to sync, per phone
            let mut groups: Vec<(String, String, Vec<u64>, u64)> = Vec::new();
            for it in self.lib.items.iter().filter(|i| i.phone_delete) {
                let o = it.origin.as_ref().unwrap();
                match groups.iter_mut().find(|g| g.0 == o.device_id) {
                    Some(g) => {
                        g.2.push(it.id);
                        g.3 += it.size;
                    }
                    None => groups.push((o.device_id.clone(), o.device_name.clone(), vec![it.id], it.size)),
                }
            }
            for (dev, name, ids, size) in groups {
                card_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        draw_icon(ui.painter(), ui.cursor().min + vec2(10.0, 11.0), "screen", DANGER);
                        ui.add_space(22.0);
                        ui.label(RichText::new(format!("Waiting to sync with {name}")).strong());
                        ui.label(RichText::new(format!("{} file(s) · {} will be freed on the phone", ids.len(), human_size(size))).color(MUTED));
                    });
                    ui.horizontal_wrapped(|ui| {
                        for id in ids.iter().take(10) {
                            let resp = self.card(ui, *id, vec2(110.0, 148.0));
                            if resp.clicked() {
                                self.selected = [*id].into_iter().collect();
                                self.view = View::All;
                            }
                        }
                        if ids.len() > 10 {
                            ui.label(RichText::new(format!("+{} more", ids.len() - 10)).color(MUTED));
                        }
                    });
                    let connected = self.phones.iter().any(|p| p.id == dev);
                    ui.horizontal(|ui| {
                        let busy = self.phone_rx.is_some();
                        let label = format!("Sync now: delete {} from the phone", ids.len());
                        let resp = ui.add_enabled(connected && !busy && (!self.lib.is_demo || self.promo.is_some()), egui::Button::new(RichText::new(label).color(Color32::WHITE)).fill(DANGER));
                        self.spots.insert("phone-sync".into(), resp.rect);
                        if resp.clicked() && self.promo.is_none() {
                            let targets: Vec<_> = ids.iter().filter_map(|id| self.lib.item(*id)).filter_map(|i| i.origin.clone()).collect();
                            let c = ctx.clone();
                            self.phone_rx = Some(phone::start_sync(dev.clone(), targets, Arc::new(move || c.request_repaint())));
                            self.phone_task = format!("Deleting on {name}…");
                        }
                        if ui.button("Keep all on the phone").clicked() {
                            for id in &ids {
                                if let Some(x) = self.lib.item_mut(*id) {
                                    x.phone_delete = false;
                                    x.decision = Decision::Keep;
                                }
                            }
                            self.changed();
                        }
                        if self.lib.is_demo && self.promo.is_none() {
                            ui.label(RichText::new("Sample data: connect a real phone to sync").small().color(GOLD));
                        } else if !connected {
                            ui.label(RichText::new("Connect this phone to sync").small().color(GOLD));
                        }
                    });
                    ui.label(RichText::new("Copies of deleted files stay on this Mac in \"Removed from phone\", so nothing is lost.").small().color(MUTED));
                });
                ui.add_space(8.0);
            }

            card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Connected phones").strong().color(ACCENT));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button("Refresh").clicked() {
                            self.phones_checked = -10.0;
                        }
                        if cfg!(target_os = "macos") && ui.small_button("Free the phone").on_hover_text("Stops Image Capture's camera service and Android File Transfer, which can hold the phone").clicked() {
                            phone::free_device();
                            self.phones_checked = -10.0;
                        }
                    });
                });
                if self.lib.is_demo && self.promo.is_none() {
                    ui.label(RichText::new("Sample data is shown. Choose \"Use my own folders\" at the top to connect a real phone.").color(GOLD).small());
                }
                if self.phones.is_empty() {
                    ui.label(RichText::new("No phone found. Connect it with a USB cable and unlock it. Android: choose \"File transfer\" in the USB notification. iPhone: tap \"Trust\".").color(MUTED));
                }
                let phones = self.phones.clone();
                for p in &phones {
                    let sel = self.phone_sel.as_ref() == Some(&p.id);
                    let kind = if p.iphone { "iPhone (photos over USB, experimental)" } else { "Android (USB file transfer)" };
                    if ui.selectable_label(sel, format!("{}   ·   {kind}", p.name)).clicked() && !sel {
                        self.phone_sel = Some(p.id.clone());
                        self.phone_folders = phone::default_folders(p.iphone).into_iter().map(|(a, b, c)| (a.to_string(), b.to_string(), c)).collect();
                    }
                }
                let Some(p) = phones.iter().find(|p| Some(&p.id) == self.phone_sel.as_ref()).cloned() else { return };
                ui.add_space(6.0);
                ui.label(RichText::new("What to copy for the preview").small().color(MUTED));
                ui.horizontal_wrapped(|ui| {
                    for (label, path, on) in self.phone_folders.iter_mut() {
                        ui.checkbox(on, label.as_str()).on_hover_text(path.as_str());
                    }
                    ui.checkbox(&mut self.phone_videos, "Videos too");
                });
                ui.horizontal(|ui| {
                    let busy = self.phone_rx.is_some() || self.scan_rx.is_some();
                    let resp = ui.add_enabled(!busy, egui::Button::new(RichText::new("Copy to Mac for preview").color(Color32::WHITE)).fill(ACCENT));
                    self.spots.insert("phone-copy".into(), resp.rect);
                    if resp.clicked() && self.promo.is_none() {
                        let folders: Vec<String> = self.phone_folders.iter().filter(|f| f.2).map(|f| f.1.clone()).collect();
                        let c = ctx.clone();
                        self.phone_rx = Some(phone::start_import(p.clone(), folders, self.phone_videos, Arc::new(move || c.request_repaint())));
                        self.phone_task = format!("Copying from {}…", p.name);
                        self.phone_error.clear();
                    }
                    ui.label(RichText::new("Only new files are copied; the phone is not changed.").small().color(MUTED));
                });
            });
            if self.phone_rx.is_some() {
                ui.add_space(6.0);
                let (d, t, f) = self.phone_progress.clone();
                ui.horizontal(|ui| {
                    ui.add(egui::ProgressBar::new(if t > 0 { d as f32 / t as f32 } else { 0.0 }).desired_width(360.0).text(format!("{} {d} of {t}", self.phone_task)));
                    ui.label(RichText::new(f).small().color(MUTED));
                });
            }
            if !self.phone_error.is_empty() {
                ui.add_space(6.0);
                ui.label(RichText::new(&self.phone_error).color(DANGER).small());
            }

            // Phones copied before
            let mut seen: Vec<(String, usize, u64)> = Vec::new();
            for it in self.lib.items.iter().filter(|i| i.origin.is_some()) {
                let n = it.origin.as_ref().unwrap().device_name.clone();
                match seen.iter_mut().find(|s| s.0 == n) {
                    Some(s) => {
                        s.1 += 1;
                        s.2 += it.size;
                    }
                    None => seen.push((n, 1, it.size)),
                }
            }
            if !seen.is_empty() {
                ui.add_space(8.0);
                card_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new("In the library").strong().color(ACCENT));
                    for (name, n, size) in seen {
                        ui.horizontal(|ui| {
                            ui.label(format!("{name}: {n} files · {}", human_size(size)));
                            if ui.small_button("Show").clicked() {
                                self.view = View::Tag(name.clone());
                            }
                            if ui.small_button("Clean-up suggestions").clicked() {
                                self.view = View::Review;
                                self.search = name.clone();
                            }
                        });
                    }
                });
            }
        });
    }

    // ------------------------------------------------------------------ details

    fn details(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let sel: Vec<u64> = self.selected.iter().copied().filter(|id| self.lib.item(*id).is_some()).collect();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.add_space(8.0);
            if sel.len() == 1 {
                self.details_one(ui, sel[0]);
            } else {
                let size: u64 = sel.iter().filter_map(|id| self.lib.item(*id)).map(|i| i.size).sum();
                ui.label(RichText::new(format!("{} selected", sel.len())).size(18.0).strong());
                ui.label(RichText::new(human_size(size)).color(MUTED));
                ui.add_space(8.0);
                let with_sugg: Vec<u64> = sel.iter().copied().filter(|id| self.lib.item(*id).map(|i| i.needs_review()).unwrap_or(false)).collect();
                if !with_sugg.is_empty() && ui.button(format!("Apply {} suggestions", with_sugg.len())).clicked() {
                    self.confirm = Some(Confirm::Apply(with_sugg.clone()));
                }
                if ui.button("Keep all (dismiss suggestions)").clicked() {
                    self.keep(&sel);
                }
                if self.lib.settings.ai_enabled && ui.button("Ask AI about these").clicked() {
                    self.ask_ai(&ctx, sel.clone());
                }
            }
            ui.add_space(12.0);
            self.tag_editor(ui, &sel);
            ui.add_space(12.0);
            self.album_editor(ui, &sel);
            ui.add_space(12.0);
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                #[cfg(not(target_os = "android"))]
                if ui.button("Move to folder…").clicked() {
                    if let Some(d) = rfd::FileDialog::new().set_title("Move to…").pick_folder() {
                        self.confirm = Some(Confirm::MoveTo(sel.clone(), d));
                    }
                }
                if ui.add(egui::Button::new(RichText::new("Move to Trash").color(Color32::WHITE)).fill(DANGER)).clicked() {
                    self.confirm = Some(Confirm::Trash(sel.clone()));
                }
            });
        });
    }

    fn details_one(&mut self, ui: &mut egui::Ui, id: u64) {
        let ctx = ui.ctx().clone();
        let Some(it) = self.lib.item(id).cloned() else { return };
        let w = ui.available_width();
        let h = if it.kind == Kind::Photo && it.width > 0 { (w * it.height as f32 / it.width as f32).clamp(140.0, 340.0) } else { 200.0 };
        let (rect, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
        let p = ui.painter_at(rect);
        self.paint_thumb(ui, &p, &it, rect, true);
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(it.name()).size(16.0).strong());
        });
        ui.horizontal(|ui| {
            let fav_txt = if it.favourite { "Favourite (on)" } else { "Add to favourites" };
            if ui.selectable_label(it.favourite, fav_txt).clicked() {
                if let Some(x) = self.lib.item_mut(id) {
                    x.favourite = !x.favourite;
                }
                self.changed();
            }
            if ui.add_enabled(!it.demo, egui::Button::new("Open")).clicked() {
                ops::reveal(&it.path, false);
            }
            if ui.add_enabled(!it.demo, egui::Button::new("Show in folder")).clicked() {
                ops::reveal(&it.path, true);
            }
        });
        if let Some(c) = &it.ai_caption {
            ui.add_space(4.0);
            ui.label(RichText::new(format!("AI: {c}")).italics().color(Color32::from_rgb(190, 182, 255)));
            if let Some(by) = &it.ai_by {
                ui.label(RichText::new(format!("Described by {}", by.trim_start_matches("AI: "))).small().color(MUTED));
            }
        }
        ui.add_space(6.0);
        egui::Grid::new("info").num_columns(2).spacing(vec2(10.0, 4.0)).show(ui, |ui| {
            let row = |ui: &mut egui::Ui, k: &str, v: String| {
                ui.label(RichText::new(k).color(MUTED));
                ui.label(v);
                ui.end_row();
            };
            row(ui, "Type", it.kind.label().into());
            row(ui, "Size", human_size(it.size));
            row(ui, if it.taken.is_some() { "Taken" } else { "Changed" }, fmt_date(it.date()));
            if it.width > 0 {
                row(ui, "Pixels", format!("{} × {}", it.width, it.height));
            }
            if let Some(c) = &it.camera {
                row(ui, "Camera", c.clone());
            }
            if let Some(s) = it.sharpness {
                let label = if s < self.lib.settings.blur_threshold { "blurry" } else if s < self.lib.settings.blur_threshold * 3.0 { "ok" } else { "sharp" };
                row(ui, "Sharpness", format!("{label} ({s:.0})"));
            }
            if let Some(b) = it.brightness {
                row(ui, "Brightness", format!("{:.0}%", b * 100.0));
            }
        });
        ui.label(RichText::new(it.path.parent().map(|p| p.display().to_string()).unwrap_or_default()).small().color(MUTED));
        if let Some(o) = &it.origin {
            ui.add_space(6.0);
            ui.label(RichText::new(format!("From phone: {} · {}", o.device_name, o.phone_path)).small().color(Color32::from_rgb(130, 185, 240)));
            if it.phone_delete {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Will be deleted from the phone at the next sync").small().color(DANGER));
                    if ui.small_button("Keep on phone").clicked() {
                        if let Some(x) = self.lib.item_mut(id) {
                            x.phone_delete = false;
                            x.decision = Decision::Keep;
                        }
                        self.changed();
                    }
                });
            }
        }

        if let Some(s) = it.suggestion.clone().filter(|_| it.decision != Decision::Keep) {
            ui.add_space(10.0);
            let (col, title) = match &s.action {
                Action::Trash => (DANGER, "Suggestion: remove".to_string()),
                Action::Move { .. } => (MOVE, "Suggestion: move".to_string()),
            };
            egui::Frame::new()
                .fill(col.gamma_multiply(0.15))
                .stroke(Stroke::new(1.0, col.gamma_multiply(0.6)))
                .corner_radius(10.0)
                .inner_margin(10.0)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(title).strong().color(col));
                    for r in &s.reasons {
                        ui.label(format!("• {r}"));
                    }
                    if let Action::Move { to } = &s.action {
                        ui.label(RichText::new(format!("to {}", to.display())).small().color(MUTED));
                    }
                    ui.label(RichText::new(format!("{:.0}% sure · {}", s.confidence * 100.0, if s.source == "ai" { "local AI" } else { "built-in checks" })).small().color(MUTED));
                    ui.horizontal(|ui| {
                        if ui.add(egui::Button::new(RichText::new(match s.action { Action::Trash => "Remove", _ => "Move" }).color(Color32::WHITE)).fill(col)).clicked() {
                            self.run_confirm(&ctx, Confirm::Apply(vec![id]));
                        }
                        if ui.button("Keep").clicked() {
                            self.keep(&[id]);
                        }
                    });
                });
        }
        if self.lib.settings.ai_enabled && it.kind == Kind::Photo {
            ui.add_space(6.0);
            if ui.button("Ask AI about this photo").clicked() {
                self.ask_ai(&ctx, vec![id]);
            }
        }
    }

    fn tag_editor(&mut self, ui: &mut egui::Ui, sel: &[u64]) {
        ui.label(RichText::new("TAGS").size(11.0).color(MUTED).strong());
        let mut user: BTreeSet<String> = BTreeSet::new();
        let mut auto: BTreeSet<String> = BTreeSet::new();
        for id in sel {
            if let Some(it) = self.lib.item(*id) {
                user.extend(it.tags.iter().cloned());
                auto.extend(it.auto_tags.iter().cloned());
            }
        }
        let mut remove = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
            for t in &user {
                if chip(ui, &format!("{t}  x"), true, None).on_hover_text("Remove tag").clicked() {
                    remove = Some(t.clone());
                }
            }
            for t in auto.iter().filter(|t| !user.contains(*t)) {
                if chip(ui, t, false, Some(MUTED)).on_hover_text("Automatic tag · click to see all").clicked() {
                    self.view = View::Tag(t.clone());
                }
            }
        });
        if let Some(t) = remove {
            for id in sel {
                if let Some(it) = self.lib.item_mut(*id) {
                    it.tags.remove(&t);
                }
            }
            self.changed();
        }
        let r = ui.add(egui::TextEdit::singleline(&mut self.new_tag).hint_text("Add a tag and press Enter").desired_width(f32::INFINITY));
        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            let t = self.new_tag.trim().to_lowercase();
            if !t.is_empty() {
                for id in sel {
                    if let Some(it) = self.lib.item_mut(*id) {
                        it.tags.insert(t.clone());
                    }
                }
                self.changed();
            }
            self.new_tag.clear();
            r.request_focus();
        }
        // Quick picks from existing tags
        let typed = self.new_tag.trim().to_lowercase();
        if !typed.is_empty() {
            let picks: Vec<String> = self.lib.all_tags().into_iter().map(|t| t.0).filter(|t| t.contains(&typed) && *t != typed).take(6).collect();
            ui.horizontal_wrapped(|ui| {
                for t in picks {
                    if chip(ui, &t, false, None).clicked() {
                        for id in sel {
                            if let Some(it) = self.lib.item_mut(*id) {
                                it.tags.insert(t.clone());
                            }
                        }
                        self.new_tag.clear();
                        self.changed();
                    }
                }
            });
        }
    }

    fn album_editor(&mut self, ui: &mut egui::Ui, sel: &[u64]) {
        ui.label(RichText::new("ALBUMS").size(11.0).color(MUTED).strong());
        let mut changed = false;
        for a in self.lib.albums.iter_mut() {
            let n_in = sel.iter().filter(|id| a.items.contains(id)).count();
            let mut on = n_in == sel.len() && !sel.is_empty();
            let label = if n_in > 0 && n_in < sel.len() { format!("{} (some)", a.name) } else { a.name.clone() };
            if ui.checkbox(&mut on, label).changed() {
                for id in sel {
                    if on {
                        a.items.insert(*id);
                    } else {
                        a.items.remove(id);
                    }
                }
                changed = true;
            }
        }
        if ui.small_button("+ New album with selection").clicked() {
            self.adding_album = true;
        }
        if changed {
            self.changed();
        }
    }

    // ------------------------------------------------------------------ dialogs

    fn dialogs(&mut self, ctx: &egui::Context) {
        let Some(c) = &self.confirm else { return };
        let (title, body, button, col) = match c {
            Confirm::Apply(ids) => {
                let (mut t, mut m, mut ph) = (0, 0, 0);
                for id in ids {
                    match self.lib.item(*id).and_then(|i| i.suggestion.as_ref()).map(|s| &s.action) {
                        Some(Action::Trash) if self.lib.item(*id).map(|i| i.origin.is_some()).unwrap_or(false) => ph += 1,
                        Some(Action::Trash) => t += 1,
                        Some(Action::Move { .. }) => m += 1,
                        None => {}
                    }
                }
                let mut parts = vec![];
                if t > 0 {
                    parts.push(format!("move {t} file(s) to the Trash"));
                }
                if m > 0 {
                    parts.push(format!("move {m} file(s) into organised folders"));
                }
                if ph > 0 {
                    parts.push(format!("mark {ph} phone file(s) for deletion (the phone only changes when you press Sync on the Phones page)"));
                }
                ("Apply suggestions?".to_string(), format!("This will {}. Moves can be undone in History; trashed files can be put back from the Trash.", parts.join(" and ")), "Apply", if t + ph > 0 { DANGER } else { MOVE })
            }
            Confirm::Trash(ids) => {
                let ph = ids.iter().filter(|id| self.lib.item(**id).map(|i| i.origin.is_some()).unwrap_or(false)).count();
                let extra = if ph > 0 { format!(" {ph} of them come from a phone: they are marked and deleted there at the next sync.") } else { String::new() };
                ("Remove files?".into(), format!("{} file(s) will go to the system Trash. You can put them back from there.{extra}", ids.len() - ph), "Remove", DANGER)
            }
            Confirm::MoveTo(ids, d) => ("Move files?".into(), format!("Move {} file(s) to {}? You can undo this in History.", ids.len(), d.display()), "Move", MOVE),
            Confirm::DeleteAlbum(id) => (
                "Delete album?".into(),
                format!("The album \"{}\" is removed. The files themselves stay where they are.", self.lib.albums.iter().find(|a| a.id == *id).map(|a| a.name.as_str()).unwrap_or("")),
                "Delete album",
                DANGER,
            ),
        };
        let mut result = None;
        let modal = egui::Modal::new(egui::Id::unique("confirm")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.label(RichText::new(title).size(17.0).strong());
            ui.add_space(6.0);
            ui.label(body);
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui.add(egui::Button::new(RichText::new(button).color(Color32::WHITE)).fill(col)).clicked() {
                    result = Some(true);
                }
                if ui.button("Cancel").clicked() {
                    result = Some(false);
                }
            });
        });
        if modal.should_close() && result.is_none() {
            result = Some(false);
        }
        match result {
            Some(true) => {
                let c = self.confirm.take().unwrap();
                self.run_confirm(ctx, c);
            }
            Some(false) => self.confirm = None,
            None => {}
        }
    }

    fn toast(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        if let Some((msg, until, err)) = self.toast.clone() {
            if now > until {
                self.toast = None;
                return;
            }
            egui::Area::new(egui::Id::unique("toast"))
                .anchor(egui::Align2::CENTER_BOTTOM, vec2(0.0, -40.0))
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    egui::Frame::new()
                        .fill(if err { Color32::from_rgb(70, 30, 34) } else { Color32::from_rgb(30, 52, 42) })
                        .stroke(Stroke::new(1.0, if err { DANGER } else { OK }))
                        .corner_radius(10.0)
                        .inner_margin(egui::Margin::symmetric(16, 10))
                        .show(ui, |ui| {
                            ui.set_max_width(560.0);
                            ui.label(msg);
                        });
                });
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
    }

    fn screenshot(&mut self, ctx: &egui::Context) {
        let Some(shot) = &mut self.shot else { return };
        ctx.request_repaint();
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
        if shot.done.load(Ordering::Relaxed) || self.frame_no > 600 {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        if self.frame_no >= 120 && !shot.requested {
            shot.requested = true;
            let path = shot.path.clone();
            let done = shot.done.clone();
            let c = ctx.clone();
            ctx.request_screenshot(move |img| {
                let [w, h] = img.resolution();
                let mut buf = image::RgbaImage::new(w as u32, h as u32);
                for (i, px) in img.pixels().iter().enumerate() {
                    let [r, g, b, _] = px.to_array();
                    buf.put_pixel((i % w) as u32, (i / w) as u32, image::Rgba([r, g, b, 255]));
                }
                if let Some(dir) = path.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                if let Err(e) = buf.save(&path) {
                    eprintln!("could not save screenshot: {e}");
                }
                done.store(true, Ordering::Relaxed);
                c.request_repaint();
            });
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
    }

    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw: &mut egui::RawInput) {
        if let Some(p) = self.promo.as_mut() {
            p.input(raw);
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if self.dirty {
            self.lib.save();
        }
    }
}

/// Draw the sample library headless for `frames` frames on one page, optionally
/// with an activity animation showing. Used by the tests to check every screen.
#[doc(hidden)]
pub fn render_sample(view: &str, activity: Option<&str>, frames: usize) -> usize {
    let ctx = egui::Context::default();
    let mut app = App::new(&ctx, None, true, Some(view.to_string()), None);
    app.preview_activity = activity.map(str::to_string);
    let mut shapes = 0;
    for i in 0..frames {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1360.0, 860.0))),
            time: Some(i as f64 / 30.0),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| app.draw(ui));
        out.textures_delta.clear();
        shapes = out.shapes.len();
    }
    shapes
}

/// Play a whole promotion film headless (no recording). Returns the frames drawn
/// and how many plan/phone/scan steps ended in the expected state.
#[doc(hidden)]
pub fn render_promo(film: &str) -> (u64, bool) {
    let ctx = egui::Context::default();
    let f = Film::parse(film).expect("tour or phone");
    let p = promo::Promo::new(f, std::env::temp_dir().join("unused.mp4"));
    let mut app = App::new(&ctx, None, true, None, Some(p));
    let total = app.promo.as_ref().map(|p| p.total()).unwrap_or(0);
    for _ in 0..total {
        let mut input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1360.0, 860.0))), ..Default::default() };
        if let Some(p) = app.promo.as_mut() {
            p.input(&mut input);
        }
        let mut out = ctx.run_ui(input, |ui| app.draw(ui));
        out.textures_delta.clear();
    }
    let ok = match f {
        Film::Tour => app.lib.items.len() > 40 && app.lib.plan.is_empty() && app.scan_rx.is_none() && app.lib.settings.ai_builtin == "clip-vit-b16",
        Film::Phone => app.lib.items.iter().any(|i| i.origin.is_some()) && !app.lib.items.iter().any(|i| i.phone_delete) && app.phone_rx.is_none(),
    };
    (total, ok)
}

impl App {
    fn draw(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if !self.styled {
            theme::apply(&ctx);
            self.styled = true;
        }
        self.frame_no += 1;
        self.spots.clear();
        if let Some(mut p) = self.promo.take() {
            promo::step(self, &mut p, &ctx);
            self.promo = Some(p);
        }
        self.poll(&ctx);
        self.poll_phone(&ctx);
        self.poll_storage(&ctx);
        self.thumbs.pump(&ctx);

        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) && self.confirm.is_none() {
            self.selected.clear();
        }
        if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::A)) && !ctx.egui_wants_keyboard_input() {
            self.selected = self.visible().into_iter().collect();
        }

        egui::Panel::top("top").frame(egui::Frame::new().fill(theme::PANEL).inner_margin(egui::Margin::symmetric(14, 4))).show(ui, |ui| self.top_bar(ui));
        egui::Panel::bottom("status").frame(egui::Frame::new().fill(theme::PANEL).inner_margin(egui::Margin::symmetric(14, 4))).show(ui, |ui| self.status_bar(ui));
        egui::Panel::left("nav")
            .resizable(true)
            .default_size(220.0)
            .size_range(180.0..=320.0)
            .frame(egui::Frame::new().fill(theme::PANEL).inner_margin(egui::Margin::symmetric(10, 4)))
            .show(ui, |ui| self.sidebar(ui));
        let show_details = !self.selected.is_empty() && !matches!(self.view, View::Settings | View::History | View::Phones | View::Plan);
        if show_details {
            egui::Panel::right("details")
                .resizable(true)
                .default_size(310.0)
                .size_range(260.0..=480.0)
                .frame(egui::Frame::new().fill(theme::PANEL).inner_margin(egui::Margin::symmetric(14, 4)))
                .show(ui, |ui| self.details(ui));
        }
        egui::CentralPanel::no_frame()
            .frame(egui::Frame::new().fill(theme::BG).inner_margin(egui::Margin::same(16)))
            .show(ui, |ui| self.central(ui));

        self.dialogs(&ctx);
        self.activity_card(&ctx);
        self.toast(&ctx);
        self.screenshot(&ctx);
        if let Some(p) = self.promo.as_mut() {
            promo::paint(p, &self.spots, &ctx);
        }

        let t = ctx.input(|i| i.time);
        if self.plan_due && t - self.plan_at > 1.0 && self.scan_rx.is_none() {
            let before = self.lib.plan.len();
            rules::plan_refresh(&mut self.lib);
            if self.lib.plan.len() != before {
                self.plan_off.clear();
            }
            self.plan_due = false;
            self.plan_at = t;
        }
        if self.dirty && t - self.last_save > 3.0 && self.scan_rx.is_none() {
            self.lib.save();
            self.dirty = false;
            self.last_save = t;
        }
    }

}

fn drive_icon(p: &egui::Painter, r: Rect, col: Color32) {
    let body = Rect::from_center_size(r.center(), vec2(r.width(), r.height() * 0.7));
    p.rect_stroke(body, 4.0, Stroke::new(2.0, col), StrokeKind::Inside);
    p.circle_filled(body.right_center() - vec2(6.0, 0.0), 2.0, OK);
    p.line_segment([body.left_center() + vec2(5.0, 0.0), body.center() + vec2(2.0, 0.0)], Stroke::new(2.0, col));
}

pub fn truncate_mid(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max {
        return s.to_string();
    }
    let keep = max.saturating_sub(1) / 2;
    let head: String = s.chars().take(keep).collect();
    let tail: String = s.chars().skip(n - keep).collect();
    format!("{head}…{tail}")
}

/// Link files copied off a phone to where they live on the phone.
fn attach_phone_origins(lib: &mut Library) {
    let manifest = phone::Manifest::load();
    if manifest.files.is_empty() {
        return;
    }
    let map = manifest.by_local();
    for it in lib.items.iter_mut() {
        if it.origin.is_none() {
            if let Some(f) = map.get(&it.path) {
                it.origin = Some(f.origin.clone());
                if it.thumb.is_none() {
                    if let Some(t) = &f.thumb {
                        crate::scan::analyse_thumb(it, t);
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------- drawing helpers

fn card_frame() -> egui::Frame {
    egui::Frame::new().fill(CARD).corner_radius(10.0).inner_margin(12.0)
}

fn chip(ui: &mut egui::Ui, text: &str, active: bool, color: Option<Color32>) -> egui::Response {
    let rt = RichText::new(text).size(12.0).color(if active { Color32::WHITE } else { color.unwrap_or(Color32::from_rgb(205, 206, 216)) });
    ui.add(
        egui::Button::new(rt)
            .fill(if active { theme::ACCENT_SOFT } else { Color32::from_rgb(40, 41, 51) })
            .stroke(Stroke::new(1.0, if active { ACCENT } else { Color32::from_rgb(55, 56, 68) }))
            .corner_radius(12.0)
            .small(),
    )
}

fn pill(p: &egui::Painter, at: Pos2, text: &str, col: Color32) {
    let galley = p.layout_no_wrap(text.to_string(), egui::FontId::proportional(10.5), Color32::WHITE);
    let r = Rect::from_min_size(at, galley.size() + vec2(12.0, 5.0));
    p.rect_filled(r, 8.0, col.gamma_multiply(0.92));
    p.galley(r.min + vec2(6.0, 2.5), galley, Color32::WHITE);
}

fn star(p: &egui::Painter, c: Pos2, r: f32, col: Color32) {
    let pts: Vec<Pos2> = (0..10)
        .map(|i| {
            let a = std::f32::consts::PI * (i as f32) / 5.0 - std::f32::consts::FRAC_PI_2;
            let rr = if i % 2 == 0 { r } else { r * 0.45 };
            c + vec2(a.cos(), a.sin()) * rr
        })
        .collect();
    p.circle_filled(c, r + 3.0, Color32::from_black_alpha(140));
    // Star is concave: draw as triangles from the centre.
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(c, col);
    for pt in &pts {
        mesh.colored_vertex(*pt, col);
    }
    for i in 0..10u32 {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % 10);
    }
    p.add(egui::Shape::mesh(mesh));
}

/// Small vector icons (the default font has no symbol glyphs).
fn draw_icon(p: &egui::Painter, c: Pos2, name: &str, col: Color32) {
    let st = Stroke::new(1.4, col);
    let sq = |center: Pos2, s: f32| Rect::from_center_size(center, vec2(s, s));
    match name {
        "all" => {
            for (dx, dy) in [(-3.0, -3.0), (3.0, -3.0), (-3.0, 3.0), (3.0, 3.0)] {
                p.rect_filled(sq(c + vec2(dx, dy), 4.5), 1.0, col);
            }
        }
        "photo" => {
            p.rect_stroke(sq(c, 12.0), 2.0, st, StrokeKind::Middle);
            p.add(egui::Shape::convex_polygon(vec![c + vec2(-5.0, 5.0), c + vec2(-1.0, 0.0), c + vec2(5.0, 5.0)], col, Stroke::NONE));
            p.circle_filled(c + vec2(2.5, -2.5), 1.6, col);
        }
        "video" => {
            p.add(egui::Shape::convex_polygon(vec![c + vec2(-4.0, -6.0), c + vec2(6.0, 0.0), c + vec2(-4.0, 6.0)], col, Stroke::NONE));
        }
        "doc" => {
            p.rect_stroke(Rect::from_center_size(c, vec2(10.0, 13.0)), 1.5, st, StrokeKind::Middle);
            for k in 0..3 {
                let y = c.y - 2.5 + k as f32 * 2.8;
                p.line_segment([pos2(c.x - 2.5, y), pos2(c.x + 2.5, y)], Stroke::new(1.0, col));
            }
        }
        "other" => {
            p.add(egui::Shape::convex_polygon(vec![c + vec2(0.0, -6.0), c + vec2(6.0, 0.0), c + vec2(0.0, 6.0), c + vec2(-6.0, 0.0)], Color32::TRANSPARENT, st));
        }
        "star" => star_plain(p, c, 6.5, col),
        "spark" => {
            for a in [0.0f32, 0.785] {
                let d = vec2(a.cos(), a.sin()) * 6.5;
                p.line_segment([c - d, c + d], st);
                let d2 = vec2(-d.y, d.x);
                p.line_segment([c - d2, c + d2], st);
            }
        }
        "dup" => {
            p.rect_stroke(sq(c + vec2(-2.0, -2.0), 8.0), 1.5, st, StrokeKind::Middle);
            p.rect_filled(sq(c + vec2(2.5, 2.5), 8.0), 1.5, col);
        }
        "blur" => {
            p.circle_stroke(c, 6.0, Stroke::new(1.0, col.gamma_multiply(0.5)));
            p.circle_stroke(c, 3.5, st);
        }
        "screen" => {
            p.rect_stroke(Rect::from_center_size(c, vec2(8.0, 13.0)), 2.0, st, StrokeKind::Middle);
        }
        "large" => {
            p.circle_filled(c, 5.5, col);
        }
        "move" => {
            p.line_segment([c + vec2(-6.0, 0.0), c + vec2(5.0, 0.0)], st);
            p.line_segment([c + vec2(1.5, -4.0), c + vec2(5.5, 0.0)], st);
            p.line_segment([c + vec2(1.5, 4.0), c + vec2(5.5, 0.0)], st);
        }
        "album" => {
            p.rect_stroke(sq(c + vec2(1.5, 1.5), 9.0), 2.0, st, StrokeKind::Middle);
            p.line_segment([c + vec2(-5.0, 3.0), c + vec2(-5.0, -5.0)], st);
            p.line_segment([c + vec2(-5.0, -5.0), c + vec2(3.0, -5.0)], st);
        }
        "plus" => {
            p.line_segment([c + vec2(-5.5, 0.0), c + vec2(5.5, 0.0)], st);
            p.line_segment([c + vec2(0.0, -5.5), c + vec2(0.0, 5.5)], st);
        }
        "tag" => {
            let pts = vec![c + vec2(-6.0, -6.0), c + vec2(1.0, -6.0), c + vec2(6.5, -0.5), c + vec2(-0.5, 6.5), c + vec2(-6.0, 1.0), c + vec2(-6.0, -6.0)];
            p.add(egui::Shape::line(pts, st));
            p.circle_filled(c + vec2(-3.0, -3.0), 1.3, st.color);
        }
        "smart" => {
            p.rect_stroke(sq(c + vec2(1.5, 1.5), 9.0), 2.0, st, StrokeKind::Middle);
            p.line_segment([c + vec2(-5.0, 3.0), c + vec2(-5.0, -5.0)], st);
            p.line_segment([c + vec2(-5.0, -5.0), c + vec2(3.0, -5.0)], st);
            p.circle_filled(c + vec2(5.5, -5.5), 2.2, st.color);
        }
        "history" => {
            p.circle_stroke(c, 5.5, st);
            p.line_segment([c, c + vec2(0.0, -3.5)], st);
            p.line_segment([c, c + vec2(2.5, 1.5)], st);
        }
        _ => {
            p.circle_stroke(c, 5.0, Stroke::new(2.5, col));
            p.circle_filled(c, 1.5, col);
        }
    }
}

fn star_plain(p: &egui::Painter, c: Pos2, r: f32, col: Color32) {
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(c, col);
    for i in 0..10 {
        let a = std::f32::consts::PI * (i as f32) / 5.0 - std::f32::consts::FRAC_PI_2;
        let rr = if i % 2 == 0 { r } else { r * 0.45 };
        mesh.colored_vertex(c + vec2(a.cos(), a.sin()) * rr, col);
    }
    for i in 0..10u32 {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % 10);
    }
    p.add(egui::Shape::mesh(mesh));
}

fn logo(p: &egui::Painter, r: Rect) {
    let s = r.width();
    let a = Rect::from_min_size(r.min, vec2(s * 0.62, s * 0.62));
    let b = Rect::from_min_size(r.min + vec2(s * 0.38, s * 0.38), vec2(s * 0.62, s * 0.62));
    p.rect_filled(a, s * 0.16, ACCENT);
    p.rect_filled(b, s * 0.16, Color32::from_rgb(66, 196, 190));
    p.rect_filled(a.intersect(b), s * 0.06, Color32::from_rgb(235, 235, 255));
}

fn hsv(h: f32, s: f32, v: f32) -> Color32 {
    let c = egui::ecolor::Hsva::new(h.rem_euclid(1.0), s, v, 1.0);
    Color32::from(c)
}

fn gradient(p: &egui::Painter, r: Rect, top: Color32, bottom: Color32) {
    let mut m = egui::Mesh::default();
    m.colored_vertex(r.left_top(), top);
    m.colored_vertex(r.right_top(), top);
    m.colored_vertex(r.right_bottom(), bottom);
    m.colored_vertex(r.left_bottom(), bottom);
    m.add_triangle(0, 1, 2);
    m.add_triangle(0, 2, 3);
    p.add(egui::Shape::mesh(m));
}

/// Generated landscape for sample items (no real photos are bundled).
fn demo_picture(p: &egui::Painter, r: Rect, it: &Item) {
    let h = it.demo_hue;
    let p = p.with_clip_rect(r.intersect(p.clip_rect()));
    match it.kind {
        Kind::Photo if it.is_screenshot => {
            gradient(&p, r, Color32::from_rgb(40, 44, 60), Color32::from_rgb(28, 30, 40));
            let pad = r.width() * 0.22;
            let phone = Rect::from_min_max(pos2(r.left() + pad, r.top() + 8.0), pos2(r.right() - pad, r.bottom() - 8.0));
            p.rect_filled(phone, 8.0, Color32::from_rgb(235, 236, 242));
            for k in 0..5 {
                let y = phone.top() + 14.0 + k as f32 * (phone.height() - 20.0) / 5.0;
                let wfrac = [0.8, 0.6, 0.7, 0.5, 0.65][k];
                p.rect_filled(Rect::from_min_size(pos2(phone.left() + 8.0, y), vec2((phone.width() - 16.0) * wfrac, 5.0)), 2.0, hsv(h, 0.4, 0.75));
            }
        }
        Kind::Photo => {
            let dark = it.brightness.unwrap_or(0.5) < 0.1;
            let v = if dark { 0.12 } else { 1.0 };
            gradient(&p, r, hsv(h, 0.55, 0.95 * v), hsv(h + 0.08, 0.35, 0.99 * v));
            let sun = pos2(r.left() + r.width() * (0.3 + h * 0.4), r.top() + r.height() * 0.35);
            p.circle_filled(sun, r.width() * 0.09, hsv(0.12, 0.25, v).gamma_multiply(0.95));
            let base = r.bottom();
            let m1 = vec![pos2(r.left(), base), pos2(r.left(), r.top() + r.height() * 0.65), pos2(r.left() + r.width() * 0.35, r.top() + r.height() * 0.42), pos2(r.left() + r.width() * 0.7, r.top() + r.height() * 0.7), pos2(r.left() + r.width() * 0.7, base)];
            p.add(egui::Shape::convex_polygon(m1, hsv(h + 0.45, 0.45, 0.45 * v), Stroke::NONE));
            let m2 = vec![pos2(r.left() + r.width() * 0.3, base), pos2(r.left() + r.width() * 0.68, r.top() + r.height() * 0.5), pos2(r.right(), r.top() + r.height() * 0.68), pos2(r.right(), base)];
            p.add(egui::Shape::convex_polygon(m2, hsv(h + 0.5, 0.5, 0.32 * v), Stroke::NONE));
            if it.sharpness.unwrap_or(100.0) < 50.0 {
                p.rect_filled(r, 0.0, Color32::from_white_alpha(70));
            }
        }
        _ => file_icon(&p, r, it),
    }
}

fn file_icon(p: &egui::Painter, r: Rect, it: &Item) {
    let ext = it.path.extension().and_then(|e| e.to_str()).unwrap_or("").to_uppercase();
    match it.kind {
        Kind::Video => {
            let h = if it.demo { it.demo_hue } else { 0.62 };
            gradient(p, r, hsv(h, 0.5, 0.55), hsv(h + 0.1, 0.6, 0.3));
            let c = r.center();
            let s = r.width().min(r.height()) * 0.16;
            p.circle_filled(c, s * 1.6, Color32::from_black_alpha(110));
            p.add(egui::Shape::convex_polygon(vec![c + vec2(-s * 0.6, -s), c + vec2(s, 0.0), c + vec2(-s * 0.6, s)], Color32::WHITE, Stroke::NONE));
        }
        _ => {
            let col = match ext.as_str() {
                "PDF" => Color32::from_rgb(229, 83, 75),
                "DOC" | "DOCX" | "PAGES" => Color32::from_rgb(66, 133, 244),
                "XLS" | "XLSX" | "CSV" | "NUMBERS" => Color32::from_rgb(52, 168, 83),
                "PPT" | "PPTX" | "KEY" => Color32::from_rgb(244, 160, 0),
                "DMG" | "PKG" | "EXE" | "ZIP" => Color32::from_rgb(130, 130, 150),
                _ => Color32::from_rgb(110, 120, 140),
            };
            let s = r.height().min(r.width());
            let pw = s * 0.5;
            let ph = s * 0.64;
            let page = Rect::from_center_size(r.center(), vec2(pw, ph));
            p.rect_filled(page, s * 0.05, Color32::from_rgb(232, 233, 240));
            if s > 50.0 {
                for k in 0..4 {
                    let y = page.top() + ph * (0.2 + k as f32 * 0.12);
                    p.rect_filled(Rect::from_min_size(pos2(page.left() + pw * 0.15, y), vec2(pw * 0.7, ph * 0.04)), 1.0, Color32::from_rgb(190, 192, 204));
                }
                let tag = Rect::from_min_size(pos2(page.left() - pw * 0.1, page.bottom() - ph * 0.32), vec2(pw * 0.8, ph * 0.2));
                p.rect_filled(tag, 3.0, col);
                p.text(tag.center(), egui::Align2::CENTER_CENTER, if ext.is_empty() { "FILE".into() } else { ext.clone() }, egui::FontId::proportional((s * 0.1).clamp(8.0, 16.0)), Color32::WHITE);
            } else {
                p.rect_filled(Rect::from_min_size(pos2(page.left(), page.bottom() - ph * 0.3), vec2(pw, ph * 0.3)), 2.0, col);
            }
        }
    }
}

fn cover_uv(tex: egui::Vec2, target: egui::Vec2) -> Rect {
    let ta = tex.x / tex.y.max(1.0);
    let ra = target.x / target.y.max(1.0);
    if ta > ra {
        let w = ra / ta;
        Rect::from_min_max(pos2((1.0 - w) / 2.0, 0.0), pos2((1.0 + w) / 2.0, 1.0))
    } else {
        let h = ta / ra;
        Rect::from_min_max(pos2(0.0, (1.0 - h) / 2.0), pos2(1.0, (1.0 + h) / 2.0))
    }
}

fn fit(tex: egui::Vec2, r: Rect) -> Rect {
    let scale = (r.width() / tex.x).min(r.height() / tex.y);
    Rect::from_center_size(r.center(), tex * scale)
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let t: String = s.chars().take(max.saturating_sub(1)).collect();
        format!("{t}…")
    }
}

// ---------------------------------------------------------------------- entry point

pub fn run(screenshot: Option<PathBuf>, demo: bool, start_view: Option<String>, film: Option<(Film, PathBuf)>) -> eframe::Result {
    let shot = screenshot.is_some() || film.is_some();
    let mut vp = egui::ViewportBuilder::default()
        .with_title("Organiser")
        .with_inner_size([1360.0, 860.0])
        .with_min_inner_size([960.0, 600.0]);
    if shot {
        vp = vp.with_active(false);
        #[cfg(target_os = "windows")]
        {
            vp = vp.with_window_level(egui::WindowLevel::AlwaysOnBottom);
        }
    }
    #[allow(unused_mut)]
    let mut options = eframe::NativeOptions { viewport: vp, ..Default::default() };
    #[cfg(target_os = "macos")]
    if shot {
        options.event_loop_builder = Some(Box::new(|b| {
            use winit::platform::macos::EventLoopBuilderExtMacOS;
            b.with_activate_ignoring_other_apps(false);
        }));
    }
    eframe::run_native("Organiser", options, Box::new(move |cc| Ok(Box::new(App::new(&cc.egui_ctx, screenshot, demo, start_view, film.map(|(f, out)| promo::Promo::new(f, out)))))))
}

/// Write the app icon (the logo on a dark rounded tile) as a square PNG.
pub fn write_icon(path: &std::path::Path, size: u32) -> Result<(), String> {
    let s = size as f32;
    // A rounded square: inside test with soft edges.
    let rounded = |x: f32, y: f32, x0: f32, y0: f32, w: f32, r: f32| -> f32 {
        let cx = x.clamp(x0 + r, x0 + w - r);
        let cy = y.clamp(y0 + r, y0 + w - r);
        let d = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt();
        (r - d + 0.5).clamp(0.0, 1.0)
    };
    let blend = |dst: [f32; 4], c: [f32; 3], a: f32| -> [f32; 4] {
        [dst[0] * (1.0 - a) + c[0] * a, dst[1] * (1.0 - a) + c[1] * a, dst[2] * (1.0 - a) + c[2] * a, dst[3] + (1.0 - dst[3]) * a]
    };
    // macOS icons leave a margin around the tile.
    let tile0 = s * 0.1;
    let tile = s * 0.8;
    let lw = tile * 0.56;
    let l0 = tile0 + (tile - lw) / 2.0;
    let (sq, off) = (lw * 0.62, lw * 0.38);
    let accent = [ACCENT.r() as f32, ACCENT.g() as f32, ACCENT.b() as f32];
    let mut img = image::RgbaImage::new(size, size);
    for (x, y, px) in img.enumerate_pixels_mut() {
        let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
        let mut c = [0.0f32; 4];
        let t = fy / s;
        c = blend(c, [34.0 - 10.0 * t, 35.0 - 10.0 * t, 48.0 - 12.0 * t], rounded(fx, fy, tile0, tile0, tile, tile * 0.225));
        let a = rounded(fx, fy, l0, l0, sq, sq * 0.26);
        let b = rounded(fx, fy, l0 + off, l0 + off, sq, sq * 0.26);
        c = blend(c, accent, a);
        c = blend(c, [66.0, 196.0, 190.0], b);
        let ov = rounded(fx, fy, l0 + off, l0 + off, sq - off, (sq - off) * 0.2);
        c = blend(c, [235.0, 235.0, 255.0], ov.min(a));
        // The colours above are premultiplied by coverage; PNG wants them straight.
        let alpha = c[3];
        let un = |v: f32| if alpha > 0.0 { (v / alpha).round().clamp(0.0, 255.0) as u8 } else { 0 };
        *px = image::Rgba([un(c[0]), un(c[1]), un(c[2]), (alpha * 255.0).round() as u8]);
    }
    img.save(path).map_err(|e| e.to_string())
}
