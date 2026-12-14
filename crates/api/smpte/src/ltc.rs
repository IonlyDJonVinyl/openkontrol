//! SMPTE LTC (Linear/Longitudinal Timecode) frame encoding, per SMPTE 12M.
//!
//! An LTC frame is 80 bits: BCD-encoded H:M:S:F digits interleaved with unused
//! user-bit nibbles (left zeroed - we don't carry reel/date metadata), plus a
//! fixed 16-bit sync word so a decoder can find frame boundaries. Each bit is
//! biphase-mark coded: every bit cell always has a transition at its start, and
//! a logical `1` gets an extra transition at the cell's midpoint. That coding
//! is what `LtcOscillator` (in lib.rs) turns into an audio waveform.

/// Supported LTC frame rates and numbering modes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FrameRate {
    Fps24,
    Fps25,
    Fps2997,
    Fps2997Drop,
    Fps30,
}

impl FrameRate {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "24" => Some(Self::Fps24),
            "25" => Some(Self::Fps25),
            "29.97" => Some(Self::Fps2997),
            "29.97 DF" => Some(Self::Fps2997Drop),
            "30" => Some(Self::Fps30),
            _ => None,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Fps24 => "24",
            Self::Fps25 => "25",
            Self::Fps2997 => "29.97",
            Self::Fps2997Drop => "29.97 DF",
            Self::Fps30 => "30",
        }
    }

    /// Nominal frames/second used for BCD frame-count rollover (29.97 rolls at 30,
    /// same digits a non-drop 29.97 LTC stream uses).
    pub fn frames_per_second(&self) -> u8 {
        match self {
            Self::Fps24 => 24,
            Self::Fps25 => 25,
            Self::Fps2997 | Self::Fps2997Drop => 30,
            Self::Fps30 => 30,
        }
    }

    /// Actual real-time rate frames advance at, for audio timing purposes.
    pub fn real_fps(&self) -> f64 {
        match self {
            Self::Fps24 => 24.0,
            Self::Fps25 => 25.0,
            Self::Fps2997 | Self::Fps2997Drop => 30_000.0 / 1_001.0,
            Self::Fps30 => 30.0,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Timecode {
    pub hours: u8,
    pub minutes: u8,
    pub seconds: u8,
    pub frames: u8,
}

impl Timecode {
    pub fn from_frame_count(count: u64, rate: FrameRate) -> Self {
        let nominal = if rate == FrameRate::Fps2997Drop {
            let blocks = (count / 17_982) % 144;
            let offset = count % 17_982;
            blocks * 18_000 + offset + 2 * (offset.saturating_sub(2) / 1_798)
        } else {
            count
        };
        let fps = u64::from(rate.frames_per_second());
        let seconds = nominal / fps;
        Self {
            hours: ((seconds / 3600) % 24) as u8,
            minutes: ((seconds / 60) % 60) as u8,
            seconds: (seconds % 60) as u8,
            frames: (nominal % fps) as u8,
        }
    }

    pub fn advance(&mut self, rate: FrameRate) {
        self.frames += 1;
        if self.frames >= rate.frames_per_second() {
            self.frames = 0;
            self.seconds += 1;
            if self.seconds >= 60 {
                self.seconds = 0;
                self.minutes += 1;
                if self.minutes >= 60 {
                    self.minutes = 0;
                    self.hours = (self.hours + 1) % 24;
                }
                if rate == FrameRate::Fps2997Drop && self.minutes % 10 != 0 {
                    self.frames = 2;
                }
            }
        }
    }

    pub fn to_string_hhmmssff(self) -> String {
        format!(
            "{:02}:{:02}:{:02}:{:02}",
            self.hours, self.minutes, self.seconds, self.frames
        )
    }
}

fn bcd_low(v: u8) -> u8 {
    v % 10
}
fn bcd_high(v: u8) -> u8 {
    v / 10
}

/// Writes the low `count` bits of `value` into `bits[start..start+count]`, LSB first.
fn write_bits(bits: &mut [u8; 80], start: usize, count: usize, value: u8) {
    for i in 0..count {
        bits[start + i] = (value >> i) & 1;
    }
}

/// Builds the 80-bit LTC frame (as one bit per byte, 0 or 1) for the given timecode.
/// Layout follows SMPTE 12M: BCD digit nibbles with user-bit nibbles zeroed, and the
/// fixed sync word in the final 16 bits.
pub fn build_frame_bits(tc: Timecode, rate: FrameRate) -> [u8; 80] {
    let mut bits = [0u8; 80];

    // Frame units (0-3), user bits 1 (4-7, zeroed)
    write_bits(&mut bits, 0, 4, bcd_low(tc.frames));
    // Frame tens (8-9)
    write_bits(&mut bits, 8, 2, bcd_high(tc.frames));
    bits[10] = u8::from(rate == FrameRate::Fps2997Drop);
    // Color frame flag (11) - unused.
    bits[11] = 0;
    // user bits 2 (12-15, zeroed)

    // Seconds units (16-19), user bits 3 (20-23, zeroed)
    write_bits(&mut bits, 16, 4, bcd_low(tc.seconds));
    // Seconds tens (24-26)
    write_bits(&mut bits, 24, 3, bcd_high(tc.seconds));
    // Binary group flag (27) - unused.
    bits[27] = 0;
    // user bits 4 (28-31, zeroed)

    // Minutes units (32-35), user bits 5 (36-39, zeroed)
    write_bits(&mut bits, 32, 4, bcd_low(tc.minutes));
    // Minutes tens (40-42)
    write_bits(&mut bits, 40, 3, bcd_high(tc.minutes));
    // Binary group flag (43) - unused.
    bits[43] = 0;
    // user bits 6 (44-47, zeroed)

    // Hours units (48-51), user bits 7 (52-55, zeroed)
    write_bits(&mut bits, 48, 4, bcd_low(tc.hours));
    // Hours tens (56-57)
    write_bits(&mut bits, 56, 2, bcd_high(tc.hours));
    // Binary group flags (58-59) - unused.
    bits[58] = 0;
    bits[59] = 0;
    // user bits 8 (60-63, zeroed)

    // Sync word (64-79): fixed pattern, LTC decoders lock onto this to find frame edges.
    const SYNC: [u8; 16] = [0, 0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 1];
    bits[64..80].copy_from_slice(&SYNC);
    // An even number of zero bits preserves the sync-word polarity.
    let parity_bit = if rate == FrameRate::Fps25 { 59 } else { 27 };
    bits[parity_bit] = bits.iter().fold(0, |parity, bit| parity ^ bit);

    bits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drop_frame_minute_and_day_boundaries() {
        let rate = FrameRate::Fps2997Drop;
        for (count, label) in [
            (1_799, "00:00:59:29"),
            (1_800, "00:01:00:02"),
            (17_982, "00:10:00:00"),
            (107_892, "01:00:00:00"),
            (2_589_408, "00:00:00:00"),
        ] {
            let timecode = Timecode::from_frame_count(count, rate);
            assert_eq!(timecode.to_string_hhmmssff(), label);
            let mut previous = Timecode::from_frame_count(count - 1, rate);
            previous.advance(rate);
            assert_eq!(previous, timecode);
            let bits = build_frame_bits(timecode, rate);
            assert_eq!(bits[10], 1);
            assert_eq!(bits.iter().copied().sum::<u8>() % 2, 0);
        }
    }

    #[test]
    fn existing_non_drop_rates_keep_frame_zero_at_minute_boundary() {
        for rate in [
            FrameRate::Fps24,
            FrameRate::Fps25,
            FrameRate::Fps2997,
            FrameRate::Fps30,
        ] {
            let timecode =
                Timecode::from_frame_count(60 * u64::from(rate.frames_per_second()), rate);
            assert_eq!(timecode.to_string_hhmmssff(), "00:01:00:00");
            assert_eq!(build_frame_bits(timecode, rate)[10], 0);
        }
    }
}
