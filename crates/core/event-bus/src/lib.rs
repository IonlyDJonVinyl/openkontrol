use openkontrol_types::events::SystemEvent;
use std::collections::HashMap;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};
use std::time::Instant;
use tokio::sync::broadcast;
use tracing::{debug, info, trace};

type Handler = Arc<dyn Fn(SystemEvent) + Send + Sync + 'static>;
type PublishedEvent = (Instant, SystemEvent);

#[derive(Clone, Debug, PartialEq, Eq)]
enum EventFilter {
    All,
    Exact(String),
    Prefix(String),
}

impl EventFilter {
    fn parse(pattern: &str) -> Self {
        match pattern {
            "*" => Self::All,
            p if p.ends_with(".*") => Self::Prefix(p.trim_end_matches(".*").to_string()),
            p => Self::Exact(p.to_string()),
        }
    }

    fn matches(&self, event_type: &str) -> bool {
        match self {
            Self::All => true,
            Self::Exact(exact) => exact == event_type,
            Self::Prefix(prefix) => {
                event_type == prefix
                    || event_type
                        .strip_prefix(prefix)
                        .map(|rest| rest.starts_with('.'))
                        .unwrap_or(false)
            }
        }
    }
}

/// A broadcast subscription with a topic filter applied on receive.
///
/// The filter lives here rather than in the sender because every service needs
/// its own view of the same stream. Before this, the pattern argument was
/// ignored and every subscriber woke for every event, which made `deck.*` and
/// `beat.*` misleading and wasted wakeups on the high-rate status path.
pub struct Subscription {
    rx: broadcast::Receiver<PublishedEvent>,
    filter: EventFilter,
    skipped_deliveries: Arc<AtomicU64>,
}

impl Subscription {
    /// Establish a fresh event boundary without blocking publishers.
    pub fn discard_pending(&mut self) {
        self.rx = self.rx.resubscribe();
    }

    pub async fn recv(&mut self) -> Result<SystemEvent, broadcast::error::RecvError> {
        loop {
            match self.rx.recv().await {
                Ok((_, event)) => {
                    if self.filter.matches(event.event_type()) {
                        return Ok(event);
                    }
                }
                Err(err @ broadcast::error::RecvError::Lagged(count)) => {
                    self.skipped_deliveries.fetch_add(count, Ordering::Relaxed);
                    tracing::warn!(filter = ?self.filter, count, "Event subscription lagged");
                    return Err(err);
                }
                Err(err) => return Err(err),
            }
        }
    }

    /// Reads only the events queued at the start of this call. The recorder
    /// uses this boundary to finish a capture without missing a queued lag.
    pub fn drain_pending(&mut self, mut receive: impl FnMut(Result<(Instant, SystemEvent), u64>)) {
        use broadcast::error::TryRecvError;
        let mut pending = self.rx.len();
        while pending > 0 {
            match self.rx.try_recv() {
                Ok((at, event)) => {
                    pending -= 1;
                    if self.filter.matches(event.event_type()) {
                        receive(Ok((at, event)));
                    }
                }
                Err(TryRecvError::Lagged(count)) => {
                    self.skipped_deliveries.fetch_add(count, Ordering::Relaxed);
                    pending = pending.saturating_sub(usize::try_from(count).unwrap_or(usize::MAX));
                    receive(Err(count));
                }
                Err(TryRecvError::Empty | TryRecvError::Closed) => break,
            }
        }
    }
}

#[derive(Clone)]
pub struct EventBus {
    tx: broadcast::Sender<PublishedEvent>,
    skipped_deliveries: Arc<AtomicU64>,
    handlers: Arc<parking_lot::RwLock<HashMap<String, Vec<Handler>>>>,
}

impl EventBus {
    pub fn new(capacity: usize) -> Self {
        let (tx, _) = broadcast::channel(capacity);
        Self {
            tx,
            skipped_deliveries: Arc::new(AtomicU64::new(0)),
            handlers: Arc::new(parking_lot::RwLock::new(HashMap::new())),
        }
    }

    pub fn publish(&self, event: SystemEvent) {
        let event_type = event.event_type().to_string();
        // Status packets and beat ticks arrive many times per second; at info
        // this single line wrote hundreds of MB of logs. It is diagnostic
        // detail, not an operational milestone.
        trace!("Event published: {}", event_type);

        if let Err(e) = self.tx.send((Instant::now(), event.clone())) {
            debug!("No subscribers for event {}: {}", event_type, e);
        }

        let callbacks = self.handlers.read().get(&event_type).cloned();
        if let Some(callbacks) = callbacks {
            for handler in callbacks {
                handler(event.clone());
            }
        }
    }

    /// `"*"` for everything, `"deck.*"` for a topic prefix, or an exact
    /// dotted event type such as `"deck.trackLoaded"`.
    pub fn subscribe(&self, pattern: &str) -> Subscription {
        Subscription {
            rx: self.tx.subscribe(),
            filter: EventFilter::parse(pattern),
            skipped_deliveries: self.skipped_deliveries.clone(),
        }
    }

    /// Sum of skipped deliveries reported by receivers, before topic filtering.
    pub fn skipped_deliveries(&self) -> u64 {
        self.skipped_deliveries.load(Ordering::Relaxed)
    }

    pub fn on<F>(&self, event_type: &str, handler: F)
    where
        F: Fn(SystemEvent) + Send + Sync + 'static,
    {
        let mut handlers = self.handlers.write();
        handlers
            .entry(event_type.to_string())
            .or_default()
            .push(Arc::new(handler));
        info!("Handler registered for event: {}", event_type);
    }
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new(1024)
    }
}

pub trait EventHandler: Send + Sync {
    fn handle(&self, event: SystemEvent);
    fn event_types(&self) -> Vec<&'static str>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn broadcast_subscriber_receives_published_event() {
        let bus = EventBus::new(16);
        let mut rx = bus.subscribe("service.ready");
        bus.publish(SystemEvent::ServiceReady {
            name: "discovery".into(),
        });
        let got = rx.recv().await.expect("event delivered");
        assert!(matches!(got, SystemEvent::ServiceReady { name } if name == "discovery"));
    }

    #[tokio::test]
    async fn discard_pending_starts_at_a_fresh_event_boundary() {
        let bus = EventBus::new(16);
        let mut rx = bus.subscribe("service.ready");
        bus.publish(SystemEvent::ServiceReady {
            name: "before".into(),
        });
        rx.discard_pending();
        bus.publish(SystemEvent::ServiceReady {
            name: "after".into(),
        });
        assert!(
            matches!(rx.recv().await, Ok(SystemEvent::ServiceReady { name }) if name == "after")
        );
    }

    #[test]
    fn on_handler_fires_for_matching_event_type_only() {
        let bus = EventBus::new(16);
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = hits.clone();
        bus.on("service.ready", move |_| {
            hits_clone.fetch_add(1, Ordering::SeqCst);
        });
        bus.publish(SystemEvent::Shutdown); // different type: must not fire
        bus.publish(SystemEvent::ServiceReady {
            name: "timing-engine".into(),
        });
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn prefix_filter_skips_other_topics() {
        let bus = EventBus::new(16);
        let mut rx = bus.subscribe("deck.*");
        bus.publish(SystemEvent::ServiceReady {
            name: "not-a-deck".into(),
        });
        bus.publish(SystemEvent::DeckPositionUpdate {
            player: 2,
            position_seconds: 12.5,
            source: None,
            native: false,
            details: None,
        });
        let got = rx.recv().await.expect("deck event delivered");
        assert!(matches!(
            got,
            SystemEvent::DeckPositionUpdate { player: 2, .. }
        ));
    }

    #[test]
    fn callback_can_register_another_callback() {
        let bus = EventBus::new(16);
        let weak = Arc::downgrade(&bus.handlers);
        bus.on("service.ready", move |_| {
            weak.upgrade()
                .unwrap()
                .write()
                .entry("nested".into())
                .or_default();
        });
        bus.publish(SystemEvent::ServiceReady {
            name: "test".into(),
        });
        assert!(bus.handlers.read().contains_key("nested"));
    }

    #[tokio::test]
    async fn slow_subscriber_counts_skipped_deliveries_without_blocking_other_readers() {
        let bus = EventBus::new(2);
        let mut slow = bus.subscribe("*");
        let mut fast = bus.subscribe("*");
        for _ in 0..64 {
            bus.publish(SystemEvent::Shutdown);
            assert!(matches!(fast.recv().await, Ok(SystemEvent::Shutdown)));
        }
        assert!(matches!(
            slow.recv().await,
            Err(broadcast::error::RecvError::Lagged(62))
        ));
        assert_eq!(bus.skipped_deliveries(), 62);
        assert!(matches!(slow.recv().await, Ok(SystemEvent::Shutdown)));
    }
}
