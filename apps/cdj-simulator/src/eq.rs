//! Simple 3-band "kill" EQ, the kind found on cheap DJ mixers: three one-pole
//! filters split the signal into low/mid/high bands, each scaled by its own
//! gain and summed back together. Knob value 0.5 (centre) is unity gain for
//! that band, 0.0 fully cuts it, 1.0 doubles it - matching the mixer's TRIM
//! knob convention used elsewhere in this simulator.
//!
//! This wraps the decoder as a `rodio::Source` so it runs on rodio's own
//! mixing thread; the three gains are read from shared atomics that the UI
//! thread writes to whenever a knob moves, so turning a knob has an audible
//! effect immediately without needing to rebuild the audio graph.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use rodio::Source;

/// Shared, lock-free EQ gains (0.0-1.0 knob positions, as set by the mixer UI).
pub struct EqParams {
    low: AtomicU32,
    mid: AtomicU32,
    high: AtomicU32,
}

impl EqParams {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            low: AtomicU32::new(0.5f32.to_bits()),
            mid: AtomicU32::new(0.5f32.to_bits()),
            high: AtomicU32::new(0.5f32.to_bits()),
        })
    }

    pub fn set(&self, low: f32, mid: f32, high: f32) {
        self.low.store(low.to_bits(), Ordering::Relaxed);
        self.mid.store(mid.to_bits(), Ordering::Relaxed);
        self.high.store(high.to_bits(), Ordering::Relaxed);
    }

    fn get(&self) -> (f32, f32, f32) {
        (
            f32::from_bits(self.low.load(Ordering::Relaxed)),
            f32::from_bits(self.mid.load(Ordering::Relaxed)),
            f32::from_bits(self.high.load(Ordering::Relaxed)),
        )
    }
}

/// Knob position -> band gain: 0.5 is flat, 0.0 silences the band, 1.0 doubles it.
fn knob_to_gain(knob: f32) -> f32 {
    (knob.clamp(0.0, 1.0) * 2.0).max(0.0)
}

pub struct EqSource<S> {
    inner: S,
    params: Arc<EqParams>,
    // One-pole filter state per channel, so stereo channels don't bleed into
    // each other's history.
    low_state: Vec<f32>,
    high_state: Vec<f32>,
    channel: usize,
    channels: usize,
    low_coeff: f32,
    high_coeff: f32,
}

impl<S> EqSource<S>
where
    S: Source<Item = i16>,
{
    pub fn new(inner: S, params: Arc<EqParams>) -> Self {
        let channels = inner.channels().max(1) as usize;
        let rate = inner.sample_rate().max(1) as f32;
        // Crossover points typical of a 3-band DJ mixer EQ (~300Hz / ~3kHz).
        let low_coeff = one_pole_coeff(300.0, rate);
        let high_coeff = one_pole_coeff(3000.0, rate);
        Self {
            inner,
            params,
            low_state: vec![0.0; channels],
            high_state: vec![0.0; channels],
            channel: 0,
            channels,
            low_coeff,
            high_coeff,
        }
    }
}

fn one_pole_coeff(cutoff_hz: f32, sample_rate: f32) -> f32 {
    let rc = 1.0 / (2.0 * std::f32::consts::PI * cutoff_hz);
    let dt = 1.0 / sample_rate;
    dt / (rc + dt)
}

impl<S> Iterator for EqSource<S>
where
    S: Source<Item = i16>,
{
    type Item = i16;

    fn next(&mut self) -> Option<i16> {
        let sample = self.inner.next()?;
        let ch = self.channel;
        self.channel = (self.channel + 1) % self.channels;

        let x = sample as f32;
        let low_prev = self.low_state[ch];
        let low = low_prev + self.low_coeff * (x - low_prev);
        self.low_state[ch] = low;

        let hp_prev = self.high_state[ch];
        let hp_low = hp_prev + self.high_coeff * (x - hp_prev);
        self.high_state[ch] = hp_low;
        let high = x - hp_low;

        let mid = x - low - high;

        let (low_knob, mid_knob, high_knob) = self.params.get();
        let out = low * knob_to_gain(low_knob)
            + mid * knob_to_gain(mid_knob)
            + high * knob_to_gain(high_knob);

        Some(out.clamp(i16::MIN as f32, i16::MAX as f32) as i16)
    }
}

impl<S> Source for EqSource<S>
where
    S: Source<Item = i16>,
{
    fn current_frame_len(&self) -> Option<usize> {
        self.inner.current_frame_len()
    }
    fn channels(&self) -> u16 {
        self.inner.channels()
    }
    fn sample_rate(&self) -> u32 {
        self.inner.sample_rate()
    }
    fn total_duration(&self) -> Option<std::time::Duration> {
        self.inner.total_duration()
    }
}
