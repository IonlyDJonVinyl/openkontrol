use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

use parking_lot::Mutex;

use crate::FrameRate;

const MAX_AGE: Duration = Duration::from_millis(250);
const DAY_SECONDS: u64 = 86_400;

/// A position observed by the graph worker. The audio thread never waits for
/// that worker, and every accepted position is bound to one arming epoch.
#[derive(Default)]
pub struct StudioLtcSource {
    position: Mutex<Option<Position>>,
    revision: AtomicU64,
}

#[derive(Clone, Copy)]
struct Position {
    seconds: f64,
    speed: f64,
    observed_at: Instant,
    epoch: u64,
}

#[derive(Clone, Copy)]
pub(crate) struct StudioFrame {
    pub frame: u64,
    pub epoch: u64,
    revision: u64,
    valid_until: Instant,
}

impl StudioLtcSource {
    /// Publish a fresh absolute playhead position for the current armed epoch.
    pub fn publish(
        &self,
        seconds: f64,
        observed_at: Instant,
        armed_epoch: u64,
    ) -> anyhow::Result<()> {
        self.publish_speed_at(seconds, 1.0, observed_at, armed_epoch, Instant::now())
    }

    pub fn publish_speed_at(
        &self,
        seconds: f64,
        speed: f64,
        observed_at: Instant,
        armed_epoch: u64,
        now: Instant,
    ) -> anyhow::Result<()> {
        let age = now.checked_duration_since(observed_at);
        if !seconds.is_finite()
            || seconds < 0.0
            || !speed.is_finite()
            || speed <= 0.0
            || !age.is_some_and(|age| age <= MAX_AGE)
        {
            self.clear();
            anyhow::bail!("LTC requires a fresh playhead and a valid playback speed");
        }

        let mut position = self.position.lock();
        anyhow::ensure!(
            position.is_none_or(|old| observed_at >= old.observed_at),
            "Out-of-order LTC position"
        );
        *position = Some(Position {
            seconds,
            speed,
            observed_at,
            epoch: armed_epoch,
        });
        Ok(())
    }

    pub fn clear(&self) {
        let mut position = self.position.lock();
        *position = None;
        self.revision.fetch_add(1, Ordering::Release);
    }

    pub(crate) fn frame_at(
        &self,
        now: Instant,
        rate: FrameRate,
        armed_epoch: Option<u64>,
    ) -> Option<StudioFrame> {
        let position = self.position.try_lock()?;
        let position = position.as_ref()?;
        let age = now.checked_duration_since(position.observed_at)?;
        if age > MAX_AGE || armed_epoch != Some(position.epoch) {
            return None;
        }

        let day_frames = match rate {
            FrameRate::Fps2997Drop => 17_982 * 144,
            _ => u64::from(rate.frames_per_second()) * DAY_SECONDS,
        };
        let day_duration = day_frames as f64 / rate.real_fps();
        let seconds = position.seconds % day_duration + age.as_secs_f64() * position.speed;
        if !seconds.is_finite() {
            return None;
        }
        Some(StudioFrame {
            frame: (seconds * rate.real_fps()).floor() as u64 % day_frames,
            epoch: position.epoch,
            revision: self.revision.load(Ordering::Acquire),
            valid_until: position.observed_at + MAX_AGE,
        })
    }

    pub(crate) fn frame_valid(
        &self,
        frame: StudioFrame,
        now: Instant,
        armed_epoch: Option<u64>,
    ) -> bool {
        armed_epoch == Some(frame.epoch)
            && now <= frame.valid_until
            && self.revision.load(Ordering::Acquire) == frame.revision
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrated_chase_uses_the_source_speed_without_refreshing_a_stale_position() {
        let source = StudioLtcSource::default();
        let at = Instant::now();
        let status_change = at + Duration::from_millis(100);
        let rate = FrameRate::Fps25;
        source
            .publish_speed_at(12.0, 1.2, at, 8, status_change)
            .unwrap();
        assert_eq!(
            source.frame_at(status_change, rate, Some(8)).unwrap().frame,
            303
        );
        let stale = at + MAX_AGE + Duration::from_millis(1);
        assert!(source.frame_at(stale, rate, Some(8)).is_none());
        assert!(source.frame_at(status_change, rate, Some(9)).is_none());
    }

    #[test]
    fn graph_positions_require_recent_ordered_samples_and_matching_epoch() {
        let source = StudioLtcSource::default();
        let now = Instant::now();
        let rate = FrameRate::Fps25;
        source.publish_speed_at(13.0, 1.0, now, 3, now).unwrap();
        let frame = source.frame_at(now, rate, Some(3)).unwrap();
        assert_eq!(frame.frame, 325);
        {
            let _writer = source.position.lock();
            assert!(source.frame_at(now, rate, Some(3)).is_none());
        }

        assert!(source.frame_at(now, rate, None).is_none());
        assert!(source.frame_at(now, rate, Some(4)).is_none());
        assert!(source.frame_at(now - MAX_AGE, rate, Some(3)).is_none());
        let stale = now + MAX_AGE + Duration::from_millis(1);
        assert!(source.frame_at(stale, rate, Some(3)).is_none());
        assert!(!source.frame_valid(frame, stale, Some(3)));

        let older = now - Duration::from_millis(1);
        assert!(source.publish_speed_at(10.0, 1.0, older, 3, now).is_err());
        assert_eq!(source.frame_at(now, rate, Some(3)).unwrap().frame, 325);
        source.clear();
        assert!(!source.frame_valid(frame, now, Some(3)));
        assert!(source.frame_at(now, rate, Some(3)).is_none());

        for invalid in [f64::NAN, f64::INFINITY, -1.0] {
            source.publish_speed_at(13.0, 1.0, now, 3, now).unwrap();
            assert!(source.publish_speed_at(invalid, 1.0, now, 3, now).is_err());
            assert!(source.frame_at(now, rate, Some(3)).is_none());
        }
        assert!(source.publish_speed_at(13.0, 1.0, now, 3, older).is_err());
        assert!(source.publish_speed_at(13.0, 1.0, now, 3, stale).is_err());
    }
}
