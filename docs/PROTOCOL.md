# Pioneer Pro DJ Link Protocol

Notes on the wire format OpenKontrol speaks, cross-checked against Deep
Symmetry's "DJ Link Packet Analysis" (the `dysentery` project). Where this doc
and the code ever disagree, the code is right — open an issue.

## Transport

Real devices send announce/keep-alive packets as **plain UDP broadcast to port
50000**. OpenKontrol binds `0.0.0.0:50000` (default) and additionally joins
multicast group `239.255.60.60` — joining is harmless and covers any device or
rekordbox variant that does target the group; a socket bound to `0.0.0.0`
already receives broadcast traffic regardless.

Every Pro DJ Link packet, on every port, starts with the fixed 10-byte ASCII
signature `Qspt1WmJOL`.

## Device announce / keep-alive (port 50000)

36 bytes total:

| offset | size | field |
|--------|------|-------|
| 0–9    | 10   | magic `Qspt1WmJOL` |
| 10     | 1    | packet type: `0x06` keep-alive, `0x0a` initial hello |
| 11     | 1    | reserved (`0x00`) |
| 12–23  | 12   | device name, null-padded (e.g. `CDJ-3000`, `DJM-900NXS2`) |
| 24     | 1    | device/player number |
| 25     | 1    | device type: `0x01` CDJ/player, `0x02` mixer |
| 26–31  | 6    | MAC address |
| 32–35  | 4    | IPv4 address (falls back to the socket source address if `0.0.0.0`) |

### Identity and model detection

- The announce packet carries **no model-code field**. The model is inferred
  from the self-reported name string (`CDJ-3000`, `CDJ-2000NXS2`, `XDJ`,
  `DJM-A9`, …); unknown names fall back to a generic player/mixer class.
- `DeviceId` is stable: UUIDv5 over an OpenKontrol namespace + the device MAC,
  so repeated keepalives map to the same device.
- Devices are evicted and `device.disconnected` fires after
  `network.heartbeat_timeout_ms` (default 5 s) without a packet.

## CDJ Simulator extension channel

Real Pro DJ Link status packets carry **no playhead position**. For testing,
the bundled CDJ simulator additionally broadcasts position updates on UDP port
**50005**, which OpenKontrol applies as `deck.positionUpdate` patches onto the
existing deck state. This channel is sim-only — hardware never sends it.

## OSC output

Emitted per player (default port 9000, destinations configurable):

- `/cdj/{player}/play` — play state (0/1)
- `/cdj/{player}/bpm` — current BPM (float)

The address set is being extended (`beat`, `bar`, `phase`, track metadata).

## WebSocket wire format

`ws://<host>:8081/ws` streams every `SystemEvent` serialized with serde's
externally-tagged-by-`type` representation:

```json
{ "type": "TimingUpdate", "data": { "player": 1, "current_bpm": 128.0, "current_beat": 2, "current_bar": 14, "current_phase": 0.72 } }
```

The `type` field is the Rust variant name (`DeviceConnected`, `DeckPlay`,
`DeckPause`, `DeckCue`, `DeckTrackLoaded`, `DeckPositionUpdate`, `BeatEvent`,
`TimingUpdate`, `ServiceReady`, …). Clients that want the dotted style
(`deck.play`) can map them through the `event_type()` table in
`crates/core/types/src/events.rs`.
