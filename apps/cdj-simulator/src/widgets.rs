//! Hardware-style controls drawn with the egui painter: rotary knobs, channel
//! faders, circular transport buttons, jog wheels and waveform strips.
//!
//! Everything here is mouse-driven - knobs and faders respond to vertical drag,
//! buttons to clicks - so the panel behaves like the real front panel rather
//! than a form.

use eframe::egui;

pub const CHASSIS: egui::Color32 = egui::Color32::from_rgb(13, 14, 16);
pub const PANEL: egui::Color32 = egui::Color32::from_rgb(23, 25, 29);
pub const PANEL_HI: egui::Color32 = egui::Color32::from_rgb(31, 34, 39);
pub const SCREEN: egui::Color32 = egui::Color32::from_rgb(9, 10, 12);
pub const EDGE: egui::Color32 = egui::Color32::from_rgb(46, 50, 58);
pub const TEXT: egui::Color32 = egui::Color32::from_rgb(226, 232, 240);
pub const DIM: egui::Color32 = egui::Color32::from_rgb(122, 130, 143);
pub const CYAN: egui::Color32 = egui::Color32::from_rgb(56, 189, 214);
pub const GREEN: egui::Color32 = egui::Color32::from_rgb(74, 201, 126);
pub const AMBER: egui::Color32 = egui::Color32::from_rgb(232, 168, 58);
pub const RED: egui::Color32 = egui::Color32::from_rgb(212, 82, 82);

/// Small uppercase caption used to label every physical control.
pub fn caption(ui: &mut egui::Ui, text: &str) {
    ui.label(egui::RichText::new(text).size(8.5).color(DIM));
}

/// Subtle inset bevel around a rect: a soft dark line along the top/left
/// (where an inset surface would fall into shadow) and a faint light line
/// along the bottom/right (where it catches light) - the same visual cue
/// real hardware panels use to read as physically recessed rather than flat
/// paint. Cheap (four line segments), used on every panel/screen/well in
/// this app instead of a single flat stroke.
pub fn inset_bevel(painter: &egui::Painter, rect: egui::Rect, radius: f32) {
    let shadow = egui::Stroke::new(1.0, egui::Color32::from_black_alpha(140));
    let light = egui::Stroke::new(1.0, egui::Color32::from_white_alpha(14));
    let r = rect.shrink(0.5);
    painter.line_segment(
        [
            r.left_top() + egui::vec2(radius, 0.0),
            r.right_top() - egui::vec2(radius, 0.0),
        ],
        shadow,
    );
    painter.line_segment(
        [
            r.left_top() + egui::vec2(0.0, radius),
            r.left_bottom() - egui::vec2(0.0, radius),
        ],
        shadow,
    );
    painter.line_segment(
        [
            r.left_bottom() + egui::vec2(radius, 0.0),
            r.right_bottom() - egui::vec2(radius, 0.0),
        ],
        light,
    );
    painter.line_segment(
        [
            r.right_top() + egui::vec2(0.0, radius),
            r.right_bottom() - egui::vec2(0.0, radius),
        ],
        light,
    );
}

/// Soft drop shadow cast by a raised control (knob, button, fader cap) onto
/// the panel behind it - a few offset, low-alpha circles standing in for a
/// blurred shadow, since egui has no native blur.
pub fn drop_shadow_circle(painter: &egui::Painter, center: egui::Pos2, radius: f32) {
    for i in 0..3 {
        let a = (18 - i * 6) as u8;
        painter.circle_filled(
            center + egui::vec2(0.0, 1.0 + i as f32),
            radius + i as f32 * 0.6,
            egui::Color32::from_black_alpha(a),
        );
    }
}

/// Rotary knob. Drag up/down to turn. Returns true when the value changed.
pub fn knob(
    ui: &mut egui::Ui,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    size: f32,
    label: &str,
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(size, size + 11.0), egui::Sense::drag());
    let knob_rect =
        egui::Rect::from_center_size(rect.center() - egui::vec2(0.0, 5.5), egui::vec2(size, size));
    let c = knob_rect.center();
    let r = size * 0.5;

    let mut changed = false;
    if resp.dragged() {
        let span = range.end() - range.start();
        // Full travel over ~140px of drag; shift-drag for fine adjustment.
        let scale = if ui.input(|i| i.modifiers.shift) {
            0.25
        } else {
            1.0
        };
        *value = (*value - resp.drag_delta().y / 140.0 * span * scale)
            .clamp(*range.start(), *range.end());
        changed = true;
    }

    let t = ((*value - range.start()) / (range.end() - range.start())).clamp(0.0, 1.0);
    let p = ui.painter();

    drop_shadow_circle(p, c, r);
    p.circle_filled(c, r, egui::Color32::from_rgb(38, 41, 47));
    // Faint off-centre highlight, standing in for a specular hit on a domed
    // cap - the single biggest thing that read as "flat paint" rather than
    // a moulded knob.
    p.circle_filled(
        c - egui::vec2(r * 0.28, r * 0.32),
        r * 0.32,
        egui::Color32::from_white_alpha(10),
    );
    p.circle_stroke(c, r, egui::Stroke::new(1.0, EDGE));
    p.circle_filled(c, r * 0.68, egui::Color32::from_rgb(26, 28, 33));

    // Indicator arc spans 270 degrees, gap at the bottom.
    let start = std::f32::consts::PI * 0.75;
    let sweep = std::f32::consts::PI * 1.5;
    let steps = 26;
    for i in 0..steps {
        let f0 = i as f32 / steps as f32;
        let a = start + sweep * f0;
        let lit = f0 <= t;
        let pos = c + egui::vec2(a.cos(), a.sin()) * (r * 0.86);
        p.circle_filled(
            pos,
            1.1,
            if lit {
                CYAN
            } else {
                egui::Color32::from_rgb(52, 56, 64)
            },
        );
    }

    // Pointer line.
    let a = start + sweep * t;
    p.line_segment(
        [
            c + egui::vec2(a.cos(), a.sin()) * (r * 0.22),
            c + egui::vec2(a.cos(), a.sin()) * (r * 0.62),
        ],
        egui::Stroke::new(2.0, TEXT),
    );

    p.text(
        egui::pos2(rect.center().x, rect.max.y - 4.0),
        egui::Align2::CENTER_CENTER,
        label,
        egui::FontId::proportional(8.5),
        DIM,
    );
    changed
}

/// Vertical channel fader. Drag the cap up/down.
pub fn fader(ui: &mut egui::Ui, value: &mut f32, w: f32, h: f32) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, h), egui::Sense::drag());
    let mut changed = false;
    if resp.dragged() {
        *value = (*value - resp.drag_delta().y / (h - 18.0)).clamp(0.0, 1.0);
        changed = true;
    }

    let p = ui.painter();
    let cx = rect.center().x;

    // Slot.
    let slot = egui::Rect::from_center_size(egui::pos2(cx, rect.center().y), egui::vec2(5.0, h));
    p.rect_filled(slot, 2.0, egui::Color32::from_rgb(12, 13, 15));
    p.rect_stroke(slot, 2.0, egui::Stroke::new(1.0, EDGE));

    // Scale ticks.
    for i in 0..=10 {
        let y = rect.max.y - 9.0 - (h - 18.0) * (i as f32 / 10.0);
        let len = if i % 5 == 0 { 5.0 } else { 3.0 };
        p.line_segment(
            [
                egui::pos2(cx - w * 0.5, y),
                egui::pos2(cx - w * 0.5 + len, y),
            ],
            egui::Stroke::new(1.0, egui::Color32::from_rgb(58, 62, 70)),
        );
    }

    // Cap.
    let y = rect.max.y - 9.0 - (h - 18.0) * *value;
    let cap = egui::Rect::from_center_size(egui::pos2(cx, y), egui::vec2(w * 0.82, 16.0));
    p.rect_filled(
        egui::Rect::from_center_size(cap.center() + egui::vec2(0.0, 1.5), cap.size()),
        2.0,
        egui::Color32::from_black_alpha(90),
    );
    p.rect_filled(cap, 2.0, egui::Color32::from_rgb(58, 63, 72));
    p.rect_stroke(
        cap,
        2.0,
        egui::Stroke::new(1.0, egui::Color32::from_rgb(84, 90, 102)),
    );
    p.line_segment(
        [
            egui::pos2(cap.min.x + 2.0, y),
            egui::pos2(cap.max.x - 2.0, y),
        ],
        egui::Stroke::new(1.0, egui::Color32::from_rgb(150, 158, 172)),
    );
    changed
}

/// Horizontal crossfader.
pub fn crossfader(ui: &mut egui::Ui, value: &mut f32, w: f32) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 26.0), egui::Sense::drag());
    let mut changed = false;
    if resp.dragged() {
        *value = (*value + resp.drag_delta().x / (w - 26.0)).clamp(0.0, 1.0);
        changed = true;
    }
    let p = ui.painter();
    let cy = rect.center().y;
    let slot = egui::Rect::from_center_size(egui::pos2(rect.center().x, cy), egui::vec2(w, 5.0));
    p.rect_filled(slot, 2.0, egui::Color32::from_rgb(12, 13, 15));
    p.rect_stroke(slot, 2.0, egui::Stroke::new(1.0, EDGE));

    let x = rect.min.x + 13.0 + (w - 26.0) * *value;
    let cap = egui::Rect::from_center_size(egui::pos2(x, cy), egui::vec2(16.0, 22.0));
    p.rect_filled(cap, 2.0, egui::Color32::from_rgb(58, 63, 72));
    p.rect_stroke(
        cap,
        2.0,
        egui::Stroke::new(1.0, egui::Color32::from_rgb(84, 90, 102)),
    );
    changed
}

/// Circular transport button (PLAY / CUE).
pub fn transport_button(
    ui: &mut egui::Ui,
    size: f32,
    colour: egui::Color32,
    lit: bool,
    glyph: Glyph,
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::click());
    let c = rect.center();
    let r = size * 0.5;
    let p = ui.painter();

    let body = if lit {
        colour.linear_multiply(0.35)
    } else if resp.hovered() {
        egui::Color32::from_rgb(42, 46, 53)
    } else {
        egui::Color32::from_rgb(31, 34, 40)
    };
    drop_shadow_circle(p, c, r);
    p.circle_filled(c, r, body);
    p.circle_filled(
        c - egui::vec2(r * 0.25, r * 0.3),
        r * 0.4,
        egui::Color32::from_white_alpha(8),
    );
    p.circle_stroke(
        c,
        r,
        egui::Stroke::new(2.0, if lit { colour } else { EDGE }),
    );

    let ink = if lit { colour } else { DIM };
    match glyph {
        Glyph::Play => {
            // Play/pause pair, as on the real transport button.
            let s = r * 0.34;
            p.add(egui::Shape::convex_polygon(
                vec![
                    c + egui::vec2(-s * 1.25, -s),
                    c + egui::vec2(-s * 1.25, s),
                    c + egui::vec2(-s * 0.15, 0.0),
                ],
                ink,
                egui::Stroke::NONE,
            ));
            p.rect_filled(
                egui::Rect::from_min_size(
                    c + egui::vec2(s * 0.35, -s),
                    egui::vec2(s * 0.4, s * 2.0),
                ),
                0.0,
                ink,
            );
            p.rect_filled(
                egui::Rect::from_min_size(
                    c + egui::vec2(s * 0.95, -s),
                    egui::vec2(s * 0.4, s * 2.0),
                ),
                0.0,
                ink,
            );
        }
        Glyph::Cue => {
            p.text(
                c,
                egui::Align2::CENTER_CENTER,
                "CUE",
                egui::FontId::proportional(size * 0.26),
                ink,
            );
        }
    }
    resp.clicked()
}

pub enum Glyph {
    Play,
    Cue,
}

/// Small rectangular panel button with an optional lit state.
pub fn pad(ui: &mut egui::Ui, text: &str, lit: bool, w: f32) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 16.0), egui::Sense::click());
    let p = ui.painter();
    let bg = if lit {
        AMBER.linear_multiply(0.30)
    } else if resp.hovered() {
        PANEL_HI
    } else {
        egui::Color32::from_rgb(28, 30, 36)
    };
    p.rect_filled(rect, 2.0, bg);
    p.rect_stroke(
        rect,
        2.0,
        egui::Stroke::new(1.0, if lit { AMBER } else { EDGE }),
    );
    p.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        text,
        egui::FontId::proportional(8.5),
        if lit { AMBER } else { DIM },
    );
    resp.clicked()
}

/// Zoomed, scrolling waveform - the audio around the current position scrolls
/// past a fixed centre playhead line, the way a real CDJ's detail waveform
/// works (as opposed to a static full-track overview with a moving cursor).
/// `peaks` are 0..1 amplitudes spanning the whole track; `position`/`duration`
/// pick which slice is currently visible.
pub fn waveform(
    ui: &mut egui::Ui,
    w: f32,
    h: f32,
    peaks: &[f32],
    position: f64,
    duration: f64,
    bpm: f64,
) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, h), egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 2.0, SCREEN);

    if peaks.is_empty() || duration <= 0.0 {
        p.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "NO TRACK LOADED",
            egui::FontId::proportional(9.0),
            egui::Color32::from_rgb(58, 62, 70),
        );
        return;
    }

    // Total time span visible across the strip's width - narrower window here
    // reads as more "zoomed in", matching a CDJ's detail waveform rather than
    // the track-length overview.
    const WINDOW_SECONDS: f64 = 6.0;
    let mid = rect.center().y;
    let n = rect.width().max(1.0) as usize;
    let seconds_per_pixel = WINDOW_SECONDS / rect.width().max(1.0) as f64;
    let t0 = position - WINDOW_SECONDS / 2.0;
    let t1 = position + WINDOW_SECONDS / 2.0;

    // rekordbox-style phase palette: each bar's four beats cycle
    // red -> amber -> green -> blue, so you can tell at a glance where in the
    // bar the playhead sits, exactly like the coloured waveform on a CDJ.
    const PHASE_COLORS: [egui::Color32; 4] = [
        egui::Color32::from_rgb(255, 90, 95),  // downbeat
        egui::Color32::from_rgb(255, 184, 77), // beat 2
        egui::Color32::from_rgb(74, 222, 128), // beat 3
        egui::Color32::from_rgb(77, 159, 255), // beat 4
    ];

    for i in 0..n {
        let x = rect.min.x + i as f32;
        let t = t0 + i as f64 * seconds_per_pixel;
        if t < 0.0 || t > duration {
            continue; // before the start or past the end of the track
        }
        let idx = ((t / duration) * peaks.len() as f64) as usize;
        let idx = idx.min(peaks.len() - 1);
        let a = peaks[idx].clamp(0.0, 1.0);
        let half = (a * (h * 0.46)).max(0.5);

        // With a tempo, colour each column by beat-within-bar; the played side
        // is dimmed so elapsed vs upcoming still reads. Without a tempo, fall
        // back to the old blue/violet split.
        let played = t <= position;
        let col = if bpm > 0.0 {
            let phase = ((t * bpm / 60.0).floor() as i64).rem_euclid(4) as usize;
            let base = PHASE_COLORS[phase];
            if played {
                base.gamma_multiply(0.6)
            } else {
                base
            }
        } else if played {
            egui::Color32::from_rgb(70, 132, 190)
        } else {
            egui::Color32::from_rgb(126, 104, 200)
        };
        p.line_segment(
            [egui::pos2(x, mid - half), egui::pos2(x, mid + half)],
            egui::Stroke::new(1.0, col),
        );
    }

    // Beat grid - one tick per beat, brighter at each bar boundary, aligned to
    // the same tempo the colours are computed from.
    if bpm > 0.0 {
        let sec_per_beat = 60.0 / bpm;
        let b0 = (t0 / sec_per_beat).floor() as i64;
        let b1 = (t1 / sec_per_beat).ceil() as i64;
        for b in b0..=b1 {
            let tb = b as f64 * sec_per_beat;
            if tb < 0.0 || tb > duration {
                continue;
            }
            let x = rect.min.x + (((tb - t0) / WINDOW_SECONDS) as f32) * rect.width();
            let x = x.round() + 0.5;
            let is_bar = b.rem_euclid(4) == 0;
            p.line_segment(
                [egui::pos2(x, rect.min.y), egui::pos2(x, rect.max.y)],
                egui::Stroke::new(
                    1.0,
                    if is_bar {
                        egui::Color32::from_white_alpha(42)
                    } else {
                        egui::Color32::from_white_alpha(15)
                    },
                ),
            );
        }
    }

    // Fixed centre playhead - the waveform scrolls underneath this, it never moves.
    let cx = rect.center().x;
    p.line_segment(
        [egui::pos2(cx, rect.min.y), egui::pos2(cx, rect.max.y)],
        egui::Stroke::new(1.5, egui::Color32::WHITE),
    );
}

/// Status chip used in the top bar: a coloured dot plus label.
pub fn status_chip(ui: &mut egui::Ui, label: &str, value: &str, colour: egui::Color32) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(label).size(9.5).color(DIM));
        let (r, _) = ui.allocate_exact_size(egui::vec2(7.0, 7.0), egui::Sense::hover());
        ui.painter().circle_filled(r.center(), 3.5, colour);
        ui.label(egui::RichText::new(value).size(9.5).color(colour).strong());
    });
}
