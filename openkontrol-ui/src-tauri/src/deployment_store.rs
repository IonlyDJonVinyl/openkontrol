use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use openkontrol_types::{
    cue::CueProject,
    graph::{GraphDocument, ModuleDefinition},
};
use serde::{Deserialize, Serialize};

use crate::master_router::MasterPolicy;

const MAX_BYTES: u64 = 8 * 1024 * 1024;
const VERSION: u8 = 1;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Deployment {
    pub document: GraphDocument,
    #[serde(default)]
    pub modules: Vec<ModuleDefinition>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct ShowSettings {
    cues: Option<CueProject>,
    master: MasterPolicy,
}

impl ShowSettings {
    fn validate(&self) -> Result<(), String> {
        if let Some(cues) = &self.cues {
            cues.validate().map_err(str::to_owned)?;
        }
        self.master.validate().map_err(str::to_owned)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct DeploymentRecord {
    version: u8,
    pub revision: u64,
    pub active: Option<Deployment>,
    pub previous: Option<Deployment>,
    #[serde(default)]
    pub cues: Option<CueProject>,
    #[serde(default)]
    pub master: MasterPolicy,
    #[serde(default)]
    previous_settings: Option<ShowSettings>,
}

impl Default for DeploymentRecord {
    fn default() -> Self {
        Self {
            version: VERSION,
            revision: 0,
            active: None,
            previous: None,
            cues: None,
            master: MasterPolicy::default(),
            previous_settings: None,
        }
    }
}

impl DeploymentRecord {
    pub fn replace(&self, active: Option<Deployment>) -> Result<Self, String> {
        Ok(Self {
            revision: self
                .revision
                .checked_add(1)
                .ok_or("Deployment revision limit reached")?,
            active,
            previous: self.active.clone().or_else(|| self.previous.clone()),
            previous_settings: if self.active.is_some() {
                Some(ShowSettings {
                    cues: self.cues.clone(),
                    master: self.master,
                })
            } else {
                self.previous_settings.clone()
            },
            ..self.clone()
        })
    }
    pub fn roll_back(&self) -> Result<Self, String> {
        let plan = self
            .previous
            .clone()
            .ok_or("There is no previous deployment")?;
        let mut record = self.replace(Some(plan))?;
        if let Some(settings) = &self.previous_settings {
            settings.validate()?;
            record.cues = settings.cues.clone();
            record.master = settings.master;
        }
        Ok(record)
    }
}

pub(crate) struct DeploymentStore {
    path: PathBuf,
    // Keep the profile lock until the runtime exits. A second window/process
    // cannot deploy or arm against another instance's live record.
    _lock: File,
}

impl DeploymentStore {
    pub fn open(directory: &Path) -> Result<Self, String> {
        fs::create_dir_all(directory)
            .map_err(|error| format!("Cannot create deployment profile: {error}"))?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join("deployed-graph.lock"))
            .map_err(|error| format!("Cannot open the deployment profile lock: {error}"))?;
        lock.try_lock().map_err(|error| {
            format!("Deployment profile is in use or cannot be locked: {error}")
        })?;
        Ok(Self {
            path: directory.join("deployed-graph.json"),
            _lock: lock,
        })
    }

    pub fn load(&self) -> Result<Option<DeploymentRecord>, String> {
        let file = match File::open(&self.path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("Cannot read the saved deployment: {error}")),
        };
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| format!("Cannot read the saved deployment: {error}"))?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err("Saved deployment is too large".into());
        }
        let record: DeploymentRecord = serde_json::from_slice(&bytes)
            .map_err(|error| format!("Saved deployment is unreadable: {error}"))?;
        if record.version != VERSION
            || (record.revision == 0 && (record.active.is_some() || record.previous.is_some()))
        {
            return Err("Unsupported saved deployment version or revision".into());
        }
        if let Some(cues) = &record.cues {
            cues.validate().map_err(str::to_owned)?;
        }
        record.master.validate().map_err(str::to_owned)?;
        if let Some(settings) = &record.previous_settings {
            settings.validate()?;
        }
        Ok(Some(record))
    }

    pub fn save(&self, record: &DeploymentRecord) -> Result<(), String> {
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        let bytes = serde_json::to_vec(record).map_err(|error| error.to_string())?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err("Deployment and rollback exceed the profile size limit".into());
        }
        let temporary = self.path.with_file_name(format!(
            ".deployed-graph-{}-{}.tmp",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed),
        ));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(|error| format!("Cannot stage the deployment: {error}"))?;
        let staged = file.write_all(&bytes).and_then(|()| file.sync_all());
        drop(file);
        let result = staged.and_then(|()| fs::rename(&temporary, &self.path));
        if let Err(error) = result {
            let _ = fs::remove_file(&temporary);
            return Err(format!("Cannot commit the saved deployment: {error}"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn replacing_and_stopping_survive_reopen_and_exclude_second_owner() {
        let directory = std::env::temp_dir().join(format!(
            "openkontrol-deployment-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let first = DeploymentStore::open(&directory).unwrap();
        assert!(first.load().unwrap().is_none());
        assert!(DeploymentStore::open(&directory).is_err());
        let graph = Deployment {
            document: GraphDocument {
                version: 2,
                id: "valid".into(),
                nodes: vec![],
                edges: vec![],
            },
            modules: vec![],
        };
        let running = DeploymentRecord::default().replace(Some(graph)).unwrap();
        first.save(&running).unwrap();
        first.save(&running.replace(None).unwrap()).unwrap();
        drop(first);
        let next = DeploymentStore::open(&directory).unwrap();
        let archived = next.load().unwrap().unwrap();
        assert_eq!(archived.revision, 2);
        assert!(archived.active.is_none());
        assert_eq!(archived.previous.unwrap().document.id, "valid");
        fs::write(&next.path, b"{").unwrap();
        assert!(next.load().is_err());
        drop(next);
        fs::remove_file(directory.join("deployed-graph.json")).unwrap();
        fs::remove_file(directory.join("deployed-graph.lock")).unwrap();
        fs::remove_dir(&directory).unwrap();
    }
}
