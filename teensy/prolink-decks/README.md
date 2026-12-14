# OpenKontrol Teensy 4.1 deck generator

Four virtual **CDJ-3000** players for OpenKontrol, no CDJs and no laptop
simulator. The Teensy 4.1 sends the real Pro DJ Link announce/status format on
the wired LAN; OpenKontrol sees four decks with titles, waveforms, BPM, beat,
position and red/white On-Air.

There is **no audio**: Pro DJ Link carries metadata and transport, not sound.
There is **no SD card**: four 1024-bin synthetic waveforms fit in flash.

## What it sends

| Port | Packet | Cadence |
|---|---|---|
| 50000 | CDJ announce/keep-alive, players 1–4 | 1.5 s |
| 50002 | CDJ status (`0xd4`, subtype `0x03`, Play/Master/On-Air flags) | 50 ms |
| 50004 | OKTI title/artist/duration/1024 peaks/cues | 1.5 s |
| 50005 | OKPS playhead position | 50 ms |

Deck 1 is the tempo master. The four tracks are 124/126/128/132 BPM with
distinct synthetic waveforms. Every 6–14 s a new deck (sometimes two) becomes
**On-Air**; the others are white, exactly like the platter rings on real CDJs.

## Connect

Connect the Teensy and PC on the same wired network. The Teensy tries DHCP
for four seconds at startup. Without DHCP it uses a link-local address and
prints it over serial. Leave the Windows adapter on automatic IPv4.

All four UDP streams use local broadcast. The Teensy does not have to know
which PC or adapter is running OpenKontrol. Use an isolated rehearsal network
so the simulated decks do not share player numbers with real hardware.
## Build / flash

```powershell
pio run -d teensy/prolink-decks
pio run -d teensy/prolink-decks -t upload
```

PlatformIO cannot soft-reboot Teensy on Windows; when it says
`Waiting for Teensy device`, press the white button once. After boot the board
appears as `USB Serial (COMx)` and starts sending immediately.

## Verify

1. Start OpenKontrol (desktop or daemon). No simulator.
2. Open the Live view: four CDJ-3000s, four different tracks, moving playheads.
3. Every few seconds the red ring / `ON AIR` moves between decks.
4. USB serial at 115200 prints `on-air: …` and `alive tx=…` lines.
5. `Get-NetUDPEndpoint -LocalPort 50000,50002` should show the OpenKontrol
   processes listening; the Windows firewall rules from `scripts/firewall-openkontrol.ps1`
   must be in place.

Use the same wired link and IPv4 subnet as the Teensy.
