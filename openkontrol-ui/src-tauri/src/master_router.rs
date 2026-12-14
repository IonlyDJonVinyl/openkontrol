use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub(crate) struct MasterPolicy {
    pub pinned_deck: Option<u8>,
    pub on_air_fallback: bool,
    pub settle_ms: u64,
}

impl Default for MasterPolicy {
    fn default() -> Self {
        Self {
            pinned_deck: None,
            on_air_fallback: false,
            settle_ms: 250,
        }
    }
}

impl MasterPolicy {
    pub(crate) fn validate(self) -> Result<(), &'static str> {
        if self
            .pinned_deck
            .is_some_and(|deck| !(1..=6).contains(&deck))
            || !(100..=5000).contains(&self.settle_ms)
        {
            return Err("Choose an existing deck and a master settle time from 100 to 5000 ms");
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub(crate) struct MasterDeck {
    pub deck: u8,
    pub native_master: bool,
    pub on_air: bool,
    pub playing: bool,
}

#[derive(Default)]
pub(crate) struct MasterRouter {
    pub policy: MasterPolicy,
    pub selected: Option<u8>,
    pending: Option<(u8, Instant)>,
}

impl MasterRouter {
    pub fn reset(&mut self) {
        self.selected = None;
        self.pending = None;
    }

    pub fn pending_deck(&self) -> Option<u8> {
        self.pending.map(|(deck, _)| deck)
    }

    pub fn reconcile(&mut self, decks: &[MasterDeck], now: Instant) -> Option<u8> {
        fn unique(mut candidates: impl Iterator<Item = u8>) -> Option<u8> {
            let first = candidates.next()?;
            candidates.next().is_none().then_some(first)
        }

        let next = if let Some(deck) = self.policy.pinned_deck {
            decks
                .iter()
                .any(|source| source.deck == deck)
                .then_some(deck)
        } else if decks.iter().any(|source| source.native_master) {
            unique(
                decks
                    .iter()
                    .filter(|source| source.native_master)
                    .map(|source| source.deck),
            )
        } else if self.policy.on_air_fallback {
            unique(
                decks
                    .iter()
                    .filter(|source| source.on_air && source.playing)
                    .map(|source| source.deck),
            )
        } else {
            None
        };
        let Some(next) = next else {
            self.reset();
            return None;
        };
        if self.selected == Some(next) {
            return self.selected;
        }
        self.selected = None;
        if let Some((candidate, since)) = self.pending {
            if candidate == next {
                if now.saturating_duration_since(since)
                    >= Duration::from_millis(self.policy.settle_ms)
                {
                    self.selected = Some(next);
                    self.pending = None;
                }
                return self.selected;
            }
        }
        self.pending = Some((next, now));
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ambiguous_claims_revoke_immediately_and_new_master_must_settle() {
        let now = Instant::now();
        let at = |ms| now + Duration::from_millis(ms);
        let source = |deck| MasterDeck {
            deck,
            native_master: true,
            on_air: true,
            playing: true,
        };
        let mut router = MasterRouter::default();
        assert_eq!(router.reconcile(&[source(1)], at(0)), None);
        assert_eq!(router.reconcile(&[source(1)], at(250)), Some(1));
        assert_eq!(router.reconcile(&[source(1), source(2)], at(300)), None);
        assert_eq!(router.reconcile(&[source(2)], at(301)), None);
        assert_eq!(router.reconcile(&[source(2)], at(550)), None);
        assert_eq!(router.reconcile(&[source(2)], at(551)), Some(2));
        assert_eq!(router.reconcile(&[], at(552)), None);
    }

    #[test]
    fn fallback_stays_muted_during_blends_and_pin_never_falls_back() {
        let now = Instant::now();
        let at = |ms| now + Duration::from_millis(ms);
        let source = |deck| MasterDeck {
            deck,
            native_master: false,
            on_air: true,
            playing: true,
        };
        let mut router = MasterRouter::default();
        assert_eq!(router.reconcile(&[source(1)], at(0)), None);
        router.policy.on_air_fallback = true;
        assert_eq!(router.reconcile(&[source(1), source(2)], at(250)), None);
        assert_eq!(router.reconcile(&[source(2)], at(500)), None);
        assert_eq!(router.reconcile(&[source(2)], at(750)), Some(2));
        router.policy.pinned_deck = Some(1);
        assert_eq!(router.reconcile(&[source(2)], at(751)), None);
        assert_eq!(router.reconcile(&[source(2), source(1)], at(800)), None);
        assert_eq!(router.reconcile(&[source(2), source(1)], at(1050)), Some(1));
    }
}
