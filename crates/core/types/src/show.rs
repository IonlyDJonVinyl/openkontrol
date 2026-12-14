use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Mutex,
};

#[derive(Debug, serde::Serialize)]
pub struct ShowStatus {
    pub required: bool,
    pub armed: bool,
    pub handover: bool,
    pub restore_blocked: bool,
}

pub struct ShowGate {
    required: bool,
    // State and arming epoch form one atomic snapshot for audio threads.
    state: AtomicU64,
    effects: Mutex<()>,
    restore_blocked: AtomicBool,
}

const DISARMED: u64 = 0;
const ARMED: u64 = 1;
const HANDOVER: u64 = 2;
const FLAGS: u64 = 3;
const EPOCH_STEP: u64 = FLAGS + 1;

pub struct HandoverGuard<'a>(&'a ShowGate);

impl Drop for HandoverGuard<'_> {
    fn drop(&mut self) {
        self.0.state.fetch_and(!FLAGS, Ordering::Release);
    }
}

impl Default for ShowGate {
    fn default() -> Self {
        Self::new(false)
    }
}

impl ShowGate {
    pub fn new(required: bool) -> Self {
        Self {
            required,
            state: AtomicU64::new(DISARMED),
            effects: Mutex::new(()),
            restore_blocked: AtomicBool::new(false),
        }
    }

    pub fn allows_output(&self) -> bool {
        !self.required || self.state.load(Ordering::Acquire) & FLAGS == ARMED
    }

    pub fn status(&self) -> ShowStatus {
        let state = self.state.load(Ordering::Acquire) & FLAGS;
        ShowStatus {
            required: self.required,
            armed: state == ARMED,
            handover: state == HANDOVER,
            restore_blocked: self.restore_blocked.load(Ordering::Acquire),
        }
    }

    pub fn block_arming_for_restore(&self) {
        let _guard = self.effects.lock().unwrap();
        self.restore_blocked.store(true, Ordering::Release);
        let _ = self
            .state
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |state| {
                (state & FLAGS == ARMED).then_some((state & !FLAGS).wrapping_add(EPOCH_STEP))
            });
    }

    pub fn release_restore_block(&self) {
        self.restore_blocked.store(false, Ordering::Release);
    }

    pub fn set_armed(&self, armed: bool) -> Result<ShowStatus, &'static str> {
        if !self.required {
            return Err("Enable require_show_arm in configuration to use show arming");
        }
        let next = if armed { ARMED } else { DISARMED };
        let _guard = self.effects.lock().unwrap();
        if armed && self.restore_blocked.load(Ordering::Acquire) {
            return Err("Restore, replace or roll back the saved deployment before arming");
        }
        self.state
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |state| {
                match state & FLAGS {
                    HANDOVER => None,
                    current if current == next => Some(state),
                    _ => Some((state & !FLAGS).wrapping_add(EPOCH_STEP) | next),
                }
            })
            .map_err(|_| "Cannot change arming during receiver handover")?;
        Ok(self.status())
    }

    /// Only explicit arming grants an epoch. A disarm/rearm revokes old effects.
    pub fn armed_epoch(&self) -> Option<u64> {
        let state = self.state.load(Ordering::Acquire);
        (self.required && state & FLAGS == ARMED).then_some(state & !FLAGS)
    }

    /// Reads the same lock-free snapshot for a real-time audio callback.
    pub fn try_armed_epoch(&self) -> Option<u64> {
        self.armed_epoch()
    }

    /// The callback must be a bounded immediate effect with no await.
    pub fn with_armed_epoch<T>(&self, expected: u64, effect: impl FnOnce() -> T) -> Option<T> {
        let _guard = self.effects.lock().unwrap();
        (self.armed_epoch() == Some(expected)).then(effect)
    }

    pub fn begin_handover(&self) -> Result<HandoverGuard<'_>, &'static str> {
        if !self.required {
            return Err("Receiver handover requires show arming");
        }
        let _guard = self.effects.lock().unwrap();
        self.state
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |state| {
                (state & FLAGS == DISARMED).then_some(state | HANDOVER)
            })
            .map_err(|_| "Disarm the show and finish any active handover first")?;
        Ok(HandoverGuard(self))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handover_blocks_rearming_and_returns_to_disarmed() {
        let gate = ShowGate::new(true);
        let handover = gate.begin_handover().unwrap();
        assert!(gate.status().handover);
        assert!(gate.set_armed(true).is_err());
        assert!(!gate.allows_output());
        drop(handover);
        assert!(!gate.status().armed);
        assert!(gate.set_armed(true).is_ok());
    }

    #[test]
    fn required_gate_starts_closed_and_lifecycle_is_explicit() {
        let gate = ShowGate::new(true);
        assert!(!gate.allows_output());
        assert!(gate.set_armed(true).unwrap().armed);
        assert!(gate.allows_output());
        assert!(!gate.set_armed(false).unwrap().armed);
        assert!(!gate.allows_output());
        assert!(ShowGate::default().allows_output());
    }

    #[test]
    fn rearming_revokes_effects_from_previous_epoch() {
        let gate = ShowGate::new(true);
        gate.set_armed(true).unwrap();
        let first = gate.armed_epoch().unwrap();
        gate.set_armed(true).unwrap();
        assert_eq!(gate.try_armed_epoch(), Some(first));
        gate.set_armed(false).unwrap();
        assert_eq!(gate.try_armed_epoch(), None);
        gate.set_armed(true).unwrap();
        assert_eq!(
            gate.with_armed_epoch(first, || panic!("stale effect")),
            None::<()>
        );
        assert!(gate
            .with_armed_epoch(gate.armed_epoch().unwrap(), || ())
            .is_some());
    }
}
