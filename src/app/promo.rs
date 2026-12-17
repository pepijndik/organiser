//! Short promotion films of the app, recorded from its own window.
//!
//! `organiser --promo tour|phone <film.mp4>` plays a scripted walk through the
//! sample library: a pointer moves and clicks, captions explain each step, and
//! the work (scanning, copying from a phone, syncing) is acted out with the real
//! screens and animations. Nothing on disk or on a phone is touched. Every frame
//! is drawn at a fixed 30 frames per second of film time and piped to ffmpeg.

use super::{logo, App, View};
use crate::anim::Scene;
use crate::model::{Action, Item, Kind, Suggestion};
use crate::phone::PhoneInfo;
use crate::storage::Drive;
use crate::theme::{ACCENT, BG, MUTED, TEXT};
use eframe::egui::{self, pos2, vec2, Color32, Pos2, Rect, Stroke};
use std::any::Any;
use std::collections::{BTreeSet, HashMap};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};

const FPS: f64 = 30.0;
const PHONE: &str = "Pixel 8";

#[derive(Clone, Copy, PartialEq)]
pub enum Film {
    Tour,
    Phone,
}

impl Film {
    pub fn parse(s: &str) -> Option<Film> {
        match s {
            "tour" | "settings" | "scan" => Some(Film::Tour),
            "phone" | "sync" => Some(Film::Phone),
            _ => None,
        }
    }
}

type Run = fn(&mut App, &mut Promo, &egui::Context);
type Tween = fn(&mut App, &mut Promo, &egui::Context, f32);

enum Act {
    Caption(&'static str),
    NoCaption,
    /// Move the pointer onto a marked spot ("a|b" tries a, then b) in so many seconds.
    Point(&'static str, f64),
    Click,
    Do(Run),
    Over(f64, Tween),
    /// A full-window title card: (seconds, title, line).
    Card(f64, &'static str, &'static str),
}

struct Sink {
    child: Option<Child>,
    out: PathBuf,
    error: Option<String>,
}

pub struct Promo {
    film: Film,
    frame: u64,
    total: u64,
    script: Vec<(f64, Act)>,
    next: usize,
    tweens: Vec<(f64, f64, Tween)>,
    cursor: Pos2,
    from: Pos2,
    moving: Option<(f64, f64, &'static str)>,
    follow: Option<&'static str>,
    clicks: Vec<f64>,
    caption: Option<(f64, &'static str)>,
    caption_out: Option<(f64, &'static str)>,
    cards: Vec<(f64, f64, &'static str, &'static str)>,
    keep: Vec<Box<dyn Any>>,
    /// The sample files, revealed as the acted-out work goes on.
    stash: Vec<Item>,
    stash_albums: Vec<crate::model::Album>,
    pub have_models: BTreeSet<String>,
    /// Where key buttons were last frame (the screens refill App::spots each frame).
    spots: HashMap<String, Rect>,
    scroll_to: Option<f32>,
    pub work: PathBuf,
    sink: Arc<Mutex<Sink>>,
    asked: u64,
    written: Arc<AtomicU64>,
    finished: bool,
}

impl Promo {
    pub fn new(film: Film, out: PathBuf) -> Promo {
        let script = match film {
            Film::Tour => tour(),
            Film::Phone => phone_film(),
        };
        let end = script.iter().map(|(t, a)| t + if let Act::Card(d, ..) = a { *d } else { 0.0 }).fold(0.0, f64::max);
        Promo {
            film,
            frame: 0,
            total: (end * FPS).ceil() as u64,
            script,
            next: 0,
            tweens: vec![],
            cursor: pos2(700.0, 460.0),
            from: pos2(700.0, 460.0),
            moving: None,
            follow: None,
            clicks: vec![],
            caption: None,
            caption_out: None,
            cards: vec![],
            keep: vec![],
            stash: vec![],
            stash_albums: vec![],
            have_models: ["clip-vit-b32".to_string()].into_iter().collect(),
            spots: HashMap::new(),
            scroll_to: None,
            work: PathBuf::from("/Library/Application Support/Organiser"),
            sink: Arc::new(Mutex::new(Sink { child: None, out, error: None })),
            asked: 0,
            written: Arc::new(AtomicU64::new(0)),
            finished: false,
        }
    }

    pub fn total(&self) -> u64 {
        self.total
    }

    fn t(&self) -> f64 {
        self.frame.saturating_sub(1) as f64 / FPS
    }

    /// A channel nobody writes to, so the screens think work is going on.
    fn fake<T: 'static>(&mut self) -> Receiver<T> {
        let (tx, rx) = std::sync::mpsc::channel::<T>();
        self.keep.push(Box::new(tx));
        rx
    }

    /// Film time and the pointer replace the real clock and mouse.
    pub fn input(&mut self, raw: &mut egui::RawInput) {
        raw.events.retain(|e| {
            !matches!(
                e,
                egui::Event::PointerMoved(_)
                    | egui::Event::PointerButton { .. }
                    | egui::Event::PointerGone
                    | egui::Event::MouseWheel { .. }
                    | egui::Event::Key { .. }
                    | egui::Event::Text(_)
                    | egui::Event::Zoom(_)
            )
        });
        raw.time = Some(self.frame as f64 / FPS);
        raw.predicted_dt = (1.0 / FPS) as f32;
        raw.events.push(egui::Event::PointerMoved(self.cursor));
        self.frame += 1;
    }
}

/// Set up the sample library for a film.
pub fn prepare(app: &mut App, p: &mut Promo) {
    app.selected.clear();
    app.anchor = None;
    app.lib.settings.ai_enabled = true;
    app.lib.settings.ai_engine = "builtin".into();
    app.lib.settings.ai_builtin = "clip-vit-b32".into();
    app.drives = vec![
        Drive { name: "This computer".into(), mount: PathBuf::from("/"), free: 182_000_000_000, total: 494_000_000_000, internal: true },
        Drive { name: "Samsung T7".into(), mount: PathBuf::from("/Volumes/Samsung T7"), free: 1_310_000_000_000, total: 2_000_000_000_000, internal: false },
    ];
    app.usage = vec![("Thumbnails", 1_240_000_000), ("Phone preview copies", 3_420_000_000), ("AI models", 605_000_000)];
    for it in app.lib.items.iter_mut() {
        if let Some(o) = it.origin.as_mut() {
            o.device_name = PHONE.into();
            it.auto_tags.remove("Sample Pixel 8");
            it.auto_tags.insert(PHONE.into());
        }
    }
    match p.film {
        Film::Tour => {
            p.stash = std::mem::take(&mut app.lib.items).into_iter().map(unmark).collect();
            p.stash_albums = std::mem::take(&mut app.lib.albums);
            app.lib.plan.clear();
            app.lib.last_scan = None;
            app.view = View::All;
        }
        Film::Phone => {
            let (phone, rest): (Vec<Item>, Vec<Item>) = std::mem::take(&mut app.lib.items).into_iter().partition(|i| i.origin.is_some());
            app.lib.items = rest;
            let ids: BTreeSet<u64> = app.lib.items.iter().map(|i| i.id).collect();
            for a in app.lib.albums.iter_mut() {
                a.items.retain(|i| ids.contains(i));
            }
            // The phone film is about clearing space: leave out the "sort into folders" ideas.
            p.stash = phone
                .into_iter()
                .map(unmark)
                .map(|mut it| {
                    if matches!(it.suggestion.as_ref().map(|s| &s.action), Some(Action::Move { .. })) {
                        it.suggestion = None;
                    }
                    it
                })
                .collect();
            app.phones.clear();
            app.view = View::Phones;
        }
    }
    app.changed();
}

/// The sample marks a few phone photos as agreed already; the films start before that.
fn unmark(mut it: Item) -> Item {
    if it.phone_delete {
        it.phone_delete = false;
        let why = if it.is_screenshot {
            "Screenshot older than 3 months"
        } else if it.auto_tags.contains("blurry") {
            "Very blurry"
        } else if it.auto_tags.contains("dark") {
            "Almost black: probably taken by accident"
        } else {
            "Almost the same as a sharper photo"
        };
        it.suggestion = Some(Suggestion { action: Action::Trash, reasons: vec![why.into()], confidence: 0.75, source: "rules".into() });
    }
    it
}

/// Advance the script to the current film time. Runs before the screens are drawn.
pub fn step(app: &mut App, p: &mut Promo, ctx: &egui::Context) {
    let t = p.t();
    while p.next < p.script.len() && p.script[p.next].0 <= t + 1e-9 {
        let at = p.script[p.next].0;
        let act = std::mem::replace(&mut p.script[p.next].1, Act::NoCaption);
        p.next += 1;
        match act {
            Act::Caption(s) => {
                p.caption_out = p.caption.take();
                p.caption = Some((at, s));
            }
            Act::NoCaption => {
                if let Some(c) = p.caption.take() {
                    p.caption_out = Some(c);
                }
            }
            Act::Point(spot, secs) => {
                p.from = p.cursor;
                p.moving = Some((at, secs, spot));
                p.follow = None;
            }
            Act::Click => p.clicks.push(at),
            Act::Do(f) => f(app, p, ctx),
            Act::Over(secs, f) => p.tweens.push((at, secs, f)),
            Act::Card(secs, a, b) => p.cards.push((at, secs, a, b)),
        }
    }
    let tweens = std::mem::take(&mut p.tweens);
    let mut keep = vec![];
    for (start, secs, f) in tweens {
        let frac = ((t - start) / secs).clamp(0.0, 1.0) as f32;
        f(app, p, ctx, frac);
        if frac < 1.0 {
            keep.push((start, secs, f));
        }
    }
    p.tweens.extend(keep);
}

fn ease(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

fn spot(spots: &HashMap<String, Rect>, key: &str) -> Option<Pos2> {
    key.split('|').find_map(|k| spots.get(k)).map(|r| r.center())
}

/// Pointer, captions and title cards on top of everything, then record the frame.
pub fn paint(p: &mut Promo, spots: &HashMap<String, Rect>, ctx: &egui::Context) {
    p.spots = spots.clone();
    let t = p.t();
    let screen = ctx.content_rect();
    if let Some((start, secs, key)) = p.moving {
        let frac = ((t - start) / secs) as f32;
        if let Some(to) = spot(spots, key) {
            let e = ease(frac);
            let lift = (e * std::f32::consts::PI).sin() * (p.from.distance(to) * 0.12).min(60.0);
            p.cursor = p.from + (to - p.from) * e - vec2(0.0, lift);
        }
        if frac >= 1.0 {
            p.moving = None;
            p.follow = Some(key);
        }
    } else if let Some(key) = p.follow {
        if let Some(to) = spot(spots, key) {
            p.cursor = to;
        }
    }

    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Debug, egui::Id::unique("promo")));

    // Captions, top centre.
    let draw_caption = |text: &str, alpha: f32, rise: f32| {
        if alpha <= 0.0 {
            return;
        }
        let font = egui::FontId::proportional(19.0);
        let g = painter.layout_no_wrap(text.to_string(), font, TEXT.gamma_multiply(alpha));
        let size = g.size() + vec2(44.0, 22.0);
        let cx = (screen.left() + 230.0 + screen.right() - 390.0) / 2.0;
        let r = Rect::from_center_size(pos2(cx, screen.bottom() - 74.0 - rise), size);
        painter.add(egui::epaint::RectShape::filled(r.translate(vec2(0.0, 6.0)), 14.0, Color32::from_black_alpha((70.0 * alpha) as u8)).with_blur_width(18.0));
        painter.rect_filled(r, 14.0, Color32::from_rgb(28, 29, 40).gamma_multiply(0.96 * alpha));
        painter.rect_stroke(r, 14.0, Stroke::new(1.0, ACCENT.gamma_multiply(0.6 * alpha)), egui::StrokeKind::Inside);
        painter.rect_filled(Rect::from_min_size(r.left_top() + vec2(12.0, 11.0), vec2(4.0, r.height() - 22.0)), 2.0, ACCENT.gamma_multiply(alpha));
        painter.galley(r.left_top() + vec2(26.0, 11.0), g, TEXT);
    };
    if let Some((at, s)) = p.caption_out {
        let a = 1.0 - ((t - at) / 0.25) as f32;
        draw_caption(s, a, (1.0 - a) * 10.0);
        if a <= 0.0 {
            p.caption_out = None;
        }
    }
    if let Some((at, s)) = p.caption {
        let a = ((t - at) / 0.35) as f32;
        draw_caption(s, a.min(1.0), (1.0 - ease(a)) * -12.0);
    }

    // Click ripples and the pointer.
    p.clicks.retain(|c| t - c < 0.6);
    let mut press = 1.0;
    for c in &p.clicks {
        let k = ((t - c) / 0.6) as f32;
        painter.circle_stroke(p.cursor, 8.0 + 26.0 * ease(k), Stroke::new(3.0 * (1.0 - k), ACCENT.gamma_multiply(1.0 - k)));
        painter.circle_filled(p.cursor, 10.0 * (1.0 - k), ACCENT.gamma_multiply(0.35 * (1.0 - k)));
        if k < 0.25 {
            press = 0.85;
        }
    }
    let card_on = p.cards.iter().any(|(at, secs, ..)| t >= *at && t < at + secs);
    if !card_on {
        let s = 1.25 * press;
        let pts: Vec<Pos2> = [(0.0, 0.0), (0.0, 17.0), (4.2, 13.2), (7.2, 20.0), (10.0, 18.8), (7.1, 12.2), (12.6, 12.2)].iter().map(|(x, y)| p.cursor + vec2(*x, *y) * s).collect();
        let shadow: Vec<Pos2> = pts.iter().map(|q| *q + vec2(1.5, 2.5)).collect();
        painter.add(egui::Shape::convex_polygon(shadow, Color32::from_black_alpha(90), Stroke::NONE));
        painter.add(egui::Shape::closed_line(pts.clone(), Stroke::new(2.2, Color32::from_rgb(20, 20, 26))));
        // Fill as two convex halves (the arrow itself is concave).
        painter.add(egui::Shape::convex_polygon(vec![pts[0], pts[1], pts[2], pts[5], pts[6]], Color32::WHITE, Stroke::NONE));
        painter.add(egui::Shape::convex_polygon(vec![pts[2], pts[3], pts[4], pts[5]], Color32::WHITE, Stroke::NONE));
    }

    // Title cards.
    p.cards.retain(|(at, secs, ..)| t < at + secs + 0.1);
    for (at, secs, title, line) in p.cards.clone() {
        if t < at {
            continue;
        }
        let k = (t - at) as f32;
        let fade_in = if at < 0.01 { 1.0 } else { (k / 0.5).min(1.0) };
        let fade_out = ((secs as f32 - k) / 0.6).clamp(0.0, 1.0);
        let a = fade_in.min(fade_out);
        painter.rect_filled(screen, 0.0, BG.gamma_multiply(a));
        let glow = screen.center() + vec2(0.0, -40.0);
        for i in 0..6 {
            painter.circle_filled(glow, 260.0 - i as f32 * 36.0, ACCENT.gamma_multiply(0.025 * a));
        }
        let rise = (1.0 - ease(k / 0.9)) * 16.0;
        let lr = Rect::from_center_size(screen.center() + vec2(0.0, -96.0 + rise), vec2(84.0, 84.0));
        if a > 0.5 {
            logo(&painter, lr);
        }
        painter.text(screen.center() + vec2(0.0, 6.0 + rise), egui::Align2::CENTER_CENTER, title, egui::FontId::proportional(46.0), TEXT.gamma_multiply(a));
        painter.text(screen.center() + vec2(0.0, 58.0 + rise), egui::Align2::CENTER_CENTER, line, egui::FontId::proportional(21.0), MUTED.gamma_multiply(a));
        let w = 220.0 * ease(k / 1.2);
        painter.rect_filled(Rect::from_center_size(screen.center() + vec2(0.0, 92.0 + rise), vec2(w, 3.0)), 2.0, ACCENT.gamma_multiply(a));
    }

    record(p, ctx);
}

fn record(p: &mut Promo, ctx: &egui::Context) {
    ctx.request_repaint();
    ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
    if p.frame <= p.total {
        p.asked += 1;
        let sink = p.sink.clone();
        let written = p.written.clone();
        let c = ctx.clone();
        ctx.request_screenshot(move |img| {
            let [w, h] = img.resolution();
            let mut s = sink.lock().unwrap();
            if s.error.is_none() && s.child.is_none() {
                let mut cmd = Command::new("ffmpeg");
                cmd.args(["-y", "-loglevel", "error", "-f", "rawvideo", "-pix_fmt", "rgba", "-s", &format!("{w}x{h}"), "-r", "30", "-i", "-"]);
                cmd.args(["-vf", "scale=1920:-2:flags=lanczos,format=yuv420p", "-c:v", "libx264", "-preset", "medium", "-crf", "20", "-movflags", "+faststart"]);
                cmd.arg(&s.out).stdin(Stdio::piped());
                if let Some(dir) = s.out.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                match cmd.spawn() {
                    Ok(ch) => s.child = Some(ch),
                    Err(e) => s.error = Some(format!("could not start ffmpeg (is it installed?): {e}")),
                }
            }
            if let Some(stdin) = s.child.as_mut().and_then(|c| c.stdin.as_mut()) {
                let mut buf = Vec::with_capacity(w * h * 4);
                for px in img.pixels() {
                    let [r, g, b, _] = px.to_array();
                    buf.extend_from_slice(&[r, g, b, 255]);
                }
                if let Err(e) = stdin.write_all(&buf) {
                    s.error = Some(format!("ffmpeg stopped taking frames: {e}"));
                }
            }
            written.fetch_add(1, Ordering::Relaxed);
            c.request_repaint();
        });
        return;
    }
    let all_in = p.written.load(Ordering::Relaxed) >= p.asked;
    if !p.finished && (all_in || p.frame > p.total + 300) {
        p.finished = true;
        let mut s = p.sink.lock().unwrap();
        if let Some(mut ch) = s.child.take() {
            drop(ch.stdin.take());
            match ch.wait() {
                Ok(st) if st.success() => eprintln!("promo: {} frames written to {}", p.written.load(Ordering::Relaxed), s.out.display()),
                Ok(st) => eprintln!("promo: ffmpeg failed ({st})"),
                Err(e) => eprintln!("promo: ffmpeg failed: {e}"),
            }
        }
        if let Some(e) = &s.error {
            eprintln!("promo: {e}");
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
}

// ---------------------------------------------------------------------------- the films

fn tour() -> Vec<(f64, Act)> {
    use Act::*;
    vec![
        (0.0, Card(3.2, "Organiser", "Your photos and documents, tidy and private")),
        (3.4, Caption("Start in Settings: everything runs on your own computer")),
        (3.5, Point("Settings", 1.1)),
        (4.8, Click),
        (4.85, Do(|a, _, _| a.view = View::Settings)),
        (6.0, Caption("Pick the built-in AI: fast, balanced or most accurate")),
        (6.2, Point("dl:clip-vit-b16", 1.2)),
        (7.7, Click),
        (7.75, Do(|a, p, _| {
            a.model_dl = Some((p.fake(), Arc::new(Default::default())));
            a.model_dl_id = "clip-vit-b16".into();
            a.model_progress = (0, 598_532_764);
        })),
        (7.75, Over(3.6, |a, p, ctx, f| {
            a.model_progress.0 = (598_532_764.0 * ease(f) as f64) as u64;
            if f >= 1.0 {
                a.model_dl = None;
                p.have_models.insert("clip-vit-b16".into());
                a.lib.settings.ai_builtin = "clip-vit-b16".into();
                a.celebrate(ctx, 2.2, Scene::Done, "Balanced model ready", "Downloaded once, it now runs on this computer only");
            }
        })),
        (13.4, Caption("Choose which drive keeps thumbnails, phone copies and AI models")),
        (13.5, Point("Settings", 0.6)),
        (13.6, Over(1.4, |a, p, _, f| {
            if p.scroll_to.is_none() {
                let top = p.spots.get("storage-card").map(|r| r.top()).unwrap_or(700.0);
                p.scroll_to = Some((top - 140.0).max(0.0));
            }
            a.settings_scroll = Some(p.scroll_to.unwrap_or(0.0) * ease(f));
        })),
        (15.2, Point("drive:Samsung T7", 1.2)),
        (16.6, Click),
        (16.65, Do(|a, p, _| {
            a.storage_rx = Some(p.fake());
            a.storage_move = Some((p.work.clone(), PathBuf::from("/Volumes/Samsung T7/Organiser data")));
            a.storage_progress = (0, 5_265_000_000, String::new());
        })),
        (16.65, Over(3.4, |a, p, ctx, f| {
            let total = a.storage_progress.1;
            let n = (f * 1203.0) as usize;
            a.storage_progress = ((total as f64 * f as f64) as u64, total, format!("thumbs/{}.jpg", 1000 + n));
            if f >= 1.0 {
                a.storage_rx = None;
                a.storage_move = None;
                p.work = PathBuf::from("/Volumes/Samsung T7/Organiser data");
                a.celebrate(ctx, 2.4, Scene::Done, "Working data moved", "Now on Samsung T7");
            }
        })),
        (22.8, Caption("Add a folder: Organiser looks at every photo and document")),
        (22.9, Point("add-folder", 1.3)),
        (24.4, Click),
        (24.45, Do(|a, p, _| {
            a.settings_scroll = None;
            a.view = View::All;
            a.scan_rx = Some(p.fake());
            a.scan_done = 0;
            a.scan_total = 0;
            a.scan_current.clear();
        })),
        (24.45, Over(2.2, |a, p, _, f| a.scan_total = (p.stash.len() as f32 * ease(f)) as usize)),
        (26.0, Point("Suggestions", 1.6)),
        (26.7, Over(5.2, |a, p, _, f| {
            let n = p.stash.len();
            let k = ((n as f32 * f) as usize).min(n);
            a.scan_total = n;
            a.scan_done = k;
            a.scan_current = p.stash.get(k.min(n - 1)).map(|i| i.path.display().to_string()).unwrap_or_default();
            if a.lib.items.len() != k {
                a.lib.items = p.stash[..k].iter().cloned().map(|mut it| {
                    it.suggestion = None;
                    it
                }).collect();
                a.changed();
            }
        })),
        (31.95, Do(|a, p, ctx| {
            a.scan_rx = None;
            a.lib.items = p.stash.clone();
            a.lib.albums = p.stash_albums.clone();
            a.lib.last_scan = Some(crate::model::now());
            crate::rules::plan_refresh(&mut a.lib);
            a.changed();
            let n = a.lib.items.len();
            let review = a.lib.items.iter().filter(|i| i.needs_review()).count();
            let groups: BTreeSet<u64> = a.lib.items.iter().filter_map(|i| i.dup_group).collect();
            a.celebrate(ctx, 1.8, Scene::Sort, "Sorting your library", "Grouping duplicates, picking the best copies");
            a.celebrate(ctx, 2.6, Scene::Done, "Library ready", &format!("{n} files · {review} suggestions · {} duplicate groups", groups.len()));
        })),
        (32.6, Caption("Review what can go: duplicates, blurry and dark shots, old screenshots")),
        (33.4, Point("Suggestions", 0.7)),
        (34.4, Click),
        (34.45, Do(|a, _, _| a.view = View::Review)),
        (38.8, Caption("Albums and tags: Organiser links what exists and creates what is missing")),
        (39.0, Point("Smart suggestions|Smart albums", 1.1)),
        (40.4, Click),
        (40.45, Do(|a, _, _| a.view = View::Plan)),
        (42.0, Point("plan-apply", 1.0)),
        (43.4, Click),
        (43.45, Do(|a, _, ctx| a.apply_plan_now(ctx))),
        (47.6, NoCaption),
        (47.8, Card(3.6, "Organiser", "Local AI · Any drive · Nothing is deleted without your OK")),
    ]
}

fn phone_film() -> Vec<(f64, Act)> {
    use Act::*;
    vec![
        (0.0, Card(3.2, "Clean up your phone", "Preview on your computer, then sync")),
        (3.4, Caption("Connect your phone with a USB cable")),
        (3.5, Point("Phones & sync|Phone sync (waiting)", 1.2)),
        (5.0, Do(|a, _, ctx| {
            a.phones = vec![PhoneInfo { id: "sample-pixel".into(), name: PHONE.into(), iphone: false }];
            a.phone_sel = Some("sample-pixel".into());
            a.phone_folders = crate::phone::default_folders(false).into_iter().map(|(x, y, z)| (x.to_string(), y.to_string(), z)).collect();
            a.notify(ctx, format!("{PHONE} connected"), false);
        })),
        (6.4, Caption("Copy its photos for a preview. The phone itself is not changed")),
        (6.5, Point("phone-copy", 1.2)),
        (8.0, Click),
        (8.05, Do(|a, p, _| {
            a.phone_rx = Some(p.fake());
            a.phone_task = format!("Copying from {PHONE}…");
            a.phone_progress = (0, p.stash.len(), String::new());
        })),
        (8.05, Over(5.0, |a, p, ctx, f| {
            let n = p.stash.len();
            let k = ((n as f32 * f) as usize).min(n);
            let file = p.stash.get(k.min(n.saturating_sub(1))).and_then(|i| i.origin.as_ref()).map(|o| o.phone_path.clone()).unwrap_or_default();
            a.phone_progress = (k, n, file);
            let have = a.lib.items.iter().filter(|i| i.origin.is_some()).count();
            if have < k {
                a.lib.items.extend(p.stash[have..k].iter().cloned());
                a.changed();
            }
            if f >= 1.0 {
                a.phone_rx = None;
                a.celebrate(ctx, 2.0, Scene::Done, &format!("Copied {n} photos from {PHONE}"), "Only new files are copied");
            }
        })),
        (15.2, Caption("The built-in AI looks at every photo and tags it")),
        (15.25, Do(|a, p, _| {
            a.ai_batch = p.stash.len();
            a.ai_pending = p.stash.len();
            a.ai_words = ["beach", "sunset", "friends", "pets", "food", "screenshot", "city"].iter().map(|s| s.to_string()).collect();
        })),
        (15.25, Over(4.4, |a, p, ctx, f| {
            let n = p.stash.len();
            let left = n - ((n as f32 * f) as usize).min(n);
            if left != a.ai_pending {
                let by = a.ai_label();
                let done: Vec<u64> = p.stash.iter().take(n - left).map(|i| i.id).collect();
                for it in a.lib.items.iter_mut().filter(|i| done.contains(&i.id)) {
                    it.ai_by = Some(by.clone());
                }
                a.ai_pending = left;
                if left == 0 {
                    let label = a.ai_label();
                    a.celebrate(ctx, 2.2, Scene::Done, "AI is done", &format!("Looked at {n} photos with {}", label.trim_start_matches("AI: ")));
                    a.changed();
                }
            }
        })),
        (22.0, Caption("Review the clean-up on your computer: you decide what goes")),
        (22.1, Point("Suggestions", 1.1)),
        (23.5, Click),
        (23.55, Do(|a, _, _| {
            a.view = View::Review;
            a.search = PHONE.into();
        })),
        (25.0, Point("review-trash", 1.2)),
        (26.6, Click),
        (26.65, Do(|a, _, ctx| {
            let mut n = 0;
            for it in a.lib.items.iter_mut().filter(|i| i.origin.is_some() && i.kind == Kind::Photo && i.needs_review() && matches!(i.suggestion.as_ref().map(|s| &s.action), Some(Action::Trash))) {
                it.phone_delete = true;
                it.suggestion = None;
                n += 1;
            }
            a.changed();
            a.celebrate(ctx, 1.4, Scene::Sort, &format!("Marking {n} photos"), "Nothing is deleted yet");
            a.celebrate(ctx, 2.0, Scene::Done, "Ready to sync", &format!("{n} photos will be removed from {PHONE}"));
        })),
        (30.4, Caption("Press Sync: only what you agreed to is deleted on the phone")),
        (30.5, Point("Phone sync (waiting)|Phones & sync", 1.1)),
        (31.8, Click),
        (31.85, Do(|a, _, _| {
            a.view = View::Phones;
            a.search.clear();
        })),
        (33.0, Point("phone-sync", 1.1)),
        (34.4, Click),
        (34.45, Do(|a, p, _| {
            let n = a.lib.items.iter().filter(|i| i.phone_delete).count();
            a.phone_rx = Some(p.fake());
            a.phone_task = format!("Deleting on {PHONE}…");
            a.phone_progress = (0, n, String::new());
        })),
        (34.45, Over(3.4, |a, _, ctx, f| {
            let n = a.phone_progress.1;
            let k = ((n as f32 * f) as usize).min(n);
            let names: Vec<String> = a.lib.items.iter().filter(|i| i.phone_delete).filter_map(|i| i.origin.as_ref()).map(|o| o.phone_path.clone()).collect();
            a.phone_progress = (k, n, names.get(k.min(n.saturating_sub(1))).cloned().unwrap_or_default());
            if f >= 1.0 {
                let freed: u64 = a.lib.items.iter().filter(|i| i.phone_delete).map(|i| i.size).sum();
                for it in a.lib.items.iter_mut().filter(|i| i.phone_delete) {
                    it.phone_delete = false;
                }
                a.phone_rx = None;
                a.changed();
                a.celebrate(ctx, 2.8, Scene::Done, &format!("{PHONE} is tidy"), &format!("{n} files removed · {} freed · copies kept on this computer", crate::model::human_size(freed)));
            }
        })),
        (40.6, NoCaption),
        (40.8, Card(3.6, "Organiser", "Connect · Preview · Agree · Sync")),
    ]
}
