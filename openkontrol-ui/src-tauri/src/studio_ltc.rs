use std::{sync::Arc, time::Instant};

use openkontrol_smpte_api::{ChaseSource, SmpteApi, StudioLtcSource};
use openkontrol_types::events::SystemEvent;
use openkontrol_types::graph::{ltc_binding, GraphDocument, RuntimeFrame, Signal};

struct Lease {
    service: Arc<SmpteApi>,
    source: Arc<StudioLtcSource>,
    device: String,
    rate: String,
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.source.clear();
        if let Err(error) = self.service.stop_studio(&self.source) {
            tracing::warn!(%error, "Could not release graph LTC output");
        }
    }
}

pub(crate) struct StudioLtc {
    node: String,
    chase: Option<ChaseSource>,
    lease: Arc<Lease>,
}

impl StudioLtc {
    pub(crate) fn prepare(
        document: &GraphDocument,
        prior: Option<&Self>,
        smpte: Option<&Arc<SmpteApi>>,
    ) -> Result<Option<Self>, String> {
        let Some((node, binding)) = document
            .nodes
            .iter()
            .find_map(|node| ltc_binding(node).map(|binding| (node, binding)))
        else {
            return Ok(None);
        };
        let lease = if let Some(prior) = prior {
            if prior.lease.device != binding.device || prior.lease.rate != binding.frame_rate {
                return Err("Stop the running graph while disarmed before changing the LTC device or frame rate".into());
            }
            prior.lease.clone()
        } else {
            let service = smpte.ok_or("LTC is disabled in bridge settings")?.clone();
            let source = Arc::new(StudioLtcSource::default());
            let device = binding.device.to_owned();
            let rate = binding.frame_rate.to_owned();
            service
                .start_studio(device.clone(), rate.clone(), source.clone())
                .map_err(|error| error.to_string())?;
            Arc::new(Lease {
                service,
                source,
                device,
                rate,
            })
        };
        Ok(Some(Self {
            node: node.id.clone(),
            chase: binding
                .deck
                .map(|(deck, native)| ChaseSource::new(deck, native)),
            lease,
        }))
    }

    pub(crate) fn clear(&self) {
        if let Some(chase) = &self.chase {
            chase.clear();
        }
        self.lease.source.clear();
    }

    pub(crate) fn observe_deck(
        &self,
        event: &SystemEvent,
        now: Instant,
        epoch: u64,
    ) -> Result<(), String> {
        let Some(chase) = &self.chase else {
            return Ok(());
        };
        chase.observe(event.clone(), now);
        if let Some((position, speed, timestamp)) = chase.recent_sample(now) {
            self.lease
                .source
                .publish_speed_at(position, speed, timestamp, epoch, now)
                .map_err(|error| error.to_string())
        } else {
            self.lease.source.clear();
            Ok(())
        }
    }

    pub(crate) fn publish(
        &self,
        frame: &RuntimeFrame,
        now: Instant,
        epoch: Option<u64>,
    ) -> Result<(), String> {
        if !self.lease.service.studio_ready(&self.lease.source) {
            return Err(format!(
                "LTC audio stream for {} stopped",
                self.lease.device
            ));
        }
        for change in &frame.changes {
            if change.port.node != self.node || change.port.socket != "out" {
                continue;
            }
            match (&change.after, epoch) {
                (Some(Signal::Number(seconds)), Some(epoch)) => {
                    self.lease
                        .source
                        .publish(*seconds, now, epoch)
                        .map_err(|error| error.to_string())?;
                }
                _ => self.clear(),
            }
        }
        Ok(())
    }
}
