use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, TimeDelta, Utc};
use tokio::io::AsyncWriteExt;
use tokio::sync::{Mutex, Notify};
use tracing::info;

use openkontrol_event_bus::{EventBus, Subscription};
use openkontrol_types::events::SystemEvent;

const MAX_FILE_BYTES: usize = 64 * 1024 * 1024;
const ARCHIVE_VERSION: u8 = 1;
const ARCHIVE_OVERHEAD: usize = 128;

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct RecordedEvent {
    pub timestamp: chrono::DateTime<chrono::Utc>,
    pub event: SystemEvent,
}

#[derive(Clone, Copy, Default, serde::Serialize)]
pub struct CaptureStatus {
    pub active: bool,
    pub events: usize,
    pub missed_events: u64,
    pub size_limit_reached: bool,
}

#[derive(serde::Serialize)]
pub struct CaptureSaved {
    pub filename: String,
    pub status: CaptureStatus,
}

#[derive(Default)]
struct Capture {
    status: CaptureStatus,
    clock: Option<(Instant, DateTime<Utc>)>,
    events: Vec<u8>,
    subscription: Option<Subscription>,
    last_event: Option<Instant>,
}

impl Capture {
    fn miss(&mut self, count: u64) {
        if self.status.active {
            self.status.missed_events = self.status.missed_events.saturating_add(count);
        }
    }

    fn push(&mut self, event: SystemEvent, at: Instant, max_bytes: usize) {
        let Some((started, wall_clock)) = self.clock.filter(|_| self.status.active) else {
            return;
        };
        // Publishers can enqueue concurrently. Keep bus order even if a
        // thread was interrupted between taking its timestamp and publishing.
        let at = at.max(self.last_event.unwrap_or(started));
        self.last_event = Some(at);
        let timestamp = wall_clock
            + TimeDelta::from_std(at.saturating_duration_since(started)).unwrap_or_default();
        let Ok(encoded) = serde_json::to_vec(&RecordedEvent { timestamp, event }) else {
            self.miss(1);
            return;
        };
        let separator = usize::from(!self.events.is_empty());
        if self.events.len() + separator + encoded.len() + ARCHIVE_OVERHEAD > max_bytes {
            self.status.active = false;
            self.status.size_limit_reached = true;
            return;
        }
        if separator != 0 {
            self.events.push(b',');
        }
        self.events.extend(encoded);
        self.status.events += 1;
    }

    fn drain(&mut self) {
        let Some(mut subscription) = self.subscription.take() else {
            return;
        };
        subscription.drain_pending(|received| match received {
            Ok((at, event)) => self.push(event, at, MAX_FILE_BYTES),
            Err(count) => {
                self.miss(count);
                tracing::warn!(count, "Recording missed events");
            }
        });
        if self.status.active {
            self.subscription = Some(subscription);
        }
    }
}

#[derive(serde::Deserialize)]
struct SavedRecording {
    version: u8,
    missed_events: u64,
    events: Vec<RecordedEvent>,
}

pub struct RecordingService {
    event_bus: EventBus,
    capture: Arc<Mutex<Capture>>,
    started: Arc<Notify>,
    recording_dir: PathBuf,
}

impl RecordingService {
    pub fn new(event_bus: EventBus, recording_dir: PathBuf) -> Self {
        Self {
            event_bus,
            capture: Arc::new(Mutex::new(Capture::default())),
            started: Arc::new(Notify::new()),
            recording_dir,
        }
    }

    pub async fn start(&self) {
        let capture = self.capture.clone();
        let started = Arc::clone(&self.started);

        tokio::spawn(async move {
            loop {
                started.notified().await;
                let mut poll = tokio::time::interval(Duration::from_millis(8));
                poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                loop {
                    poll.tick().await;
                    let mut capture = capture.lock().await;
                    if !capture.status.active {
                        break;
                    }
                    capture.drain();
                }
            }
        });
    }

    pub async fn is_recording(&self) -> bool {
        self.status().await.active
    }

    pub async fn status(&self) -> CaptureStatus {
        self.capture.lock().await.status
    }

    pub async fn start_recording(&self) -> Result<(), anyhow::Error> {
        let mut capture = self.capture.lock().await;
        if capture.status.active {
            return Ok(());
        }
        anyhow::ensure!(
            capture.events.is_empty(),
            "Save the pending recording before starting another"
        );
        *capture = Capture {
            status: CaptureStatus {
                active: true,
                ..CaptureStatus::default()
            },
            clock: Some((Instant::now(), Utc::now())),
            subscription: Some(self.event_bus.subscribe("*")),
            ..Capture::default()
        };
        self.started.notify_one();
        info!("Recording started");
        Ok(())
    }

    pub async fn stop_recording(&self) -> Result<CaptureSaved, anyhow::Error> {
        let mut capture = self.capture.lock().await;
        capture.drain();
        capture.status.active = false;
        capture.subscription = None;
        anyhow::ensure!(!capture.events.is_empty(), "No events recorded");
        let timestamp = Utc::now().format("%Y%m%d_%H%M%S_%f").to_string();
        let filename = format!("recording_{}.json", timestamp);
        let path = self.recording_dir.join(&filename);
        let temporary = path.with_extension("json.partial");
        let header = format!(
            "{{\"version\":{ARCHIVE_VERSION},\"missed_events\":{},\"size_limit_reached\":{},\"events\":[",
            capture.status.missed_events, capture.status.size_limit_reached,
        );
        tokio::fs::create_dir_all(&self.recording_dir).await?;
        let mut file = tokio::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temporary)
            .await?;
        let write = async {
            file.write_all(header.as_bytes()).await?;
            file.write_all(&capture.events).await?;
            file.write_all(b"]}").await?;
            file.sync_all().await
        }
        .await;
        drop(file);
        if let Err(error) = write {
            let _ = tokio::fs::remove_file(&temporary).await;
            return Err(error.into());
        }
        if let Err(error) = tokio::fs::rename(&temporary, &path).await {
            let _ = tokio::fs::remove_file(&temporary).await;
            return Err(error.into());
        }
        let status = capture.status;
        *capture = Capture::default();
        info!(
            events = status.events,
            missed = status.missed_events,
            "Recording saved to {}",
            path.display()
        );
        Ok(CaptureSaved { filename, status })
    }

    /// Rehearsal emits to a dedicated consumer. It never publishes on the live bus.
    pub async fn replay(
        &self,
        filename: &str,
        rehearsal: tokio::sync::mpsc::Sender<RecordedEvent>,
    ) -> anyhow::Result<()> {
        let events = self.read_recording(filename).await?;
        info!("Replaying {} events from {}", events.len(), filename);
        deliver_rehearsal(events, rehearsal).await;
        Ok(())
    }

    pub async fn read_recording(&self, filename: &str) -> anyhow::Result<Vec<RecordedEvent>> {
        anyhow::ensure!(
            filename.starts_with("recording_")
                && filename.ends_with(".json")
                && std::path::Path::new(filename)
                    .file_name()
                    .is_some_and(|name| name == filename),
            "Invalid recording name"
        );
        let root = tokio::fs::canonicalize(&self.recording_dir).await?;
        let path = tokio::fs::canonicalize(root.join(filename)).await?;
        anyhow::ensure!(
            path.parent() == Some(root.as_path()),
            "Recording is outside the rehearsal directory"
        );
        anyhow::ensure!(
            tokio::fs::metadata(&path).await?.len() <= MAX_FILE_BYTES as u64,
            "Recording exceeds 64 MiB"
        );
        let content = tokio::fs::read(path).await?;
        if content
            .iter()
            .copied()
            .find(|byte| !byte.is_ascii_whitespace())
            == Some(b'[')
        {
            return Ok(serde_json::from_slice(&content)?);
        }
        let recording: SavedRecording = serde_json::from_slice(&content)?;
        anyhow::ensure!(
            recording.version == ARCHIVE_VERSION,
            "Unsupported recording version"
        );
        anyhow::ensure!(
            recording.missed_events == 0,
            "Recording missed {} events. Make a complete recording for rehearsal.",
            recording.missed_events
        );
        Ok(recording.events)
    }

    pub fn list_recordings(&self) -> Result<Vec<String>, anyhow::Error> {
        let mut recordings = Vec::new();
        if self.recording_dir.exists() {
            for entry in fs::read_dir(&self.recording_dir)? {
                let entry = entry?;
                if let Some(name) = entry
                    .file_name()
                    .to_str()
                    .filter(|name| name.starts_with("recording_") && name.ends_with(".json"))
                {
                    if entry.file_type()?.is_file() {
                        recordings.push(name.to_string());
                    }
                }
            }
        }
        recordings.sort_unstable_by(|a, b| b.cmp(a));
        Ok(recordings)
    }
}

async fn deliver_rehearsal(
    events: Vec<RecordedEvent>,
    rehearsal: tokio::sync::mpsc::Sender<RecordedEvent>,
) {
    let started = tokio::time::Instant::now();
    let first = events.first().map(|record| record.timestamp);
    let Some(first) = first else { return };
    for recorded in events {
        let delay = (recorded.timestamp - first).to_std().unwrap_or_default();
        let Some(deadline) = started.checked_add(delay) else {
            return;
        };
        tokio::select! {
            _ = rehearsal.closed() => return,
            _ = tokio::time::sleep_until(deadline) => {},
        }
        if rehearsal.send(recorded).await.is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn save_drains_pending_loss_and_retains_capture_on_write_failure() {
        let directory =
            std::env::temp_dir().join(format!("openkontrol-capture-{}", uuid::Uuid::new_v4()));
        fs::write(&directory, "obstructed directory").unwrap();
        let bus = EventBus::new(1);
        let service = RecordingService::new(bus.clone(), directory.clone());
        service.start_recording().await.unwrap();
        for _ in 0..4 {
            bus.publish(SystemEvent::Shutdown);
        }
        assert!(service.stop_recording().await.is_err());
        let pending = service.status().await;
        assert!(!pending.active);
        assert_eq!((pending.events, pending.missed_events), (1, 3));
        assert!(service.start_recording().await.is_err());

        fs::remove_file(&directory).unwrap();
        let saved = service.stop_recording().await.unwrap();
        assert_eq!(saved.status.missed_events, 3);
        assert_eq!(
            service.list_recordings().unwrap(),
            vec![saved.filename.clone()]
        );
        let failure = service.read_recording(&saved.filename).await.unwrap_err();
        assert!(failure.to_string().contains("missed 3 events"));
        assert_eq!(service.status().await.events, 0);

        let legacy = directory.join("recording_legacy.json");
        fs::write(&legacy, "[]").unwrap();
        assert!(service
            .read_recording("recording_legacy.json")
            .await
            .unwrap()
            .is_empty());
        fs::remove_file(legacy).unwrap();
        fs::remove_file(directory.join(saved.filename)).unwrap();
        fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn size_limit_keeps_the_complete_prefix_and_timestamps_follow_bus_order() {
        let now = Instant::now();
        let mut capture = Capture {
            status: CaptureStatus {
                active: true,
                ..CaptureStatus::default()
            },
            clock: Some((now, Utc::now())),
            ..Capture::default()
        };
        capture.push(
            SystemEvent::Shutdown,
            now + Duration::from_millis(10),
            MAX_FILE_BYTES,
        );
        capture.push(SystemEvent::Shutdown, now, MAX_FILE_BYTES);
        let accepted_bytes = capture.events.len();
        capture.push(
            SystemEvent::Shutdown,
            now,
            accepted_bytes + ARCHIVE_OVERHEAD,
        );
        assert_eq!(capture.events.len(), accepted_bytes);
        assert_eq!(capture.status.events, 2);
        assert!(!capture.status.active);
        assert!(capture.status.size_limit_reached);
        let mut array = vec![b'['];
        array.extend(&capture.events);
        array.push(b']');
        let events: Vec<RecordedEvent> = serde_json::from_slice(&array).unwrap();
        assert_eq!(events[0].timestamp, events[1].timestamp);
    }

    #[tokio::test]
    async fn rehearsal_uses_recorded_order_and_a_dedicated_receiver() {
        let now = Utc::now();
        let (tx, mut rx) = tokio::sync::mpsc::channel(2);
        deliver_rehearsal(
            vec![
                RecordedEvent {
                    timestamp: now,
                    event: SystemEvent::ServiceReady {
                        name: "first".into(),
                    },
                },
                RecordedEvent {
                    timestamp: now,
                    event: SystemEvent::Shutdown,
                },
            ],
            tx,
        )
        .await;
        assert!(matches!(
            rx.recv().await.unwrap().event,
            SystemEvent::ServiceReady { .. }
        ));
        assert!(matches!(
            rx.recv().await.unwrap().event,
            SystemEvent::Shutdown
        ));
    }
}
