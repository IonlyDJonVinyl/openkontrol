# Teensy 4.1 LAN test

Proves both paths before adding Pro DJ Link:

- **USB**: serial console at 115200 (this is where config/logs will live).
- **LAN**: NativeEthernet, static IP, UDP 50000; beacons and replies.

## Wiring / addressing

- Teensy 4.1 with the PJRC Ethernet kit (magjack) and a cable to the laptop's
  Ethernet port (direct, or a small unmanaged switch).
- Laptop Ethernet for this isolated test: `192.0.2.144/24`.
- Teensy: `192.0.2.50/24` (in `src/main.cpp`).
- The `192.0.2.0/24` addresses are reserved for examples. Use them only on the bench link.
- The laptop's Ethernet adapter stays `Disconnected` until the Teensy firmware
  initialises the PHY. That is expected; this test is what brings it up.

## Build / flash

```powershell
pio run -d teensy/lan-test
pio run -d teensy/lan-test -t upload
```

The loader uses HalfKay (`VID_16C0:PID_0478`). If it waits, press the white button once.

## Verify

1. `Get-NetAdapter -Name Ethernet` → `Status Up`, `LinkSpeed` 100 Mbps.
2. `.\host\udp-probe.ps1` → `reply ... OKPONG ip=192.0.2.50 ...`.
3. USB console (`pio device monitor -b 115200`) prints `beacon`, `RX`, `link`.
4. If there is no reply:
   - check the magjack/cable and link LED,
   - `Test-NetConnection 192.0.2.50` (ICMP may be ignored by the stack; the UDP
     probe is the authoritative test),
   - confirm the laptop Ethernet is still `192.0.2.144/24`,
   - check Windows Firewall for the first unsolicited inbound packet.

Once this passes, the same project is the base for the Pro DJ Link
proxy/emulator (UDP 50000 announce + 50002 status).
