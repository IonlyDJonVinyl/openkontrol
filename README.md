# <img src="openkontrol-ui/public/openkontrol.svg" width="40" height="40" alt="" /> OpenKontrol

Open-source show control for Pioneer DJ and AlphaTheta gear on PRO DJ LINK.

## Download

Get the Windows x64 MSI, Windows Setup EXE or macOS Universal DMG from [GitHub Releases](https://github.com/IonlyDJonVinyl/openkontrol/releases). The preview is for setup and rehearsal. The [acceptance matrix](docs/MASTER_PROGRESS.md) tracks which hardware combinations and outputs have been verified.

OpenKontrol checks for updates once when the desktop app starts. When a newer release is available, **Update** opens its official installer download.

1. Connect the OpenKontrol computer to the booth's PRO DJ LINK switch.
2. Open **Live** to check deck detection and timing.
3. Configure and verify outputs in **Graph Studio**. Arm the show when the routes are ready.

Live timing comes from the decks over Ethernet. The FOH computer can run without rekordbox. Cue Timeline can import a previously prepared classic Device Library for track-specific cues and waveform analysis. Automatic retrieval of detailed analysis from CDJs remains in development.

## What's in the box

| Piece | What it is |
| --- | --- |
| `openkontrol-daemon` | Headless bridge: discovery, deck state, beat + timing engines, all APIs. |
| `openkontrol-ui` | **The product.** Desktop dashboard (Tauri + React), Rekordbox-dark, with a low-latency Rust data path. The same frontend also runs in a browser for development. |
| `cdj-simulator` | **Test tool.** Simulates 4 CDJ-3000s on the loopback Pro DJ Link protocol, with an egui mixer/deck panel — develop and demo OpenKontrol without real hardware. |

## Architecture

```
openkontrol/
├── crates/
│   ├── core/
│   │   ├── event-bus/        # Internal event bus
│   │   ├── types/            # Shared data types
│   │   └── config/           # Configuration
│   ├── services/
│   │   ├── discovery/        # Pro DJ Link device discovery
│   │   ├── deck-state/       # Deck state engine
│   │   ├── beat-engine/      # Beat detection
│   │   ├── timing-engine/    # Stable timing / clock recovery
│   │   ├── metadata-engine/  # Track metadata
│   │   ├── waveform-engine/  # Waveforms
│   │   ├── recording/        # Session recording
│   │   └── plugin-system/    # Plugin system
│   └── api/
│       ├── rest/             # REST API
│       ├── websocket/        # WebSocket API
│       ├── osc/              # OSC output
│       ├── midi/             # MIDI output
│       └── smpte/            # SMPTE/LTC timecode
├── apps/
│   ├── openkontrol-daemon/   # Main daemon (the product)
│   └── cdj-simulator/        # Virtual CDJ test rig
└── openkontrol-ui/           # Tauri + React desktop app
```

## Quick Start on Windows

From the repository root in a shell with the MSVC C++ build tools available
(Developer PowerShell for VS, or run `VsDevCmd.bat` first):

```powershell
npm --prefix openkontrol-ui ci
npm --prefix openkontrol-ui run build
cargo build -p openkontrol-ui -p cdj-simulator
.\target\debug\openkontrol-ui.exe
```

The desktop runs the bridge in-process. `cargo build` embeds the **existing**
`openkontrol-ui/dist`; run `npm --prefix openkontrol-ui run build` first, or use
`npm --prefix openkontrol-ui run desktop:build` for a release installer. That
stale-dist trap is why a window can look older than the source.

For a headless setup, run `cargo run -p openkontrol-daemon -- --config config.json`.
Both entry points use the same default ports and bind the control API to
`127.0.0.1` by default. Set `api.bind_address` to `0.0.0.0` to expose the REST/
WebSocket API to the LAN.

For a local rehearsal, open a second terminal and run:

```powershell
.\target\debug\cdj-simulator.exe --autoplay --silent `
  "track-a.wav" "track-b.wav" "track-c.wav" "track-d.wav"
```

Each path loads one player in order. `--autoplay` starts them, `--silent` keeps
the simulator's local audio off while transport and packets still run. Pass
`--lan` to send to a bridge on a second machine over a test LAN. Close the
simulator before connecting a real booth.

### Browser development UI

The same React frontend runs as a normal web page against a local daemon:

```powershell
npm --prefix openkontrol-ui run dev
# http://localhost:1420, with the daemon (or desktop app) on :8080/:8081
```

SMPTE start/stop and the custom window chrome are desktop-only. Live deck data,
devices, diagnostics and output status work in the browser; this is also the
fastest visual iteration loop.

### Latency model

Show-critical output (OSC/MIDI/SMPTE) runs in Rust, independent of the window.
The UI connects once over WebSocket, receives a state snapshot, then renders
deltas at up to 30 Hz with a local waveform playhead. The initial snapshot and
fallback use REST. Native playhead data is used where the deck supplies it.
See the [acceptance matrix](docs/MASTER_PROGRESS.md) for the hardware-test scope.

## API Endpoints

REST on `:8080`:

- `GET /status` — system status
- `GET /devices` — connected devices
- `GET /players` — player states
- `GET /players/:id` — specific player
- `GET /bpm` — BPM for all players
- `GET /beat` — beat info for all players

WebSocket on `:8081/ws` — real-time events.

See [docs/API.md](docs/API.md) for the full surface and
[docs/PROTOCOL.md](docs/PROTOCOL.md) for the Pro DJ Link notes.

## Configuration

See `config.json` for all options (ports, OSC/MIDI/SMPTE outputs, storage).

## Development

```bash
cargo fmt --all
cargo clippy --locked --workspace
cargo test --locked --workspace
```

GitHub Actions runs workspace tests. The desktop packaging workflow builds the
Windows installers and the Universal macOS disk image. Public macOS distribution
can use Developer ID signing and Apple notarization.

## License

MIT — see [LICENSE](LICENSE).
