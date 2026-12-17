//! Small animations that show what the app is busy with: scanning, sorting,
//! the AI looking at photos, phone transfers, downloads and moving data.
//! Everything is drawn with shapes, so it needs no image files.

use crate::theme::{ACCENT, CARD, DANGER, MOVE, MUTED, OK, TEXT};
use eframe::egui::{self, pos2, vec2, Color32, FontId, Painter, Pos2, Rect, Sense, Shape, Stroke, StrokeKind};
use std::f32::consts::TAU;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Scene {
    /// Looking through files.
    Search,
    /// Files flying into folders.
    Sort,
    /// The AI looking at a photo, tags popping out.
    Ai,
    /// Photos travelling from the phone to the computer.
    PhoneIn,
    /// Deleting on the phone.
    PhoneOut,
    Download,
    /// Working data moving to another drive.
    Move,
    /// Finished: a check mark.
    Done,
}

#[derive(Clone, Debug)]
pub struct Activity {
    pub id: &'static str,
    pub scene: Scene,
    pub title: String,
    pub detail: String,
    /// None: still working out how much there is.
    pub progress: Option<f32>,
    pub color: Color32,
    /// Show a Stop button.
    pub can_stop: bool,
    /// Seconds since this started (drives the Done animation).
    pub age: f32,
}

fn hash(k: i64) -> u32 {
    let mut x = (k as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    x ^= x >> 29;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    (x >> 32) as u32
}

fn hue(k: i64) -> Color32 {
    let h = (hash(k) % 1000) as f32 / 1000.0;
    egui::ecolor::Hsva::new(h, 0.45, 0.85, 1.0).into()
}

fn smooth(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

fn bezier(a: Pos2, c: Pos2, b: Pos2, t: f32) -> Pos2 {
    let u = 1.0 - t;
    pos2(u * u * a.x + 2.0 * u * t * c.x + t * t * b.x, u * u * a.y + 2.0 * u * t * c.y + t * t * b.y)
}

fn fade(c: Color32, a: f32) -> Color32 {
    c.gamma_multiply(a.clamp(0.0, 1.0))
}

/// A rotating arc, the classic "busy" sign.
pub fn spinner(p: &Painter, c: Pos2, r: f32, t: f32, col: Color32) {
    p.circle_stroke(c, r, Stroke::new(2.5, fade(col, 0.18)));
    let start = t * 5.0;
    let sweep = 1.4 + 0.9 * (t * 2.2).sin();
    let pts: Vec<Pos2> = (0..=24).map(|i| {
        let a = start + sweep * i as f32 / 24.0;
        c + vec2(a.cos(), a.sin()) * r
    }).collect();
    p.add(Shape::line(pts, Stroke::new(2.5, col)));
}

fn mini_photo(p: &Painter, r: Rect, k: i64, a: f32) {
    p.rect_filled(r, 3.0, fade(hue(k), a));
    let base = r.bottom();
    let m = vec![pos2(r.left(), base), pos2(r.left() + r.width() * 0.4, r.top() + r.height() * 0.45), pos2(r.right(), base)];
    p.add(Shape::convex_polygon(m, fade(Color32::from_black_alpha(90), a), Stroke::NONE));
    p.circle_filled(r.right_top() + vec2(-r.width() * 0.25, r.height() * 0.28), r.width() * 0.1, fade(Color32::WHITE, a * 0.8));
}

fn folder(p: &Painter, c: Pos2, w: f32, col: Color32, bump: f32) {
    let s = 1.0 + 0.18 * bump;
    let w = w * s;
    let h = w * 0.72;
    let body = Rect::from_center_size(c, vec2(w, h));
    let tab = Rect::from_min_size(body.left_top() + vec2(0.0, -h * 0.18), vec2(w * 0.42, h * 0.3));
    p.rect_filled(tab, 3.0, fade(col, 0.75));
    p.rect_filled(body, 4.0, col);
    p.rect_filled(Rect::from_min_max(body.left_top() + vec2(0.0, h * 0.22), body.right_bottom()), 4.0, fade(Color32::WHITE, 0.12));
}

fn pill(p: &Painter, c: Pos2, text: &str, col: Color32, a: f32) {
    let g = p.layout_no_wrap(text.to_string(), FontId::proportional(11.0), fade(TEXT, a));
    let r = Rect::from_center_size(c, g.size() + vec2(12.0, 5.0));
    p.rect_filled(r, 9.0, fade(col, a * 0.85));
    p.galley(r.min + vec2(6.0, 2.5), g, TEXT);
}

/// Draw one scene into `rect`. `t` is the time in seconds; `words` are recent AI tags.
pub fn scene(p: &Painter, rect: Rect, t: f32, scene: Scene, col: Color32, words: &[String]) {
    let p = p.with_clip_rect(rect);
    let (w, h) = (rect.width(), rect.height());
    let c = rect.center();
    match scene {
        Scene::Search => {
            let cols = 7;
            let rows = 2;
            let gap = 8.0;
            let tw = ((w - 40.0) / cols as f32 - gap).min((h - 20.0) / rows as f32 - gap);
            let grid_w = cols as f32 * (tw + gap) - gap;
            let origin = pos2(c.x - grid_w / 2.0, c.y - (rows as f32 * (tw + gap) - gap) / 2.0);
            let period = 2.6;
            let cycle = (t / period).floor() as i64;
            let ph = (t % period) / period;
            let bx = origin.x - 20.0 + ph * (grid_w + 40.0);
            for row in 0..rows {
                for col_i in 0..cols {
                    let k = cycle * 31 + (row * cols + col_i) as i64;
                    let r = Rect::from_min_size(origin + vec2(col_i as f32 * (tw + gap), row as f32 * (tw + gap)), vec2(tw, tw));
                    let passed = bx - r.center().x;
                    p.rect_filled(r, 4.0, CARD);
                    mini_photo(&p, r.shrink(3.0), k, 0.55);
                    if passed > 0.0 {
                        let glow = (-passed / 60.0).exp();
                        p.rect_stroke(r, 4.0, Stroke::new(1.5, fade(col, 0.3 + glow)), StrokeKind::Outside);
                        // some files get a little mark: "this one has a suggestion"
                        let mark = match hash(k) % 5 {
                            0 => Some(DANGER),
                            1 => Some(MOVE),
                            _ => None,
                        };
                        if let Some(m) = mark {
                            p.circle_filled(r.right_top() + vec2(-3.0, 3.0), 4.0 * smooth(passed / 30.0), m);
                        }
                    }
                }
            }
            // the scanning beam
            let beam = Rect::from_center_size(pos2(bx, c.y), vec2(2.0, h - 12.0));
            p.rect_filled(beam.expand2(vec2(10.0, 0.0)), 6.0, fade(col, 0.10));
            p.rect_filled(beam, 1.0, fade(col, 0.9));
            let mc = pos2(bx, c.y - h * 0.18 + (t * 3.0).sin() * 4.0);
            p.circle_filled(mc, 12.0, fade(Color32::from_rgb(20, 21, 27), 0.85));
            p.circle_stroke(mc, 12.0, Stroke::new(2.5, TEXT));
            p.line_segment([mc + vec2(8.5, 8.5), mc + vec2(17.0, 17.0)], Stroke::new(4.0, TEXT));
        }
        Scene::Sort => {
            let targets = [(0.56, ACCENT, "Photos"), (0.73, MOVE, "Documents"), (0.90, DANGER, "Trash")];
            let pile = pos2(rect.left() + w * 0.13, c.y + 4.0);
            for i in 0..3 {
                let r = Rect::from_center_size(pile + vec2(i as f32 * 3.0, -(i as f32) * 3.0), vec2(26.0, 32.0));
                p.rect_filled(r, 4.0, CARD);
                mini_photo(&p, r.shrink(3.0), 900 + i, 0.8);
            }
            let spawn = 0.38;
            let fly = 1.05;
            let n = (t / spawn).floor() as i64;
            let mut bumps = [0.0f32; 3];
            for k in (n - 4)..=n {
                let age = t - k as f32 * spawn;
                let ti = (hash(k) % 3) as usize;
                let end = pos2(rect.left() + w * targets[ti].0 as f32, rect.bottom() - 34.0);
                if (0.0..fly).contains(&age) {
                    let e = smooth(age / fly);
                    let ctrl = pos2((pile.x + end.x) / 2.0, rect.top() + 4.0);
                    let at = bezier(pile, ctrl, end, e);
                    let s = 1.0 - 0.45 * e;
                    let r = Rect::from_center_size(at, vec2(22.0, 27.0) * s);
                    p.rect_filled(r, 3.0, CARD);
                    mini_photo(&p, r.shrink(2.0), k, 1.0);
                } else if (fly..fly + 0.25).contains(&age) {
                    bumps[ti] = bumps[ti].max(1.0 - (age - fly) / 0.25);
                }
            }
            for (i, (x, tc, label)) in targets.iter().enumerate() {
                let fc = pos2(rect.left() + w * *x as f32, rect.bottom() - 30.0);
                folder(&p, fc, 34.0, *tc, bumps[i]);
                p.text(fc + vec2(0.0, 18.0), egui::Align2::CENTER_TOP, *label, FontId::proportional(10.5), MUTED);
            }
        }
        Scene::Ai => {
            for i in 0..3 {
                let ph = ((t / 1.8) + i as f32 / 3.0) % 1.0;
                p.circle_stroke(c, 16.0 + ph * 42.0, Stroke::new(2.0, fade(col, (1.0 - ph) * 0.6)));
            }
            p.circle_filled(c, 18.0, fade(col, 0.28));
            let photo = Rect::from_center_size(c, vec2(20.0, 20.0));
            mini_photo(&p, photo, 7, 1.0);
            // a sparkle turning around the photo
            let a = t * 2.0;
            let sc = c + vec2(a.cos(), a.sin()) * 22.0;
            for k in 0..4 {
                let ang = k as f32 * TAU / 4.0 + t;
                p.line_segment([sc, sc + vec2(ang.cos(), ang.sin()) * 5.0], Stroke::new(2.0, Color32::WHITE));
            }
            let defaults = ["beach", "people", "food", "receipt", "pets", "city", "sunset", "document"];
            let spawn = 0.65;
            let life = 2.2;
            let n = (t / spawn).floor() as i64;
            for k in (n - 4)..=n {
                let age = t - k as f32 * spawn;
                if !(0.0..life).contains(&age) {
                    continue;
                }
                let word = if words.is_empty() { defaults[(k.rem_euclid(defaults.len() as i64)) as usize].to_string() } else { words[(k.rem_euclid(words.len() as i64)) as usize].clone() };
                let side = if k % 2 == 0 { 1.0 } else { -1.0 };
                let spread = ((hash(k) % 100) as f32 / 100.0) * 0.8 - 0.4;
                let dir = vec2(side, spread).normalized();
                let at = c + dir * (40.0 + age * 34.0) + vec2(0.0, -age * 8.0);
                let alpha = smooth(age / 0.3) * (1.0 - smooth((age - life + 0.6) / 0.6));
                pill(&p, at, &word, ACCENT, alpha);
            }
        }
        Scene::PhoneIn | Scene::PhoneOut => {
            let out = scene == Scene::PhoneOut;
            let ph = Rect::from_center_size(pos2(rect.left() + w * 0.18, c.y), vec2(30.0, 54.0));
            p.rect_stroke(ph, 6.0, Stroke::new(2.5, TEXT), StrokeKind::Inside);
            p.line_segment([ph.center_bottom() + vec2(-5.0, -5.0), ph.center_bottom() + vec2(5.0, -5.0)], Stroke::new(2.0, TEXT));
            let scr = Rect::from_center_size(pos2(rect.right() - w * 0.2, c.y - 6.0), vec2(62.0, 40.0));
            p.rect_stroke(scr, 4.0, Stroke::new(2.5, TEXT), StrokeKind::Inside);
            p.line_segment([scr.left_bottom() + vec2(-10.0, 8.0), scr.right_bottom() + vec2(10.0, 8.0)], Stroke::new(3.0, TEXT));
            let (a, b) = if out { (scr.center(), ph.center()) } else { (ph.center(), scr.center()) };
            let ctrl = pos2((a.x + b.x) / 2.0, rect.top() + 8.0);
            let dots: Vec<Pos2> = (0..=30).map(|i| bezier(a, ctrl, b, i as f32 / 30.0)).collect();
            for d in dots.iter().step_by(2) {
                p.circle_filled(*d, 1.2, fade(MUTED, 0.5));
            }
            let spawn = 0.32;
            let fly = 1.2;
            let n = (t / spawn).floor() as i64;
            for k in (n - 4)..=n {
                let age = t - k as f32 * spawn;
                if !(0.0..fly).contains(&age) {
                    continue;
                }
                let e = smooth(age / fly);
                let at = bezier(a, ctrl, b, e);
                let r = Rect::from_center_size(at, vec2(16.0, 16.0) * (0.7 + 0.3 * (e * std::f32::consts::PI).sin()));
                if out {
                    let alpha = 1.0 - smooth((e - 0.75) / 0.25);
                    p.rect_filled(r, 3.0, fade(DANGER, alpha));
                    p.line_segment([r.left_top() + vec2(4.0, 4.0), r.right_bottom() - vec2(4.0, 4.0)], Stroke::new(1.8, fade(Color32::WHITE, alpha)));
                    p.line_segment([r.right_top() + vec2(-4.0, 4.0), r.left_bottom() + vec2(4.0, -4.0)], Stroke::new(1.8, fade(Color32::WHITE, alpha)));
                } else {
                    mini_photo(&p, r, k, 1.0);
                }
            }
            if !out {
                // the screen fills with little thumbnails
                let k0 = (t / spawn).floor() as i64;
                for i in 0..6 {
                    let r = Rect::from_min_size(scr.min + vec2(5.0 + (i % 3) as f32 * 18.0, 5.0 + (i / 3) as f32 * 15.0), vec2(15.0, 12.0));
                    mini_photo(&p, r, k0 - 6 + i, 0.9);
                }
            }
        }
        Scene::Download => {
            let cc = pos2(c.x, rect.top() + 26.0);
            for (dx, dy, r) in [(-16.0, 4.0, 12.0), (0.0, -4.0, 16.0), (17.0, 5.0, 11.0)] {
                p.circle_filled(cc + vec2(dx, dy), r, fade(col, 0.85));
            }
            p.rect_filled(Rect::from_center_size(cc + vec2(0.0, 10.0), vec2(46.0, 12.0)), 6.0, fade(col, 0.85));
            for i in 0..3 {
                let ph = ((t * 1.3) + i as f32 / 3.0) % 1.0;
                let y = cc.y + 22.0 + ph * (h - 62.0);
                let a = 1.0 - ph;
                let s = 7.0;
                p.add(Shape::line(vec![pos2(c.x - s, y - s * 0.6), pos2(c.x, y), pos2(c.x + s, y - s * 0.6)], Stroke::new(3.0, fade(TEXT, a))));
            }
            let tray = rect.bottom() - 14.0;
            p.add(Shape::line(vec![pos2(c.x - 34.0, tray - 12.0), pos2(c.x - 34.0, tray), pos2(c.x + 34.0, tray), pos2(c.x + 34.0, tray - 12.0)], Stroke::new(3.0, TEXT)));
        }
        Scene::Move => {
            let drive = |x: f32, k: f32| {
                let r = Rect::from_center_size(pos2(x, c.y), vec2(58.0, 30.0));
                p.rect_filled(r, 6.0, CARD);
                p.rect_stroke(r, 6.0, Stroke::new(2.0, TEXT), StrokeKind::Inside);
                let blink = ((t * 6.0 + k).sin() > 0.0) as u8 as f32;
                p.circle_filled(r.right_center() - vec2(10.0, 0.0), 3.0, fade(OK, 0.3 + 0.7 * blink));
            };
            drive(rect.left() + w * 0.2, 0.0);
            drive(rect.right() - w * 0.2, 1.7);
            let a = pos2(rect.left() + w * 0.2 + 34.0, c.y);
            let b = pos2(rect.right() - w * 0.2 - 34.0, c.y);
            let n = (t / 0.25).floor() as i64;
            for k in (n - 5)..=n {
                let age = t - k as f32 * 0.25;
                if (0.0..1.2).contains(&age) {
                    let e = smooth(age / 1.2);
                    let at = a + (b - a) * e + vec2(0.0, -(e * std::f32::consts::PI).sin() * 14.0);
                    mini_photo(&p, Rect::from_center_size(at, vec2(13.0, 13.0)), k, 1.0);
                }
            }
        }
        Scene::Done => {
            let e = smooth(t / 0.45);
            let r = 24.0 + 3.0 * (1.0 - e) * (t * 12.0).sin().abs();
            p.circle_filled(c, r, fade(OK, 0.18 + 0.1 * e));
            let pts: Vec<Pos2> = (0..=32).map(|i| {
                let a = -TAU / 4.0 + TAU * e * i as f32 / 32.0;
                c + vec2(a.cos(), a.sin()) * r
            }).collect();
            p.add(Shape::line(pts, Stroke::new(3.0, OK)));
            let ck = smooth((t - 0.3) / 0.35);
            if ck > 0.0 {
                let a = c + vec2(-10.0, 0.0);
                let m = c + vec2(-3.0, 8.0);
                let b = c + vec2(11.0, -8.0);
                let first = ck.min(0.4) / 0.4;
                let mut line = vec![a, a + (m - a) * first];
                if ck > 0.4 {
                    line.push(m + (b - m) * ((ck - 0.4) / 0.6));
                }
                p.add(Shape::line(line, Stroke::new(4.0, OK)));
            }
            // a few confetti dots
            for k in 0..10 {
                let ang = (hash(k) % 628) as f32 / 100.0;
                let d = 30.0 + 40.0 * e;
                let at = c + vec2(ang.cos(), ang.sin()) * d;
                p.circle_filled(at, 2.5, fade(hue(k), 1.0 - smooth((t - 0.6) / 0.8)));
            }
        }
    }
}

/// A progress bar with a moving shine; without a value it shows a sliding block.
pub fn progress_bar(ui: &mut egui::Ui, frac: Option<f32>, t: f32, col: Color32, width: f32) {
    let (r, _) = ui.allocate_exact_size(vec2(width, 6.0), Sense::hover());
    let p = ui.painter_at(r);
    p.rect_filled(r, 3.0, CARD);
    match frac {
        Some(f) => {
            let fill = Rect::from_min_size(r.min, vec2(r.width() * f.clamp(0.0, 1.0), r.height()));
            p.rect_filled(fill, 3.0, col);
            let x = fill.left() + ((t * 0.7) % 1.4 - 0.2) * fill.width().max(40.0);
            let shine = Rect::from_min_max(pos2(x - 18.0, r.top()), pos2(x + 18.0, r.bottom())).intersect(fill);
            if shine.is_positive() {
                p.rect_filled(shine, 3.0, Color32::from_white_alpha(60));
            }
        }
        None => {
            let ph = (t * 0.8) % 1.0;
            let x = r.left() + smooth(ph) * (r.width() + 80.0) - 80.0;
            let block = Rect::from_min_max(pos2(x, r.top()), pos2(x + 80.0, r.bottom())).intersect(r);
            if block.is_positive() {
                p.rect_filled(block, 3.0, col);
            }
        }
    }
}

/// Grey placeholder with a sweeping shine while a thumbnail loads.
pub fn shimmer(p: &Painter, rect: Rect, t: f32) {
    let p = p.with_clip_rect(rect);
    let w = rect.width();
    let x = rect.left() + ((t * 0.9) % 1.6 - 0.3) * w;
    let band = 0.35 * w;
    let mut mesh = egui::Mesh::default();
    let clear = Color32::TRANSPARENT;
    let lit = Color32::from_white_alpha(18);
    for (i, (xx, c)) in [(x - band, clear), (x, lit), (x + band, clear)].into_iter().enumerate() {
        mesh.colored_vertex(pos2(xx, rect.top()), c);
        mesh.colored_vertex(pos2(xx, rect.bottom()), c);
        if i > 0 {
            let b = (i as u32) * 2;
            mesh.add_triangle(b - 2, b - 1, b);
            mesh.add_triangle(b - 1, b, b + 1);
        }
    }
    p.add(Shape::mesh(mesh));
}

/// The floating card in the corner listing what is going on.
/// Returns the id of an activity whose Stop button was pressed.
pub fn card(ctx: &egui::Context, acts: &[Activity], shown: f32, t: f32, words: &[String]) -> Option<&'static str> {
    let first = acts.first()?;
    let mut stop = None;
    egui::Area::new(egui::Id::unique("activity-card"))
        .anchor(egui::Align2::RIGHT_BOTTOM, vec2(-18.0, -38.0 + (1.0 - shown) * 30.0))
        .order(egui::Order::Foreground)
        .interactable(true)
        .show(ctx, |ui| {
            ui.set_opacity(shown);
            egui::Frame::new()
                .fill(Color32::from_rgb(30, 31, 39))
                .stroke(Stroke::new(1.0, Color32::from_rgb(56, 57, 70)))
                .corner_radius(14.0)
                .shadow(egui::epaint::Shadow { offset: [0, 8], blur: 24, spread: 0, color: Color32::from_black_alpha(150) })
                .inner_margin(egui::Margin::same(14))
                .show(ui, |ui| {
                    let width = 330.0;
                    ui.set_width(width);
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                        if first.scene == Scene::Done {
                            ui.painter().circle_filled(r.center(), 7.0, OK);
                        } else {
                            spinner(ui.painter(), r.center(), 7.0, t, first.color);
                        }
                        ui.label(egui::RichText::new(&first.title).strong());
                        if first.can_stop {
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.small_button("Stop").clicked() {
                                    stop = Some(first.id);
                                }
                            });
                        }
                    });
                    let (r, _) = ui.allocate_exact_size(vec2(width, 104.0), Sense::hover());
                    let st = if first.scene == Scene::Done { first.age } else { t };
                    scene(ui.painter(), r, st, first.scene, first.color, words);
                    if first.scene != Scene::Done {
                        progress_bar(ui, first.progress, t, first.color, width);
                    }
                    if first.scene == Scene::Done {
                        // A summary, not a file path: show all of it.
                        ui.add(egui::Label::new(egui::RichText::new(&first.detail).small().color(MUTED)).wrap());
                    } else {
                        ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(crate::app::truncate_mid(&first.detail, 48)).small().color(MUTED));
                        if let Some(f) = first.progress.filter(|_| first.scene != Scene::Done) {
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(egui::RichText::new(format!("{:.0}%", f * 100.0)).small().color(TEXT));
                            });
                        }
                        });
                    }
                    for a in acts.iter().skip(1) {
                        ui.separator();
                        ui.horizontal(|ui| {
                            let (r, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                            spinner(ui.painter(), r.center(), 5.0, t + 0.7, a.color);
                            ui.label(egui::RichText::new(&a.title).small());
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if a.can_stop && ui.small_button("Stop").clicked() {
                                    stop = Some(a.id);
                                }
                                if let Some(f) = a.progress {
                                    ui.label(egui::RichText::new(format!("{:.0}%", f * 100.0)).small().color(MUTED));
                                }
                            });
                        });
                        progress_bar(ui, a.progress, t + 0.4, a.color, width);
                    }
                });
        });
    stop
}
