#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

//! CDJ Simulator - emulates up to six Pioneer players and a mixer on the LAN so
//! OpenKontrol can be built and demonstrated without hardware.
//!
//! Layout mirrors a real booth: players either side of a centre mixer. Every
//! control is live - transport buttons, tempo, EQ, channel faders and the
//! crossfader all affect both the audio output and the packets sent on the wire.

mod broadcast;
mod deck;
mod eq;
mod net;
mod widgets;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use broadcast::run_broadcaster;
use deck::{CrossfaderAssign, Deck};
use eframe::egui;
use net::Link;
use widgets::*;

const MAX_DECKS: usize = 6;

fn main() -> eframe::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let mut lan = false;
    let mut autoplay = false;
    let mut silent = false;
    let mut track_paths = Vec::new();
    for arg in std::env::args_os().skip(1) {
        match arg.to_str() {
            Some("--lan") => lan = true,
            Some("--autoplay") => autoplay = true,
            Some("--silent") => silent = true,
            _ => track_paths.push(PathBuf::from(arg)),
        }
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1560.0, 900.0])
            .with_min_inner_size([1100.0, 700.0])
            .with_title("CDJ Simulator"),
        ..Default::default()
    };

    eframe::run_native(
        "CDJ Simulator",
        options,
        Box::new(move |cc| {
            apply_theme(&cc.egui_ctx);
            Box::new(App::new(track_paths, lan, autoplay, silent))
        }),
    )
}

fn apply_theme(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    let v = &mut style.visuals;
    v.dark_mode = true;
    v.panel_fill = CHASSIS;
    v.window_fill = CHASSIS;
    v.extreme_bg_color = SCREEN;
    v.faint_bg_color = PANEL;
    v.widgets.noninteractive.bg_fill = PANEL;
    v.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0, DIM);
    v.widgets.inactive.bg_fill = PANEL_HI;
    v.widgets.inactive.fg_stroke = egui::Stroke::new(1.0, TEXT);
    v.widgets.hovered.bg_fill = egui::Color32::from_rgb(44, 48, 56);
    v.widgets.active.bg_fill = egui::Color32::from_rgb(56, 61, 71);
    v.selection.bg_fill = egui::Color32::from_rgb(24, 78, 96);
    style.spacing.item_spacing = egui::vec2(6.0, 5.0);
    style.spacing.button_padding = egui::vec2(8.0, 4.0);
    ctx.set_style(style);
}

struct App {
    link_error: Option<String>,
    /// Shared with the background engine/broadcaster thread (see broadcast.rs).
    /// The UI locks it briefly to render and to apply control actions; the
    /// thread locks it to advance position/beats and to send packets. Because
    /// that thread is independent of the frame loop, a hidden/minimized window
    /// can no longer stall the packet stream.
    decks: Arc<Mutex<Vec<Deck>>>,
    broadcast_flag: Arc<AtomicBool>,
    _stream: Option<rodio::OutputStream>,
    handle: Option<rodio::OutputStreamHandle>,
    audio_enabled: bool,
    master: f32,
    crossfader: f32,
    broadcasting: bool,
    started: Instant,
}

impl App {
    fn new(track_paths: Vec<PathBuf>, lan: bool, autoplay: bool, silent: bool) -> Self {
        // Create the link here (on the main thread) purely so a failure can be
        // reported in the top bar; the socket itself then moves to the
        // engine thread, which owns all sending from now on.
        let (link, link_error) = match Link::new(lan) {
            Ok(l) => (Some(l), None),
            Err(e) => (None, Some(e.to_string())),
        };
        let decks = Arc::new(Mutex::new(vec![
            Deck::new(1),
            Deck::new(2),
            Deck::new(3),
            Deck::new(4),
        ]));
        if let Ok(mut d) = decks.lock() {
            for (deck, path) in d.iter_mut().zip(track_paths.into_iter().take(MAX_DECKS)) {
                deck.load(path);
            }
        }
        let broadcast_flag = Arc::new(AtomicBool::new(true));
        if let Some(l) = link {
            let d = decks.clone();
            let bf = broadcast_flag.clone();
            std::thread::spawn(move || run_broadcaster(l, d, bf));
        }

        let (stream, handle) = match rodio::OutputStream::try_default() {
            Ok((s, h)) => (Some(s), Some(h)),
            Err(_) => (None, None),
        };

        if autoplay {
            if let Ok(mut decks) = decks.lock() {
                for deck in decks.iter_mut() {
                    if deck.track.is_some() {
                        // Audio is optional here: a silent rehearsal still
                        // advances transport and packets exactly as usual.
                        deck.toggle_play(handle.as_ref(), 0.8, 0.5, !silent);
                    }
                }
            }
        }

        Self {
            link_error,
            decks,
            broadcast_flag,
            _stream: stream,
            handle,
            audio_enabled: !silent,
            master: 0.8,
            crossfader: 0.5,
            broadcasting: true,
            started: Instant::now(),
        }
    }

    fn next_free_player(&self) -> u8 {
        let Ok(decks) = self.decks.lock() else {
            return 1;
        };
        (1..=MAX_DECKS as u8)
            .find(|n| !decks.iter().any(|d| d.player == *n))
            .unwrap_or(1)
    }
}

fn fmt_time(secs: f64) -> String {
    let s = secs.max(0.0);
    format!(
        "{:02}:{:02}.{:03}",
        (s as u64) / 60,
        (s as u64) % 60,
        ((s.fract()) * 1000.0) as u64
    )
}

fn fmt_remain(secs: f64) -> String {
    let s = secs.max(0.0);
    format!(
        "-{:02}:{:02}.{:03}",
        (s as u64) / 60,
        (s as u64) % 60,
        ((s.fract()) * 1000.0) as u64
    )
}

/// Jog wheel with centre display, as on the CDJ front panel.
fn jog_wheel(ui: &mut egui::Ui, size: f32, d: &Deck) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    let c = rect.center();
    let r = size * 0.5 - 1.0;
    let p = ui.painter();

    p.circle_filled(c, r, egui::Color32::from_rgb(30, 32, 37));
    p.circle_stroke(
        c,
        r,
        egui::Stroke::new(1.5, egui::Color32::from_rgb(58, 62, 70)),
    );
    p.circle_filled(c, r * 0.90, egui::Color32::from_rgb(22, 24, 28));
    // Brushed-platter suggestion.
    for i in 0..48 {
        let a = i as f32 / 48.0 * std::f32::consts::TAU;
        p.line_segment(
            [
                c + egui::vec2(a.cos(), a.sin()) * (r * 0.62),
                c + egui::vec2(a.cos(), a.sin()) * (r * 0.88),
            ],
            egui::Stroke::new(1.0, egui::Color32::from_rgb(28, 30, 35)),
        );
    }
    p.circle_filled(c, r * 0.60, egui::Color32::from_rgb(14, 15, 18));
    p.circle_stroke(
        c,
        r * 0.60,
        egui::Stroke::new(1.0, egui::Color32::from_rgb(52, 56, 64)),
    );

    // Ring lights up per beat while playing; marker turns once per bar.
    let (_, _, phase) = d.beat_bar();
    let ring = if d.playing {
        let pulse = 1.0 - phase as f32;
        egui::Color32::from_rgb(
            (56.0 + 90.0 * pulse) as u8,
            (140.0 + 60.0 * pulse) as u8,
            (200.0) as u8,
        )
    } else {
        egui::Color32::from_rgb(46, 50, 58)
    };
    p.circle_stroke(c, r * 0.72, egui::Stroke::new(2.0, ring));

    let turn = (d.beats_elapsed / 4.0).fract() as f32;
    let a = turn * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
    p.line_segment(
        [
            c + egui::vec2(a.cos(), a.sin()) * (r * 0.62),
            c + egui::vec2(a.cos(), a.sin()) * (r * 0.86),
        ],
        egui::Stroke::new(3.0, if d.playing { GREEN } else { DIM }),
    );

    p.text(
        c - egui::vec2(0.0, size * 0.05),
        egui::Align2::CENTER_CENTER,
        format!("{:.1}", d.bpm),
        egui::FontId::proportional(size * 0.13),
        TEXT,
    );
    p.text(
        c + egui::vec2(0.0, size * 0.07),
        egui::Align2::CENTER_CENTER,
        &d.key,
        egui::FontId::proportional(size * 0.065),
        DIM,
    );
}

/// One CDJ player unit. Chassis proportions and control placement follow a
/// real CDJ front panel: display top, jog wheel dominating the centre, hot
/// cue pads and transport along the bottom edge.
fn player_unit(ui: &mut egui::Ui, d: &mut Deck, width: f32, ctx: &PanelCtx) -> DeckAction {
    let mut action = DeckAction::None;

    egui::Frame::none()
        .fill(CHASSIS)
        .stroke(egui::Stroke::new(1.0, EDGE))
        .rounding(6.0)
        .inner_margin(8.0)
        .show(ui, |ui| {
            ui.set_width(width);
            // CRITICAL: without an explicit vertical layout here, this Frame's
            // body inherits whatever direction its parent `ui.horizontal_top`
            // row is using, and every widget below gets placed left-to-right
            // across the whole window instead of stacking inside the panel.
            ui.vertical(|ui| {
                ui.set_width(width);

                // Header strip
                ui.horizontal(|ui| {
                    egui::Frame::none()
                        .fill(if d.online {
                            CYAN
                        } else {
                            egui::Color32::from_gray(50)
                        })
                        .rounding(2.0)
                        .inner_margin(egui::Margin::symmetric(5.0, 1.0))
                        .show(ui, |ui| {
                            ui.label(
                                egui::RichText::new(format!("PLAYER {}", d.player))
                                    .color(egui::Color32::BLACK)
                                    .strong()
                                    .size(9.5),
                            );
                        });
                    ui.label(egui::RichText::new(d.model.label()).size(8.5).color(DIM));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if pad(ui, "✕", false, 18.0) {
                            action = DeckAction::Remove;
                        }
                    });
                });

                ui.add_space(3.0);

                // ---- Track display screen -----------------------------------
                let screen_resp = egui::Frame::none()
                    .fill(SCREEN)
                    .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(38, 42, 50)))
                    .rounding(3.0)
                    .inner_margin(6.0)
                    .show(ui, |ui| {
                        ui.set_width(width - 16.0);
                        ui.vertical(|ui| {
                            ui.set_width(width - 16.0);

                            let (title, artist) = match &d.track {
                                Some(t) => (t.title.clone(), t.artist.clone()),
                                None => ("— no track —".into(), String::new()),
                            };
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.label(
                                        egui::RichText::new(truncate(&title, 22))
                                            .size(11.0)
                                            .strong()
                                            .color(if d.track.is_some() { TEXT } else { DIM }),
                                    );
                                    ui.label(
                                        egui::RichText::new(truncate(&artist, 22))
                                            .size(9.0)
                                            .color(DIM),
                                    );
                                });
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.vertical(|ui| {
                                            ui.label(
                                                egui::RichText::new(format!("{:.1}", d.bpm))
                                                    .size(11.0)
                                                    .strong()
                                                    .color(TEXT),
                                            );
                                            ui.label(
                                                egui::RichText::new(&d.key).size(9.0).color(DIM),
                                            );
                                        });
                                    },
                                );
                            });

                            ui.add_space(3.0);
                            let peaks: &[f32] =
                                d.track.as_ref().map(|t| t.peaks.as_slice()).unwrap_or(&[]);
                            let duration = d.track.as_ref().map(|t| t.duration).unwrap_or(0.0);
                            waveform(ui, width - 28.0, 30.0, peaks, d.position, duration, d.bpm);

                            ui.add_space(3.0);
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(fmt_time(d.position))
                                        .size(11.5)
                                        .monospace()
                                        .color(CYAN)
                                        .strong(),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        let rem = d
                                            .track
                                            .as_ref()
                                            .map(|t| (t.duration - d.position).max(0.0))
                                            .unwrap_or(0.0);
                                        ui.label(
                                            egui::RichText::new(fmt_remain(rem))
                                                .size(10.5)
                                                .monospace()
                                                .color(DIM),
                                        );
                                    },
                                );
                            });
                            let (beat, bar, _) = d.beat_bar();
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(format!("BAR {bar:<3} BEAT {beat}"))
                                        .size(8.0)
                                        .color(DIM)
                                        .monospace(),
                                );
                            });
                        });
                    });
                inset_bevel(ui.painter(), screen_resp.response.rect, 3.0);

                ui.add_space(6.0);

                // ---- Jog wheel (dominant, centred like the real unit) --------
                ui.vertical_centered(|ui| {
                    jog_wheel(ui, (width * 0.72).min(150.0), d);
                });

                ui.add_space(6.0);

                // ---- Tempo + browse row --------------------------------------
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        caption(ui, "TEMPO");
                        // Pitch-offset fader, centred at 0% (= the track's
                        // original tempo), like a real CDJ - dragging applies a
                        // percentage, it never sets BPM directly.
                        let range = d.tempo_range;
                        let mut t = (((d.pitch / range) + 1.0) * 0.5) as f32;
                        if fader(ui, &mut t, 22.0, 68.0) {
                            d.pitch = (t as f64 - 0.5) * 2.0 * range;
                            d.bpm = d.base_bpm * (1.0 + d.pitch / 100.0);
                        }
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(format!("{:+.1}%", d.pitch))
                                    .size(8.5)
                                    .monospace()
                                    .color(if d.pitch.abs() > 0.05 { CYAN } else { DIM }),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let wide = d.tempo_range >= 16.0;
                                    if pad(ui, if wide { "WIDE" } else { "NARROW" }, wide, 46.0) {
                                        d.tempo_range = if wide { 6.0 } else { 16.0 };
                                        // Range switch clamps the pitch and re-derives
                                        // tempo, exactly as hardware would.
                                        d.pitch = d.pitch.clamp(-d.tempo_range, d.tempo_range);
                                        d.bpm = d.base_bpm * (1.0 + d.pitch / 100.0);
                                    }
                                },
                            );
                        });
                    });
                    ui.add_space(6.0);
                    ui.vertical(|ui| {
                        if pad(
                            ui,
                            if d.online { "LINK ON" } else { "LINK OFF" },
                            d.online,
                            62.0,
                        ) {
                            d.online = !d.online;
                        }
                        if pad(ui, "SET CUE", false, 62.0) {
                            d.cue_point = d.position;
                        }
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        // Browse rotary - a CDJ hallmark, cosmetic here.
                        let mut dummy = 0.5f32;
                        knob(ui, &mut dummy, 0.0..=1.0, 28.0, "BROWSE");
                    });
                });

                ui.add_space(6.0);

                // ---- Hot cue pads (iconic CDJ row of 4) ----------------------
                ui.horizontal(|ui| {
                    caption(ui, "HOT CUE");
                });
                ui.horizontal(|ui| {
                    let pad_colours = [
                        egui::Color32::from_rgb(214, 90, 90),
                        egui::Color32::from_rgb(214, 170, 70),
                        egui::Color32::from_rgb(90, 190, 120),
                        egui::Color32::from_rgb(90, 150, 214),
                    ];
                    let has_track = d.track.is_some();
                    for (i, col) in pad_colours.iter().enumerate() {
                        let set = d.hot_cues[i].is_some();
                        let w = (width - 24.0) / 4.0;
                        let (rect, resp) =
                            ui.allocate_exact_size(egui::vec2(w, 26.0), egui::Sense::click());
                        // Lit (filled solid) once a position is stored, dim outline
                        // before that - matches real hardware's empty-vs-set look.
                        let fill = if !has_track {
                            egui::Color32::from_rgb(28, 30, 36)
                        } else if set {
                            *col
                        } else {
                            col.linear_multiply(0.28)
                        };
                        let text_col = if !has_track {
                            DIM
                        } else if set {
                            egui::Color32::BLACK
                        } else {
                            *col
                        };
                        ui.painter().rect_filled(rect, 2.0, fill);
                        ui.painter().rect_stroke(
                            rect,
                            2.0,
                            egui::Stroke::new(1.0, if has_track { *col } else { EDGE }),
                        );
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            (i + 1).to_string(),
                            egui::FontId::proportional(10.0),
                            text_col,
                        );
                        if resp.clicked() && has_track {
                            action = DeckAction::HotCue(i);
                        }
                    }
                });

                ui.add_space(6.0);

                // ---- Transport ------------------------------------------------
                ui.horizontal(|ui| {
                    if transport_button(ui, 38.0, AMBER, false, Glyph::Cue) {
                        action = DeckAction::Cue;
                    }
                    ui.add_space(8.0);
                    if transport_button(ui, 42.0, GREEN, d.playing, Glyph::Play) {
                        action = DeckAction::TogglePlay;
                    }
                });

                // ---- Drop target ----------------------------------------------
                ui.add_space(6.0);
                let col = if ctx.hovering_file {
                    CYAN
                } else {
                    egui::Color32::from_rgb(50, 54, 62)
                };
                egui::Frame::none()
                    .stroke(egui::Stroke::new(1.0, col))
                    .rounding(3.0)
                    .inner_margin(4.0)
                    .show(ui, |ui| {
                        ui.set_width(width - 18.0);
                        ui.centered_and_justified(|ui| {
                            let msg = if d.loading.is_some() {
                                "analysing…"
                            } else if ctx.hovering_file {
                                "release to load"
                            } else {
                                "drop audio file"
                            };
                            ui.label(egui::RichText::new(msg).size(8.5).color(DIM));
                        });
                    });
            });
        });

    action
}

enum DeckAction {
    None,
    TogglePlay,
    Cue,
    Remove,
    HotCue(usize),
}

struct PanelCtx {
    hovering_file: bool,
}

/// Centre mixer: one channel strip per player plus master and crossfader.
fn mixer_panel(
    ui: &mut egui::Ui,
    decks: &mut [Deck],
    master: &mut f32,
    xfer: &mut f32,
    width: f32,
) {
    egui::Frame::none()
        .fill(PANEL)
        .stroke(egui::Stroke::new(1.0, EDGE))
        .rounding(6.0)
        .inner_margin(8.0)
        .show(ui, |ui| {
            ui.set_width(width);
            ui.vertical(|ui| {
                ui.set_width(width);
                ui.vertical_centered(|ui| {
                    ui.label(egui::RichText::new("MIXER").size(11.0).strong().color(TEXT));
                    ui.label(
                        egui::RichText::new(format!("{} CHANNEL", decks.len()))
                            .size(8.5)
                            .color(DIM),
                    );
                });

                ui.add_space(4.0);
                ui.vertical_centered(|ui| {
                    let mut m = *master;
                    if knob(ui, &mut m, 0.0..=1.0, 34.0, "MASTER") {
                        *master = m;
                    }
                });

                ui.add_space(6.0);
                ui.separator();
                ui.add_space(4.0);

                let n = decks.len().max(1);
                let strip_w = ((width - 14.0) / n as f32).min(58.0);
                let cf = *xfer;
                let master = *master;

                ui.horizontal(|ui| {
                    for d in decks.iter_mut() {
                        ui.vertical(|ui| {
                            ui.set_width(strip_w);
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    egui::RichText::new(d.player.to_string())
                                        .size(9.5)
                                        .strong()
                                        .color(TEXT),
                                );
                                let mut changed = false;
                                changed |= knob(ui, &mut d.trim, 0.0..=1.0, 26.0, "TRIM");
                                changed |= knob(ui, &mut d.hi, 0.0..=1.0, 26.0, "HI");
                                changed |= knob(ui, &mut d.mid, 0.0..=1.0, 26.0, "MID");
                                changed |= knob(ui, &mut d.low, 0.0..=1.0, 26.0, "LOW");
                                changed |= knob(ui, &mut d.colour, 0.0..=1.0, 26.0, "COLOR");

                                if pad(ui, "CUE", d.cue_monitor, strip_w - 8.0) {
                                    d.cue_monitor = !d.cue_monitor;
                                }

                                changed |= fader(ui, &mut d.fader, 26.0, 96.0);

                                // Crossfader assignment A / THRU / B.
                                let label = match d.cf_assign {
                                    CrossfaderAssign::A => "A",
                                    CrossfaderAssign::Thru => "THRU",
                                    CrossfaderAssign::B => "B",
                                };
                                if pad(
                                    ui,
                                    label,
                                    d.cf_assign != CrossfaderAssign::Thru,
                                    strip_w - 8.0,
                                ) {
                                    d.cf_assign = match d.cf_assign {
                                        CrossfaderAssign::Thru => CrossfaderAssign::A,
                                        CrossfaderAssign::A => CrossfaderAssign::B,
                                        CrossfaderAssign::B => CrossfaderAssign::Thru,
                                    };
                                    changed = true;
                                }

                                if changed {
                                    d.apply_gain(master, cf);
                                }
                            });
                        });
                    }
                });

                ui.add_space(6.0);
                caption(ui, "CROSSFADER");
                let mut x = *xfer;
                if crossfader(ui, &mut x, width - 20.0) {
                    *xfer = x;
                    for d in decks.iter() {
                        d.apply_gain(master, x);
                    }
                }
            }); // end forced-vertical wrapper
        });
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(n.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Simulation (position/beat advance) and packet sending run on the
        // engine thread (broadcast.rs), not here - so a hidden window can't
        // stop the sim. This frame only renders and applies control actions.
        ctx.request_repaint_after(Duration::from_millis(16));

        let dropped: Option<PathBuf> =
            ctx.input(|i| i.raw.dropped_files.first().and_then(|f| f.path.clone()));
        let pointer = ctx.input(|i| i.pointer.hover_pos());
        let hovering_any = ctx.input(|i| !i.raw.hovered_files.is_empty());

        // ---- Top bar ----------------------------------------------------
        egui::TopBottomPanel::top("topbar")
            .frame(
                egui::Frame::none()
                    .fill(egui::Color32::from_rgb(17, 18, 21))
                    .inner_margin(egui::Margin::symmetric(12.0, 8.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("CDJ SIMULATOR")
                            .size(14.0)
                            .strong()
                            .color(TEXT),
                    );
                    ui.label(egui::RichText::new("v1.2.0").size(9.0).color(DIM));
                    ui.add_space(18.0);
                    status_chip(
                        ui,
                        "SERVER STATUS",
                        if self.broadcasting {
                            "RUNNING"
                        } else {
                            "STOPPED"
                        },
                        if self.broadcasting { GREEN } else { DIM },
                    );
                    ui.add_space(14.0);
                    status_chip(
                        ui,
                        "PRO DJ LINK",
                        if self.link_error.is_some() {
                            "ERROR"
                        } else {
                            "ON AIR"
                        },
                        if self.link_error.is_some() {
                            RED
                        } else {
                            GREEN
                        },
                    );
                    ui.add_space(14.0);
                    let player_count = self.decks.lock().map(|g| g.len()).unwrap_or(0);
                    status_chip(ui, "PLAYERS", &player_count.to_string(), CYAN);

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if pad(
                            ui,
                            if self.broadcasting {
                                "STOP SERVER"
                            } else {
                                "START SERVER"
                            },
                            self.broadcasting,
                            84.0,
                        ) {
                            self.broadcasting = !self.broadcasting;
                        }
                        if pad(ui, "AUDIO OUT", self.audio_enabled, 66.0) {
                            self.audio_enabled = !self.audio_enabled;
                            if !self.audio_enabled {
                                if let Ok(mut decks) = self.decks.lock() {
                                    for d in decks.iter_mut() {
                                        d.stop_audio();
                                    }
                                }
                            }
                        }
                        let can_add = self
                            .decks
                            .lock()
                            .map(|g| g.len() < MAX_DECKS)
                            .unwrap_or(false);
                        if can_add && pad(ui, "+ ADD PLAYER", false, 84.0) {
                            let n = self.next_free_player();
                            if let Ok(mut decks) = self.decks.lock() {
                                decks.push(Deck::new(n));
                            }
                        }
                    });
                });
            });

        // ---- Status bar --------------------------------------------------
        egui::TopBottomPanel::bottom("statusbar")
            .frame(
                egui::Frame::none()
                    .fill(egui::Color32::from_rgb(17, 18, 21))
                    .inner_margin(egui::Margin::symmetric(12.0, 6.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let playing = self
                        .decks
                        .lock()
                        .map(|g| g.iter().filter(|d| d.playing).count())
                        .unwrap_or(0);
                    ui.label(
                        egui::RichText::new(format!("DECKS PLAYING  {playing}"))
                            .size(9.0)
                            .color(DIM),
                    );
                    ui.separator();
                    ui.label(
                        egui::RichText::new(format!("MASTER  {:.0}%", self.master * 100.0))
                            .size(9.0)
                            .color(DIM),
                    );
                    ui.separator();
                    ui.label(
                        egui::RichText::new(format!("STATUS RATE  {} pps", 1000 / 50))
                            .size(9.0)
                            .color(DIM),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let up = self.started.elapsed().as_secs();
                        ui.label(
                            egui::RichText::new(format!(
                                "UPTIME {:02}:{:02}:{:02}",
                                up / 3600,
                                (up / 60) % 60,
                                up % 60
                            ))
                            .size(9.0)
                            .color(DIM),
                        );
                    });
                });
            });

        // ---- Booth: players | mixer | players ----------------------------
        // Lock the decks for the whole frame: the UI renders them, applies
        // control actions, and hands the mixer the same slice. The engine
        // thread takes the lock between frames, so holding it for ~16ms here
        // only delays its 10ms tick by a fraction - never a deadlock.
        let mut decks_guard = self.decks.lock().unwrap_or_else(|p| p.into_inner());
        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(CHASSIS).inner_margin(8.0))
            .show(ctx, |ui| {
                let decks: &mut Vec<Deck> = &mut decks_guard;
                // Sized to always fit the window with no horizontal scrolling:
                // the mixer grows a little with more channels, decks shrink to
                // whatever's left, down to a floor that still fits the jog wheel
                // and hot cue row legibly.
                let total_w = ui.available_width();
                let n = decks.len().max(1);
                let mixer_w = (44.0 * n as f32 + 40.0).clamp(220.0, 320.0);
                let left_n = n.div_ceil(2);
                let deck_w = ((total_w - mixer_w - 16.0) / n as f32).clamp(140.0, 260.0);

                let mut actions: Vec<(usize, DeckAction)> = Vec::new();
                let (master, cf) = (self.master, self.crossfader);
                // Which deck (if any) the pointer is actually over, so a
                // dropped file lands where it was dropped rather than always
                // going to the first empty deck regardless of drop position.
                let mut hover_target: Option<usize> = None;

                ui.horizontal_top(|ui| {
                    for (i, d) in decks.iter_mut().enumerate().take(left_n) {
                        let hovering = hovering_any
                            && pointer
                                .map(|p| {
                                    ui.cursor().min.x <= p.x && p.x < ui.cursor().min.x + deck_w
                                })
                                .unwrap_or(false);
                        if hovering {
                            hover_target = Some(i);
                        }
                        let a = player_unit(
                            ui,
                            d,
                            deck_w,
                            &PanelCtx {
                                hovering_file: hovering,
                            },
                        );
                        actions.push((i, a));
                    }

                    ui.add_space(4.0);
                    mixer_panel(ui, decks, &mut self.master, &mut self.crossfader, mixer_w);
                    ui.add_space(4.0);

                    for (i, d) in decks.iter_mut().enumerate().skip(left_n) {
                        let hovering = hovering_any
                            && pointer
                                .map(|p| {
                                    ui.cursor().min.x <= p.x && p.x < ui.cursor().min.x + deck_w
                                })
                                .unwrap_or(false);
                        if hovering {
                            hover_target = Some(i);
                        }
                        let a = player_unit(
                            ui,
                            d,
                            deck_w,
                            &PanelCtx {
                                hovering_file: hovering,
                            },
                        );
                        actions.push((i, a));
                    }
                });

                // Apply deck actions after the deck iteration ends.
                let mut remove: Option<usize> = None;
                for (i, a) in actions {
                    match a {
                        DeckAction::TogglePlay => {
                            let handle = self.handle.clone();
                            let audio = self.audio_enabled;
                            decks[i].toggle_play(handle.as_ref(), master, cf, audio);
                        }
                        DeckAction::Cue => decks[i].cue(),
                        DeckAction::Remove => remove = Some(i),
                        DeckAction::HotCue(slot) => decks[i].hot_cue(slot),
                        DeckAction::None => {}
                    }
                }
                if let Some(i) = remove {
                    if decks.len() > 1 {
                        decks[i].stop_audio();
                        decks.remove(i);
                    }
                }

                // A dropped file goes to the deck under the cursor, else the first empty one.
                if let Some(path) = dropped {
                    let idx = hover_target
                        .or_else(|| decks.iter().position(|d| d.track.is_none()))
                        .unwrap_or(0);
                    decks[idx].load(path);
                }
            });
        drop(decks_guard);

        // Keep the engine thread's STOP/START flag in sync with the button.
        self.broadcast_flag
            .store(self.broadcasting, Ordering::Relaxed);
    }
}
