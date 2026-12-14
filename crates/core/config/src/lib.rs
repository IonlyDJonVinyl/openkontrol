use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default = "show_arm_default")]
    pub require_show_arm: bool,
    pub network: NetworkConfig,
    pub api: ApiConfig,
    pub osc: OscConfig,
    pub midi: MidiConfig,
    #[serde(default)]
    pub smpte: SmpteConfig,
    pub plugin: PluginConfig,
    pub logging: LoggingConfig,
    pub storage: StorageConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetworkConfig {
    pub discovery_port: u16,
    pub heartbeat_timeout_ms: u64,
    pub scan_interval_ms: u64,
    pub bind_address: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiConfig {
    pub rest_port: u16,
    pub websocket_port: u16,
    pub cors_origins: Vec<String>,
    /// Interface the REST/WebSocket servers bind to. Defaults to loopback:
    /// this is a desktop instrument first, and opening the control API to the
    /// LAN (including POST /smpte/start) must be an explicit decision.
    #[serde(default = "default_api_bind")]
    pub bind_address: String,
}

fn default_api_bind() -> String {
    "127.0.0.1".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OscConfig {
    pub enabled: bool,
    pub port: u16,
    pub destinations: Vec<OscDestination>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OscDestination {
    pub host: String,
    pub port: u16,
    pub template: Option<String>,
    #[serde(default)]
    pub standby: Option<OscStandby>,
    #[serde(default)]
    pub graph: Option<openkontrol_types::routing::RouteGraph>,
    #[serde(default)]
    pub source_deck: Option<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OscStandby {
    pub host: String,
    pub port: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MidiConfig {
    pub enabled: bool,
    #[serde(default)]
    pub graph: Option<openkontrol_types::routing::RouteGraph>,
    pub output_port_name: Option<String>,
    #[serde(default)]
    pub source_deck: Option<u8>,
    pub clock_enabled: bool,
}

impl MidiConfig {
    pub fn route_source(&self) -> Result<Option<u8>, &'static str> {
        match (&self.graph, self.source_deck) {
            (Some(_), Some(_)) => Err("Use either graph or source_deck for MIDI"),
            (Some(graph), None) => graph.compile_midi().map(Some),
            (None, deck) => Ok(deck),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SmpteConfig {
    #[serde(default)]
    pub simulator_graph: Option<openkontrol_types::routing::RouteGraph>,
    #[serde(default)]
    pub native_graph: Option<openkontrol_types::routing::RouteGraph>,
    /// Master switch - when false, no /smpte routes or generator are created at all.
    pub enabled: bool,
    /// If true, the generator starts playing audio immediately at daemon boot.
    /// Default is false: SMPTE must always be started explicitly (REST POST /smpte/start
    /// or the UI), never on its own, since it drives a live audio output.
    pub auto_start: bool,
    /// Output audio device name (as reported by GET /smpte/devices). None = system default.
    pub device: Option<String>,
    /// One of "24", "25", "29.97", "30". Defaults to "25" (EBU, matches most EU show control).
    pub frame_rate: String,
}

impl Default for SmpteConfig {
    fn default() -> Self {
        Self {
            simulator_graph: None,
            native_graph: None,
            enabled: true,
            auto_start: false,
            device: None,
            frame_rate: "25".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginConfig {
    pub enabled: bool,
    pub plugin_dirs: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoggingConfig {
    pub level: String,
    pub file: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageConfig {
    pub db_path: String,
    pub recording_dir: String,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            require_show_arm: true,
            network: NetworkConfig {
                discovery_port: 50000,
                heartbeat_timeout_ms: 5000,
                scan_interval_ms: 2000,
                bind_address: "0.0.0.0".to_string(),
            },
            api: ApiConfig {
                rest_port: 8080,
                websocket_port: 8081,
                cors_origins: vec!["*".to_string()],
                bind_address: default_api_bind(),
            },
            osc: OscConfig {
                enabled: true,
                port: 9000,
                destinations: vec![],
            },
            midi: MidiConfig {
                enabled: true,
                graph: None,
                output_port_name: None,
                source_deck: None,
                clock_enabled: false,
            },
            smpte: SmpteConfig::default(),
            plugin: PluginConfig {
                enabled: true,
                plugin_dirs: vec!["./plugins".to_string()],
            },
            logging: LoggingConfig {
                level: "info".to_string(),
                file: None,
            },
            storage: StorageConfig {
                db_path: "./data/openkontrol.db".to_string(),
                recording_dir: "./data/recordings".to_string(),
            },
        }
    }
}

fn show_arm_default() -> bool {
    true
}

impl AppConfig {
    pub fn effective_show_arm(&self, production: bool) -> bool {
        production || self.require_show_arm
    }

    pub fn load(path: impl AsRef<std::path::Path>) -> Result<Self, anyhow::Error> {
        let content = std::fs::read_to_string(path)?;
        let config: AppConfig = serde_json::from_str(&content)?;
        Ok(config)
    }

    pub fn save(&self, path: &str) -> Result<(), anyhow::Error> {
        let content = serde_json::to_string_pretty(self)?;
        std::fs::write(path, content)?;
        Ok(())
    }
}

#[cfg(test)]
mod routing_tests {
    use super::*;
    use openkontrol_types::routing::RouteDecision;

    #[test]
    fn restores_secure_default_for_legacy_configs_and_blocks_production_bypass() {
        let mut config = serde_json::to_value(AppConfig::default()).unwrap();
        config.as_object_mut().unwrap().remove("require_show_arm");
        let migrated: AppConfig = serde_json::from_value(config).unwrap();
        assert!(migrated.require_show_arm);
        let override_config = AppConfig {
            require_show_arm: false,
            ..migrated
        };
        assert!(override_config.effective_show_arm(true));
        assert!(!override_config.effective_show_arm(false));
    }

    #[test]
    fn old_destination_and_typed_graph_can_both_be_loaded() {
        let legacy: OscDestination =
            serde_json::from_str(r#"{"host":"127.0.0.1","port":9000,"source_deck":2}"#).unwrap();
        assert_eq!(legacy.source_deck, Some(2));
        assert!(legacy.graph.is_none());

        let destination: OscDestination = serde_json::from_str(
            r#"{
          "host":"127.0.0.1","port":9001,
          "graph":{
            "version":1,
            "nodes":[{"id":1,"kind":"deck_input","deck":2},
                     {"id":7,"kind":"require_on_air"},
                     {"id":3,"kind":"osc_output"}],
            "edges":[{"from":1,"to":7},{"from":7,"to":3}]
          }
        }"#,
        )
        .unwrap();
        let graph = destination.graph.unwrap();
        let route = graph.compile_osc().unwrap();
        assert_eq!(
            route.decide(2, None, false),
            RouteDecision::OnAirUnconfirmed
        );
        assert_eq!(route.decide(2, Some(true), false), RouteDecision::Deliver);
    }
}
