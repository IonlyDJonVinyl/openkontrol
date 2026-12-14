//! Background engine + broadcaster for the simulator.
//!
//! The simulator's whole reason to exist is to feed OpenKontrol (and any other
//! Pro DJ Link tool on the LAN) a steady stream of packets - but the UI frame
//! loop must never be what keeps that stream alive. egui only calls `update()`
//! while the window is actually visible; the moment it is minimized or hidden
//! the frame loop stops, so anything driven from inside a frame silently dies
//! and every device falls off the network a few seconds later. That is exactly
//! the "tempo stops working mid-test" failure this module exists to prevent.
//!
//! So this thread - started once, owning the UDP socket - IS the simulator's
//! engine clock. Each pass it advances the shared decks' position/beats (the
//! same `Deck::tick` that used to run per-frame), then sends whatever is due:
//! status + position at the fast status cadence, announce + track-info at the
//! slow announce cadence. The UI thread only briefly locks the same `Deck`s to
//! render and to apply control actions, so a hidden window changes nothing:
//! the sim keeps playing and keeps broadcasting, and the audio (rodio sinks)
//! stays in sync because position is driven by real wall-clock time here.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::deck::{downsample_peaks, Deck, ANNOUNCE_INTERVAL, STATUS_INTERVAL};
use crate::net::Link;

pub fn run_broadcaster(link: Link, decks: Arc<Mutex<Vec<Deck>>>, broadcasting: Arc<AtomicBool>) {
    let mut last_announce = Instant::now() - ANNOUNCE_INTERVAL;
    let mut last_status = Instant::now();
    let mut last_tick = Instant::now();

    loop {
        std::thread::sleep(Duration::from_millis(10));
        let now = Instant::now();
        let dt = now.duration_since(last_tick).as_secs_f64();
        last_tick = now;

        let Ok(mut decks) = decks.lock() else {
            continue;
        };
        let send = broadcasting.load(Ordering::Relaxed);
        for d in decks.iter_mut() {
            // Simulation always advances - a paused server still behaves like
            // a booth with the audio running, only the packets stop.
            d.tick(dt);
            if !d.online {
                continue;
            }
            if !send {
                continue;
            }

            if now.duration_since(last_announce) >= ANNOUNCE_INTERVAL {
                let mac = [0x02, 0x4f, 0x4b, 0x00, 0x00, d.player];
                let _ = link.send_announce(d.player, &d.device_name, d.model, mac);
                // Resent periodically (not just once on load) so an OpenKontrol
                // window opened after the track was already loaded still picks
                // up the title/artist/waveform.
                if let Some(t) = &d.track {
                    if !t.peaks.is_empty() {
                        let coarse = downsample_peaks(&t.peaks, 1024);
                        // Main cue first, then whichever hot cue pads are set.
                        let mut cues = vec![d.cue_point];
                        cues.extend(d.hot_cues.iter().flatten().copied());
                        let _ = link.send_track_info(
                            d.player, &t.title, &t.artist, t.duration, &coarse, &cues,
                        );
                    }
                }
            }
            if now.duration_since(last_status) >= STATUS_INTERVAL {
                let (beat, bar, _phase) = d.beat_bar();
                // `track.is_some()` is true the moment a file is dropped, while
                // its waveform/BPM analysis is still running. Announcing that
                // as loaded makes a deck with no usable track look like the
                // tempo master at its previous BPM. Wait until analysis lands.
                let track_ready = d
                    .track
                    .as_ref()
                    .map(|t| !t.peaks.is_empty() && t.duration > 0.0)
                    .unwrap_or(false);
                // A real mixer decides on-air from the channel fader and
                // crossfader. The simulator has those locally; use the channel
                // fader as the honest approximation here. The 4.1 generator
                // will randomise it explicitly.
                let on_air = d.playing && d.fader > 0.05;
                let _ =
                    link.send_status(d.player, d.playing, d.bpm, beat, bar, track_ready, on_air);
                if track_ready {
                    let _ = link.send_position(d.player, d.position);
                }
            }
        }
        drop(decks);

        if now.duration_since(last_announce) >= ANNOUNCE_INTERVAL {
            last_announce = now;
        }
        if now.duration_since(last_status) >= STATUS_INTERVAL {
            last_status = now;
        }
    }
}
