#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

//! OpenKontrol desktop application.
//!
//! This is the whole program in one process: it starts the same engines and
//! output APIs the headless daemon runs (discovery, deck state, beat/timing,
//! metadata, waveform, recording, REST/WebSocket/OSC/MIDI, and the
//! SMPTE LTC generator) on a background tokio runtime, then opens the UI window
//! on top of them. No separate daemon needs to be launched.

mod deployment_store;
mod graph_studio;
mod master_router;
mod native_cues;
mod resolume_feedback;
mod startup_routes;
mod studio_ltc;
mod studio_midi;
mod studio_osc;
mod updates;

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

use dashmap::DashMap;
use tracing::{error, info};
use tracing_subscriber::EnvFilter;

use openkontrol_config::AppConfig;
use openkontrol_event_bus::EventBus;
use openkontrol_types::deck::DeckState;
use openkontrol_types::device::DeviceInfo;
use openkontrol_types::link_health::LinkHealth;
use openkontrol_types::outputs::{OutputChannel, OutputsInfo};
use openkontrol_types::timing::TimingState;
use openkontrol_types::track::TrackInfoExt;
use openkontrol_types::{
    analysis::TrackAnalysis,
    cue::{CueProject, Uuid},
};

use openkontrol_beat_engine::BeatEngine;
use openkontrol_deck_state::DeckStateEngine;
use openkontrol_discovery::DiscoveryService;
use openkontrol_metadata_engine::MetadataEngine;
use openkontrol_midi_api::MidiApi;
use openkontrol_osc_api::OscApi;
use openkontrol_recording::RecordingService;
use openkontrol_rest_api::RestApi;
use openkontrol_smpte_api::SmpteApi;
use openkontrol_timing_engine::TimingEngine;
use openkontrol_waveform_engine::rekordbox::{DeviceLibrary, ExportTrack};
use openkontrol_waveform_engine::WaveformEngine;
use openkontrol_websocket_api::WebSocketApi;

/// Shared handles the UI layer can reach for directly (as opposed to over the
/// local REST API). SMPTE lives here because start/stop must be an explicit,
/// user-driven action from the window.
type BridgeIssues = Arc<DashMap<String, String>>;

struct UiState {
    export: Mutex<Option<(Uuid, Arc<DeviceLibrary>)>>,
    issues: BridgeIssues,
    ports: BridgePorts,
    smpte: Option<Arc<SmpteApi>>,
    recording: Arc<RecordingService>,
    osc: Arc<OscApi>,
    studio: Arc<graph_studio::GraphStudio>,
    show: Arc<openkontrol_types::show::ShowGate>,
    startup_update: updates::StartupUpdate,
}

#[tauri::command]
async fn available_startup_update(
    state: tauri::State<'_, UiState>,
) -> Result<Option<updates::AvailableUpdate>, String> {
    Ok(state.startup_update.clone().available().await)
}

#[tauri::command]
async fn download_startup_update(
    app: tauri::AppHandle,
    state: tauri::State<'_, UiState>,
    installer: String,
) -> Result<(), String> {
    use tauri::Manager;

    let update = state
        .startup_update
        .clone()
        .available()
        .await
        .ok_or("No update available")?;
    let download = update
        .downloads
        .iter()
        .find(|download| download.name == installer)
        .ok_or("Installer unavailable for this release")?;
    let _guard = state
        .show
        .begin_handover()
        .map_err(|_| "Disarm the show before opening an update")?;
    tauri::api::shell::open(&app.shell_scope(), &download.url, None)
        .map_err(|error| error.to_string())
}

#[derive(Clone, serde::Serialize)]
struct BridgePorts {
    rest: u16,
    websocket: u16,
}

#[tauri::command]
fn bridge_ports(state: tauri::State<'_, UiState>) -> BridgePorts {
    state.ports.clone()
}

#[tauri::command]
fn bridge_issues(state: tauri::State<'_, UiState>) -> std::collections::BTreeMap<String, String> {
    state
        .issues
        .iter()
        .map(|issue| (issue.key().clone(), issue.value().clone()))
        .collect()
}

#[derive(serde::Serialize)]
struct SmpteInfo {
    running: bool,
    timecode: Option<String>,
    frame_rate: Option<String>,
    device: Option<String>,
    simulator_deck: Option<u8>,
    native_deck: Option<u8>,
    signal_active: bool,
    studio: bool,
    audio: Option<openkontrol_smpte_api::AudioDiagnostics>,
}

#[tauri::command]
fn smpte_status(state: tauri::State<'_, UiState>) -> Result<SmpteInfo, String> {
    let smpte = state.smpte.as_ref().ok_or("SMPTE is disabled")?;
    let s = smpte.status();
    Ok(SmpteInfo {
        running: s.running,
        timecode: s.timecode,
        frame_rate: s.frame_rate,
        device: s.device,
        simulator_deck: s.simulator_deck,
        native_deck: s.native_deck,
        signal_active: s.signal_active,
        studio: s.studio,
        audio: s.audio,
    })
}

#[tauri::command]
fn smpte_devices(state: tauri::State<'_, UiState>) -> Result<Vec<String>, String> {
    let smpte = state.smpte.as_ref().ok_or("SMPTE is disabled")?;
    Ok(smpte.list_output_devices())
}

/// Starts LTC output. Only ever called from an explicit user action in the UI -
/// the generator is never started implicitly, since it drives a live audio device.
#[tauri::command]
fn smpte_start(
    state: tauri::State<'_, UiState>,
    device: Option<String>,
    frame_rate: Option<String>,
) -> Result<SmpteInfo, String> {
    let smpte = state.smpte.as_ref().ok_or("SMPTE is disabled")?;
    smpte.start(device, frame_rate).map_err(|e| e.to_string())?;
    let s = smpte.status();
    Ok(SmpteInfo {
        running: s.running,
        timecode: s.timecode,
        frame_rate: s.frame_rate,
        device: s.device,
        simulator_deck: s.simulator_deck,
        native_deck: s.native_deck,
        signal_active: s.signal_active,
        studio: s.studio,
        audio: s.audio,
    })
}

#[tauri::command]
fn smpte_stop(state: tauri::State<'_, UiState>) -> Result<(), String> {
    let smpte = state.smpte.as_ref().ok_or("SMPTE is disabled")?;
    smpte.stop().map_err(|e| e.to_string())
}

#[tauri::command]
async fn recording_start(state: tauri::State<'_, UiState>) -> Result<(), String> {
    state
        .recording
        .start_recording()
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
async fn recording_stop(state: tauri::State<'_, UiState>) -> Result<String, String> {
    recording_save(state).await.map(|saved| saved.filename)
}

#[tauri::command]
async fn recording_save(
    state: tauri::State<'_, UiState>,
) -> Result<openkontrol_recording::CaptureSaved, String> {
    state
        .recording
        .stop_recording()
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
async fn recording_status(
    state: tauri::State<'_, UiState>,
) -> Result<openkontrol_recording::CaptureStatus, String> {
    Ok(state.recording.status().await)
}

#[tauri::command]
async fn recording_list(state: tauri::State<'_, UiState>) -> Result<Vec<String>, String> {
    state
        .recording
        .list_recordings()
        .map_err(|error| error.to_string())
}

#[tauri::command]
async fn recording_read(
    state: tauri::State<'_, UiState>,
    filename: String,
) -> Result<Vec<openkontrol_recording::RecordedEvent>, String> {
    state
        .recording
        .read_recording(&filename)
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
async fn recording_active(state: tauri::State<'_, UiState>) -> Result<bool, String> {
    Ok(state.recording.is_recording().await)
}

#[tauri::command]
fn show_status(state: tauri::State<'_, UiState>) -> openkontrol_types::show::ShowStatus {
    state.show.status()
}

#[tauri::command]
fn show_arm(
    state: tauri::State<'_, UiState>,
    armed: bool,
) -> Result<openkontrol_types::show::ShowStatus, String> {
    let status = state.show.set_armed(armed).map_err(str::to_owned)?;
    tracing::info!(armed = status.armed, "Show arming changed");
    Ok(status)
}

#[tauri::command]
async fn osc_verify_receiver(
    state: tauri::State<'_, UiState>,
    endpoint: String,
) -> Result<openkontrol_osc_api::ReceiverVerification, String> {
    if state.show.status().armed {
        return Err("Disarm the show before sending a receiver probe".into());
    }
    let target = endpoint
        .parse()
        .map_err(|_| "Enter an IPv4 address and UDP port")?;
    openkontrol_osc_api::verify_receiver(target)
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn bridge_adapters() -> Result<Vec<openkontrol_discovery::AdapterAddress>, String> {
    openkontrol_discovery::ethernet_candidates().map_err(|error| error.to_string())
}

#[tauri::command]
async fn resolume_observe_clip(
    endpoint: String,
    layer_id: String,
    expected_clip_id: String,
) -> Result<resolume_feedback::ClipObservation, String> {
    let endpoint = endpoint
        .parse()
        .map_err(|_| "Enter the Resolume Webserver IPv4 address and port")?;
    let layer_id = layer_id
        .parse()
        .map_err(|_| "Enter a numeric Resolume layer ID")?;
    let expected_clip_id = expected_clip_id
        .parse()
        .map_err(|_| "Enter a numeric expected clip ID")?;
    resolume_feedback::observe(endpoint, layer_id, expected_clip_id).await
}

#[tauri::command]
async fn osc_switch_to_reserve(
    state: tauri::State<'_, UiState>,
    primary: String,
) -> Result<String, String> {
    let primary = primary
        .parse()
        .map_err(|_| "Enter the configured primary IPv4 address and port")?;
    state
        .osc
        .switch_to_reserve(primary)
        .await
        .map(|address| address.to_string())
        .map_err(|error| error.to_string())
}

#[tauri::command]
async fn osc_verify_pair_primary(
    state: tauri::State<'_, UiState>,
    primary: String,
) -> Result<String, String> {
    let primary = primary
        .parse()
        .map_err(|_| "Enter the installed primary IPv4 address and port")?;
    state
        .osc
        .verify_pair_primary(primary)
        .await
        .map(|address| address.to_string())
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn routing_midi_ports() -> Result<Vec<String>, String> {
    MidiApi::list_output_ports().map_err(|error| error.to_string())
}

#[tauri::command]
fn routing_validate_graph(
    output: String,
    graph: openkontrol_types::routing::RouteGraph,
) -> Result<(), String> {
    match output.as_str() {
        "osc" => graph.compile_osc().map(|_| ()),
        "midi" => graph.compile_midi().map(|_| ()),
        "ltc" => graph.compile_ltc().map(|_| ()),
        _ => Err("Unknown routing output"),
    }
    .map_err(str::to_owned)
}

#[tauri::command]
fn cue_apply(
    state: tauri::State<'_, UiState>,
    project: openkontrol_types::cue::CueProject,
) -> Result<(), String> {
    state.studio.cue_project(project)
}

#[tauri::command]
async fn cue_rehearse(
    state: tauri::State<'_, UiState>,
    project: openkontrol_types::cue::CueProject,
    filename: String,
    media: Option<
        std::collections::BTreeMap<openkontrol_types::cue::Uuid, openkontrol_types::cue::Uuid>,
    >,
) -> Result<graph_studio::CueRehearsal, String> {
    project.validate().map_err(str::to_owned)?;
    let events = state
        .recording
        .read_recording(&filename)
        .await
        .map_err(|error| error.to_string())?;
    let (master, graph) = state.studio.rehearsal_context();
    tokio::task::spawn_blocking(move || {
        graph_studio::rehearse_cues(project, &events, master, graph, media.unwrap_or_default())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn cue_rehearsal_media(
    state: tauri::State<'_, UiState>,
    filename: String,
) -> Result<Vec<graph_studio::RecordedMount>, String> {
    let events = state
        .recording
        .read_recording(&filename)
        .await
        .map_err(|error| error.to_string())?;
    Ok(graph_studio::recorded_mounts(&events))
}

#[tauri::command]
fn cue_state(state: tauri::State<'_, UiState>) -> serde_json::Value {
    state.studio.cue_state()
}

#[tauri::command]
fn cue_installed_project(state: tauri::State<'_, UiState>) -> Option<CueProject> {
    state.studio.cue_installed_project()
}

#[tauri::command]
fn cue_track_analysis(state: tauri::State<'_, UiState>, track: Uuid) -> Option<TrackAnalysis> {
    state.studio.cue_track_analysis(track)
}

#[tauri::command]
fn cue_live_tracks(state: tauri::State<'_, UiState>) -> serde_json::Value {
    state.studio.cue_live_tracks()
}

#[derive(serde::Serialize)]
struct LibrarySelection {
    token: Uuid,
    tracks: usize,
}

#[tauri::command]
async fn cue_open_export(
    state: tauri::State<'_, UiState>,
    filename: PathBuf,
) -> Result<LibrarySelection, String> {
    let export = tokio::task::spawn_blocking(move || DeviceLibrary::open(&filename))
        .await
        .map_err(|error| error.to_string())??;
    let result = LibrarySelection {
        token: Uuid::new_v4(),
        tracks: export.len(),
    };
    *state.export.lock().unwrap() = Some((result.token, Arc::new(export)));
    Ok(result)
}

fn selected_export(state: &UiState, token: Uuid) -> Result<Arc<DeviceLibrary>, String> {
    state
        .export
        .lock()
        .unwrap()
        .as_ref()
        .filter(|(current, _)| *current == token)
        .map(|(_, export)| Arc::clone(export))
        .ok_or_else(|| "The export selection changed. Open the library again.".into())
}

#[tauri::command]
async fn cue_search_export(
    state: tauri::State<'_, UiState>,
    token: Uuid,
    query: String,
) -> Result<Vec<ExportTrack>, String> {
    let export = selected_export(&state, token)?;
    tokio::task::spawn_blocking(move || export.search(&query, 100))
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
async fn cue_import_analysis(
    state: tauri::State<'_, UiState>,
    token: Uuid,
    record: u32,
    library: Uuid,
) -> Result<TrackAnalysis, String> {
    let export = selected_export(&state, token)?;
    tokio::task::spawn_blocking(move || export.import(library, record))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
fn cue_bind_media(
    state: tauri::State<'_, UiState>,
    player: u8,
    slot: openkontrol_types::dj_link::MediaSlot,
    mount: openkontrol_types::cue::Uuid,
    profile: Option<openkontrol_types::cue::CueMediaProfile>,
) -> Result<(), String> {
    state.studio.bind_cue_media(player, slot, mount, profile)
}

#[tauri::command]
fn studio_registry() -> serde_json::Value {
    let items: Vec<_> = openkontrol_types::graph::Registry::builtin()
        .descriptors()
        .iter()
        .map(|descriptor| {
            let mut data = serde_json::json!(descriptor);
            data["bypassable"] = serde_json::json!(descriptor.bypass_ports().is_some());
            data["category"] = serde_json::json!(descriptor.category());
            data["description"] = serde_json::json!(descriptor.description());
            data
        })
        .collect();
    serde_json::json!(items)
}

#[tauri::command]
fn studio_midi_input_ports() -> Result<Vec<String>, String> {
    #[cfg(windows)]
    return openkontrol_midi_api::studio::StudioMidiInput::list_ports()
        .map_err(|error| error.to_string());
    #[cfg(not(windows))]
    Err("MIDI input inventory requires Windows".into())
}

#[tauri::command]
fn studio_module_registry(
    modules: Vec<openkontrol_types::graph::ModuleDefinition>,
) -> Result<serde_json::Value, openkontrol_types::graph::GraphError> {
    use openkontrol_types::graph::{module_descriptors, Registry};
    module_descriptors(&Registry::builtin(), &modules).map(|items| serde_json::json!(items))
}

#[tauri::command]
fn studio_validate(
    document: openkontrol_types::graph::GraphDocument,
    modules: Option<Vec<openkontrol_types::graph::ModuleDefinition>>,
) -> Result<(), openkontrol_types::graph::GraphError> {
    use openkontrol_types::graph::{expand_modules, Registry};
    let expanded = expand_modules(&document, modules.as_deref().unwrap_or_default())?;
    Registry::builtin().compile(&expanded).map(|_| ())
}

#[tauri::command]
fn studio_install(
    state: tauri::State<'_, UiState>,
    document: openkontrol_types::graph::GraphDocument,
    modules: Option<Vec<openkontrol_types::graph::ModuleDefinition>>,
    expected_generation: Option<u64>,
) -> Result<u64, String> {
    state
        .studio
        .install(document, modules.unwrap_or_default(), expected_generation)
}

#[tauri::command]
fn studio_input(
    state: tauri::State<'_, UiState>,
    generation: u64,
    node: String,
    signal: openkontrol_types::graph::Signal,
) -> Result<(), String> {
    state.studio.input(generation, node, signal)
}

#[tauri::command]
fn studio_stop(state: tauri::State<'_, UiState>, generation: u64) -> Result<(), String> {
    state.studio.stop(generation)
}

#[tauri::command]
fn studio_retry_restore(state: tauri::State<'_, UiState>, generation: u64) -> Result<u64, String> {
    state.studio.retry_restore(generation)
}

#[tauri::command]
fn studio_rollback(state: tauri::State<'_, UiState>, generation: u64) -> Result<u64, String> {
    state.studio.rollback(generation)
}

#[tauri::command]
fn studio_master_policy(
    state: tauri::State<'_, UiState>,
    generation: u64,
    policy: master_router::MasterPolicy,
) -> Result<(), String> {
    state.studio.exchange_master_policy(generation, policy)
}

#[tauri::command]
fn studio_routes(state: tauri::State<'_, UiState>) -> serde_json::Value {
    state.studio.route_overview()
}

#[tauri::command]
fn studio_inspect(state: tauri::State<'_, UiState>) -> serde_json::Value {
    state.studio.inspect()
}

fn load_desktop_config(tauri_config: &tauri::Config, issues: &BridgeIssues) -> AppConfig {
    let legacy = std::path::Path::new("config.json");
    let Some(config_dir) = tauri::api::path::app_config_dir(tauri_config) else {
        issues.insert(
            "Configuration".into(),
            "Windows user configuration directory unavailable".into(),
        );
        return AppConfig::default();
    };
    load_config_from_paths(&config_dir, legacy, issues)
}

fn load_config_from_paths(
    config_dir: &std::path::Path,
    legacy: &std::path::Path,
    issues: &BridgeIssues,
) -> AppConfig {
    use std::io::Write;
    let user_path = config_dir.join("config.json");

    let report = |message: String| {
        tracing::warn!("{message}");
        issues.insert("Configuration".into(), message);
    };
    let missing = |error: &anyhow::Error| {
        error
            .downcast_ref::<std::io::Error>()
            .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound)
    };

    let config = match AppConfig::load(&user_path) {
        Ok(config) => config,
        Err(error) if missing(&error) => match AppConfig::load(legacy) {
            Ok(config) => return config,
            Err(error) if !missing(&error) => {
                report(format!(
                    "Could not read legacy config {}: {error}. Using defaults.",
                    legacy.display()
                ));
                AppConfig::default()
            }
            Err(_) => {
                let defaults = AppConfig::default();
                let result = (|| -> anyhow::Result<()> {
                    let json = serde_json::to_vec_pretty(&defaults)?;
                    std::fs::create_dir_all(config_dir)?;
                    let mut file = std::fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(&user_path)?;
                    file.write_all(&json)?;
                    Ok(())
                })();
                if let Err(error) = result {
                    if let Ok(existing) = AppConfig::load(&user_path) {
                        return anchor_storage(existing, config_dir);
                    }
                    report(format!(
                        "Could not create {}: {error}. Using defaults.",
                        user_path.display()
                    ));
                }
                defaults
            }
        },
        Err(error) => {
            report(format!(
                "Could not read {}: {error}. Using defaults.",
                user_path.display()
            ));
            AppConfig::default()
        }
    };

    anchor_storage(config, config_dir)
}

fn anchor_storage(mut config: AppConfig, config_dir: &std::path::Path) -> AppConfig {
    config.storage.db_path = config_dir
        .join(&config.storage.db_path)
        .to_string_lossy()
        .into_owned();
    config.storage.recording_dir = config_dir
        .join(&config.storage.recording_dir)
        .to_string_lossy()
        .into_owned();
    config
}

#[cfg(all(windows, not(debug_assertions)))]
fn configure_production_webview(app: &tauri::App) -> tauri::Result<()> {
    use tauri::Manager;
    if let Some(window) = app.get_window("main") {
        window.with_webview(|webview| {
            let result = unsafe {
                webview
                    .controller()
                    .CoreWebView2()
                    .and_then(|core| core.Settings())
                    .and_then(|settings| {
                        settings.SetAreDefaultContextMenusEnabled(false)?;
                        settings.SetAreDevToolsEnabled(false)?;
                        settings.SetIsStatusBarEnabled(false)
                    })
            };
            if let Err(error) = result {
                tracing::error!(%error, "Could not apply production WebView settings");
            }
        })?;
    }
    Ok(())
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let issues = BridgeIssues::default();
    let context = tauri::generate_context!();
    let config = load_desktop_config(context.config(), &issues);
    let show = Arc::new(openkontrol_types::show::ShowGate::new(true));
    let mut profile_directory = tauri::api::path::app_config_dir(context.config());
    if cfg!(debug_assertions) {
        if let Some(path) = std::env::var_os("OPENKONTROL_TEST_DEPLOYMENT_DIR") {
            profile_directory = Some(path.into());
        }
    }
    let deployment_store = profile_directory
        .ok_or_else(|| "Deployment profile directory is unavailable".to_string())
        .and_then(|path| deployment_store::DeploymentStore::open(&path));

    // SMPTE is constructed on the main thread (not inside the runtime) because the
    // generator owns its own dedicated audio thread and must outlive any task.
    let smpte_api: Option<Arc<SmpteApi>> = if config.smpte.enabled {
        Some(Arc::new(
            SmpteApi::new(config.smpte.clone()).with_show_gate(show.clone()),
        ))
    } else {
        None
    };

    let runtime = tokio::runtime::Runtime::new().expect("failed to start tokio runtime");
    let startup_update = updates::StartupUpdate::start(runtime.handle());
    let ports = BridgePorts {
        rest: config.api.rest_port,
        websocket: config.api.websocket_port,
    };
    let (recording, osc, studio) = start_services(
        &runtime,
        config,
        smpte_api.clone(),
        issues.clone(),
        show.clone(),
        deployment_store,
    );

    tauri::Builder::default()
        .setup(|_app| {
            #[cfg(all(windows, not(debug_assertions)))]
            configure_production_webview(_app)?;
            Ok(())
        })
        .manage(UiState {
            export: Mutex::new(None),
            issues,
            smpte: smpte_api,
            recording,
            osc,
            studio,
            show,
            startup_update,
            ports,
        })
        .invoke_handler(tauri::generate_handler![
            bridge_ports,
            available_startup_update,
            download_startup_update,
            routing_validate_graph,
            routing_midi_ports,
            studio_registry,
            cue_apply,
            cue_state,
            cue_installed_project,
            cue_track_analysis,
            cue_live_tracks,
            cue_open_export,
            cue_search_export,
            cue_import_analysis,
            cue_bind_media,
            cue_rehearse,
            cue_rehearsal_media,
            studio_module_registry,
            studio_midi_input_ports,
            studio_validate,
            studio_install,
            studio_input,
            studio_inspect,
            studio_routes,
            studio_master_policy,
            studio_retry_restore,
            studio_rollback,
            studio_stop,
            bridge_issues,
            bridge_adapters,
            smpte_status,
            smpte_devices,
            smpte_start,
            smpte_stop,
            recording_start,
            recording_stop,
            recording_save,
            recording_status,
            recording_list,
            recording_read,
            recording_active,
            show_status,
            show_arm,
            osc_verify_receiver,
            osc_switch_to_reserve,
            osc_verify_pair_primary,
            resolume_observe_clip,
        ])
        .run(context)
        .expect("error while running tauri application");

    // Keep the runtime alive for the window's whole lifetime; dropping it earlier
    // would tear down discovery and the output APIs while the UI is still open.
    drop(runtime);
}

/// Snapshot of how the outbound integrations are configured, for the UI's
/// Outputs panel. Reports what config asked for - the panel pairs this with
/// live state so "enabled but not running" is visible rather than hidden.
fn outputs_info(config: &AppConfig) -> OutputsInfo {
    OutputsInfo {
        osc_runtime: None,
        osc: OutputChannel {
            configured: config.osc.enabled,
            active: false,
            endpoint: format!("udp/{}", config.osc.port),
        },
        midi_runtime: None,
        midi: OutputChannel {
            configured: config.midi.enabled,
            active: false,
            endpoint: config
                .midi
                .output_port_name
                .clone()
                .unwrap_or_else(|| "auto".to_string()),
        },
        websocket: OutputChannel {
            configured: true,
            active: false,
            endpoint: format!("ws/{}", config.api.websocket_port),
        },
    }
}

macro_rules! run_listener {
    ($runtime:expr, $issues:expr, $label:literal, $start:expr) => {{
        let issues = $issues.clone();
        $runtime.spawn(async move {
            let mut backoff = openkontrol_discovery::ListenerBackoff::default();
            loop {
                let started = std::time::Instant::now();
                issues.remove($label);
                let reason = match $start.await {
                    Ok(()) => "Listener stopped unexpectedly".to_string(),
                    Err(err) => err.to_string(),
                };
                error!(service = $label, %reason, "Listener unavailable; retrying");
                issues.insert($label.into(), reason);
                tokio::time::sleep(backoff.next_delay(started.elapsed())).await;
            }
        });
    }};
}
fn start_services(
    runtime: &tokio::runtime::Runtime,
    config: AppConfig,
    smpte_api: Option<Arc<SmpteApi>>,
    issues: BridgeIssues,
    show: Arc<openkontrol_types::show::ShowGate>,
    deployment_store: Result<deployment_store::DeploymentStore, String>,
) -> (
    Arc<RecordingService>,
    Arc<OscApi>,
    Arc<graph_studio::GraphStudio>,
) {
    let _guard = runtime.enter();

    let event_bus = EventBus::default();
    let devices: Arc<DashMap<String, DeviceInfo>> = Arc::new(DashMap::new());
    let decks: Arc<DashMap<u8, DeckState>> = Arc::new(DashMap::new());
    let timing: Arc<DashMap<u8, TimingState>> = Arc::new(DashMap::new());

    let mut discovery = DiscoveryService::new(event_bus.clone(), config.network.clone());
    run_listener!(runtime, issues, "Pro DJ Link discovery", discovery.start());

    let link_health: Arc<DashMap<u8, LinkHealth>> = Arc::new(DashMap::new());
    let status_listener = openkontrol_discovery::link_status::StatusListener::new(
        event_bus.clone(),
        config.network.bind_address.clone(),
        link_health.clone(),
    );
    run_listener!(
        runtime,
        issues,
        "Deck status UDP 50002",
        status_listener.start()
    );

    let track_info: Arc<DashMap<u8, TrackInfoExt>> = Arc::new(DashMap::new());
    let track_info_listener = openkontrol_discovery::track_info_ext::TrackInfoListener::new(
        config.network.bind_address.clone(),
        track_info.clone(),
        event_bus.clone(),
    );
    run_listener!(
        runtime,
        issues,
        "Track info UDP 50004",
        track_info_listener.start()
    );

    let native_position = openkontrol_discovery::position_ext::PositionListener::new(
        event_bus.clone(),
        config.network.bind_address.clone(),
    )
    .native();
    run_listener!(
        runtime,
        issues,
        "Native playhead UDP 50001",
        native_position.start()
    );
    let position_listener = openkontrol_discovery::position_ext::PositionListener::new(
        event_bus.clone(),
        config.network.bind_address.clone(),
    );
    run_listener!(
        runtime,
        issues,
        "Playhead UDP 50005",
        position_listener.start()
    );

    let recording = Arc::new(RecordingService::new(
        event_bus.clone(),
        std::path::PathBuf::from(&config.storage.recording_dir),
    ));
    {
        let event_bus = event_bus.clone();
        let recording = recording.clone();
        runtime.spawn(async move {
            DeckStateEngine::new(event_bus.clone()).start().await;
            BeatEngine::new(event_bus.clone()).start().await;
            TimingEngine::new(event_bus.clone()).start().await;
            MetadataEngine::new(event_bus.clone()).start().await;
            WaveformEngine::new(event_bus.clone()).start().await;
            recording.start().await;
        });
    }

    let outputs = outputs_info(&config);
    let legacy = startup_routes::configured_routes(&config);
    let osc_api = Arc::new(
        OscApi::new(event_bus.clone(), config.osc.port)
            .with_show_gate(show.clone())
            .with_graph_owned_transport(),
    );
    let midi_routing = Arc::new(openkontrol_midi_api::MidiRouting::new(None));
    let midi_api = MidiApi::new(
        event_bus.clone(),
        config.midi.enabled,
        config.midi.output_port_name.clone(),
    )
    .with_source(config.midi.route_source())
    .with_show_gate(show.clone())
    .with_routing(midi_routing.clone());
    let studio = Arc::new(graph_studio::GraphStudio::new(
        show.clone(),
        osc_api.clone(),
        config.osc.enabled,
        config.midi.enabled,
        midi_routing,
        midi_api.status_handle(),
        smpte_api.clone(),
        deployment_store,
    ));
    let studio_worker = studio.clone();
    let studio_events = event_bus.subscribe("*");
    runtime.spawn(async move { studio_worker.run(studio_events).await });
    if let Some(smpte) = &smpte_api {
        smpte.subscribe_position(&event_bus, runtime.handle());
    }
    let ws_api = WebSocketApi::new(
        config.api.websocket_port,
        config.api.bind_address.clone(),
        event_bus.clone(),
        devices.clone(),
        decks.clone(),
        timing.clone(),
        link_health.clone(),
        outputs.clone(),
    );
    let rest_api = RestApi::new(
        config.api.rest_port,
        config.api.bind_address.clone(),
        event_bus.clone(),
        devices.clone(),
        decks.clone(),
        timing.clone(),
        track_info.clone(),
        link_health.clone(),
        outputs.clone(),
        smpte_api,
    )
    .with_osc_runtime(osc_api.status_handle())
    .with_midi_runtime(midi_api.status_handle())
    .with_show_gate(show)
    .with_websocket_listener(ws_api.bound_handle());
    let api_issues = issues.clone();
    runtime.spawn(async move {
        if let Err(e) = rest_api.start().await {
            error!("{e}");
            api_issues.insert("REST API".into(), e.to_string());
        }
    });

    let api_issues = issues.clone();
    runtime.spawn(async move {
        if let Err(e) = ws_api.start().await {
            error!("{e}");
            api_issues.insert("WebSocket API".into(), e.to_string());
        }
    });

    let osc_enabled = config.osc.enabled;
    let osc = osc_api.clone();
    let restore_studio = studio.clone();
    let restore_osc = osc_api.clone();
    runtime.spawn(async move {
        if osc_enabled {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(8), async {
                while !restore_osc.transport_ready() {
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                }
            })
            .await;
        }
        let _ = tokio::task::spawn_blocking(move || restore_studio.bootstrap(legacy)).await;
    });
    runtime.spawn(async move {
        if !osc_enabled {
            return;
        }
        let mut backoff = openkontrol_discovery::ListenerBackoff::default();
        while let Err(error) = osc_api.start().await {
            let delay = backoff.next_delay(std::time::Duration::ZERO);
            error!(%error, ?delay, "OSC bind failed; retrying the configured source port");
            tokio::time::sleep(delay).await;
        }
    });

    runtime.spawn(async move {
        if let Err(e) = midi_api.start().await {
            error!("MIDI API error: {}", e);
        }
    });

    info!(
        "OpenKontrol services started (REST :{}, WS :{})",
        config.api.rest_port, config.api.websocket_port
    );
    (recording, osc, studio)
}

#[cfg(test)]
mod config_install_tests {
    use super::*;

    #[test]
    fn first_run_and_legacy_migration_keep_production_disarmed() {
        let root = std::env::temp_dir().join(format!(
            "openkontrol-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let config_dir = root.join("profile");
        let legacy = root.join("legacy.json");
        let issues = BridgeIssues::default();
        let config = load_config_from_paths(&config_dir, &legacy, &issues);
        let stored = AppConfig::load(config_dir.join("config.json")).unwrap();
        assert!(stored.require_show_arm);
        assert_eq!(stored.api.bind_address, "127.0.0.1");
        assert!(std::path::Path::new(&config.storage.recording_dir).starts_with(&config_dir));
        assert!(issues.is_empty());
        assert!(
            !openkontrol_types::show::ShowGate::new(config.effective_show_arm(true))
                .allows_output()
        );

        let mut previous = serde_json::to_value(&stored).unwrap();
        previous.as_object_mut().unwrap().remove("require_show_arm");
        previous["api"]["rest_port"] = serde_json::json!(18180);
        let bytes = serde_json::to_vec(&previous).unwrap();
        std::fs::write(&legacy, &bytes).unwrap();
        let migrated = load_config_from_paths(&root.join("another-profile"), &legacy, &issues);
        assert_eq!(migrated.api.rest_port, 18180);
        assert!(migrated.effective_show_arm(true));
        assert_eq!(std::fs::read(&legacy).unwrap(), bytes);
    }
}

#[cfg(test)]
mod routing_editor_tests {
    use super::*;

    #[test]
    fn editor_checks_graph_with_runtime_compiler() {
        let mut graph = openkontrol_types::routing::RouteGraph::direct_osc(Some(2));
        assert!(routing_validate_graph("osc".into(), graph.clone()).is_ok());
        assert!(routing_validate_graph("ltc".into(), graph.clone()).is_err());
        graph.nodes[1].kind = openkontrol_types::routing::RouteNodeKind::LtcOutput;
        assert!(routing_validate_graph("ltc".into(), graph.clone()).is_ok());
        graph.edges[0].from = 42;
        assert!(routing_validate_graph("ltc".into(), graph).is_err());
    }
}
