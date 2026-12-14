# OpenKontrol API Documentation

## REST API

Base URL: `http://localhost:8080`

The server binds `api.bind_address` from `config.json`; the default is
`127.0.0.1`. Set it to `0.0.0.0` only when a remote machine must reach the
control API (that also exposes `POST /smpte/start`).

### GET /status
System status: run state, device/player counts, and which outputs are **actually
sending**. `configured` and `active` are deliberately separate.

```json
{
  "status": "running",
  "devices": 4,
  "players": 4,
  "outputs": {
    "midi": { "configured": true, "active": false, "endpoint": "auto" },
    "osc": { "configured": true, "active": false, "endpoint": "udp/9000" },
    "websocket": { "configured": true, "active": true, "endpoint": "ws/8081" }
  },
  "version": "0.1.0"
}
```

### GET /devices
All discovered devices (model, IP, MAC, player number, connection state).

### GET /players
All deck/player states.

### GET /players/:id
One player's state.

### GET /track
Track metadata for the loaded track(s).

### GET /waveform/:player
Waveform data for a player.

### GET /bpm
BPM for all players.

### GET /beat
Beat information for all players.

### GET /timing
Timing state (BPM, beat, bar, phase, master clock) for all players.

### SMPTE / LTC timecode

Available when `smpte.enabled` is set in `config.json`:

- `GET /smpte/status` — timecode generator state
- `GET /smpte/devices` — detected audio output devices

LTC write endpoints accept direct loopback CLI requests with a loopback Host. Browser and LAN requests receive HTTP 403. The desktop uses Tauri IPC for local control.

- `POST /smpte/start` — start free-running LTC output. Accepted frame rates include `24`, `25`, `29.97`, `29.97 DF`, and `30`. Deck chase is pending.
- `POST /smpte/stop` — stop LTC output

## WebSocket API

Connect to `ws://localhost:8081/ws`.

The first message on every connection is a full snapshot, so a late client does
not have to wait for the next status packet (which may never come for a paused
deck):

```json
{
  "type": "Snapshot",
  "data": {
    "devices": [ ... ],
    "players": [ { "player": 1, "playing": true, "bpm": 128.0, "beat_phase": 0.42, ... } ],
    "timing": [ { "player": 1, "current_bpm": 128.0, "current_phase": 0.42, ... } ],
    "outputs": { "osc": { "configured": true, "active": false, "endpoint": "udp/9000" } }
  }
}
```

After that it streams every `SystemEvent` as JSON
(`{"type": <variant>, "data": <payload>}` — see docs/PROTOCOL.md). The timing
engine publishes `TimingUpdate` phase at roughly 30 Hz; deck/status events are
coalesced and only published when their values change.

## Integrations

`GET /integrations` reports built-in integration capabilities. Generic OSC requires an endpoint. Dedicated Resolume, TouchDesigner, grandMA3 and QLC+ integrations are pending.

## OSC Output

Destinations are configured in `osc.destinations` and loaded by the desktop and daemon when enabled. Set an optional `source_deck` from 1 to 6 per destination to filter the output to that deck. Existing destinations without the field receive events from all decks. REST `/status` reports the bound state, destination count, sent datagrams, and send errors. A successful UDP send confirms local transmission only.
Currently emitted: `/cdj/{player}/play`, `/cdj/{player}/bpm`.

## MIDI Output

On Windows, configure `midi.enabled`, an exact `midi.output_port_name`, and a `midi.source_deck` from 1 to 6. A missing or ambiguous destination leaves the route closed. Deck beats 1 through 4 send MIDI Note On and Note Off for notes 48, 50, 52, and 53 on channel 1. REST `/status` reports connection state, enumerated port names, sent message count, and the last error. MIDI clock, configurable mappings, and receiver verification are pending.
