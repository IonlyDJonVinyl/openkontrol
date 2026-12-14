// OpenKontrol Teensy 4.1 Pro DJ Link deck generator.
//
// Emulates four CDJ-3000s on the wired LAN, with four distinct synthetic
// tracks (waveform, title, BPM, duration) and random On-Air changes. There is
// no audio and no SD card: Pro DJ Link only carries metadata and transport.
//
// Use DHCP on a LAN and link-local IPv4 on direct links.

#include <Arduino.h>
#include <math.h>
#include <string.h>
#include <NativeEthernet.h>
#include <NativeEthernetUdp.h>

namespace {

constexpr uint8_t DECK_COUNT = 4;
constexpr uint16_t PORT_ANNOUNCE = 50000;
constexpr uint16_t PORT_STATUS = 50002;
constexpr uint16_t PORT_TRACK_INFO = 50004;
constexpr uint16_t PORT_POSITION = 50005;

constexpr uint32_t ANNOUNCE_MS = 1500;
constexpr uint32_t TRACK_INFO_MS = 1500;
constexpr uint32_t STATUS_MS = 50;
constexpr uint32_t POSITION_MS = 50;

byte hostMac[] = {0x02, 0x4F, 0x4B, 0x00, 0x00, 0x50};
IPAddress ip;
const IPAddress broadcast(255, 255, 255, 255);

EthernetUDP udp;

constexpr size_t PEAK_COUNT = 1024;
constexpr double TRACK_SECONDS = 300.0;

struct Deck {
  uint8_t player;
  const char *title;
  const char *artist;
  double bpm;
  double position;
  double cues[4];
  uint8_t cue_count;
  uint8_t peaks[PEAK_COUNT];
  bool playing;
  bool on_air;
  bool master;
  bool sync;
};

Deck decks[DECK_COUNT];
uint32_t lastAnnounce = 0;
uint32_t lastTrackInfo = 0;
uint32_t lastStatus = 0;
uint32_t lastPosition = 0;
uint32_t nextOnAir = 0;
uint32_t lastLog = 0;
uint32_t packetsOut = 0;
uint32_t lcg = 0x13579BDFu;

uint32_t nextRandom() {
  lcg = lcg * 1664525u + 1013904223u;
  return lcg;
}

uint8_t clampByte(int value) {
  if (value < 0) return 0;
  if (value > 255) return 255;
  return static_cast<uint8_t>(value);
}

void makeWaveform(Deck &deck) {
  const uint8_t kind = static_cast<uint8_t>(deck.player - 1);
  for (size_t i = 0; i < PEAK_COUNT; i++) {
    const double t = static_cast<double>(i) / PEAK_COUNT;
    const int beat = static_cast<int>(i) % 32;
    int value = 0;
    switch (kind) {
      case 0:  // four-on-the-floor: strong kick every 32 bins
        value = 40 + static_cast<int>(210.0 * exp(-beat / 5.0));
        value += static_cast<int>(nextRandom() % 28);
        break;
      case 1:  // dense techno: constant energy with transients
        value = 150 + static_cast<int>(nextRandom() % 80);
        if (beat < 6) value += 45;
        break;
      case 2:  // build: quiet first half, loud second half
        value = t < 0.5 ? 35 + static_cast<int>(nextRandom() % 25)
                        : 190 + static_cast<int>(nextRandom() % 60);
        if (beat < 5) value += 25;
        break;
      default:  // break: loud / quiet / loud
        value = (t > 0.28 && t < 0.55) ? 30 + static_cast<int>(nextRandom() % 20)
                                       : 175 + static_cast<int>(nextRandom() % 65);
        if (beat < 5) value += 30;
        break;
    }
    deck.peaks[i] = clampByte(value);
  }
}

void initDeck(Deck &deck, uint8_t player, const char *title, const char *artist,
              double bpm) {
  deck.player = player;
  deck.title = title;
  deck.artist = artist;
  deck.bpm = bpm;
  deck.position = 0.0;
  deck.cues[0] = 0.0;
  deck.cues[1] = 30.0;
  deck.cues[2] = 90.0;
  deck.cues[3] = 150.0;
  deck.cue_count = 4;
  deck.playing = true;
  deck.on_air = false;
  deck.master = player == 1;
  deck.sync = false;  // the decks have different BPMs, so do not claim sync
  makeWaveform(deck);
}

void sendPacket(const IPAddress &to, uint16_t port, const uint8_t *data,
                size_t length) {
  if (udp.beginPacket(to, port) == 0) return;
  udp.write(data, length);
  if (udp.endPacket() == 1) {
    packetsOut++;
  }
}

void sendAnnounce(const Deck &deck) {
  uint8_t pkt[36] = {0};
  const uint8_t magic[10] = {'Q', 's', 'p', 't', '1', 'W', 'm', 'J', 'O', 'L'};
  memcpy(pkt, magic, sizeof(magic));
  pkt[10] = 0x06;  // keep-alive
  pkt[11] = 0x00;
  const char *name = "CDJ-3000";
  const size_t nameLen = strnlen(name, 12);
  memcpy(&pkt[12], name, nameLen);
  pkt[24] = deck.player;
  pkt[25] = 0x01;  // CDJ/player
  pkt[26] = 0x02;
  pkt[27] = 0x4F;
  pkt[28] = 0x4B;
  pkt[29] = 0x00;
  pkt[30] = 0x00;
  pkt[31] = deck.player;
  pkt[32] = ip[0];
  pkt[33] = ip[1];
  pkt[34] = ip[2];
  pkt[35] = ip[3];
  sendPacket(broadcast, PORT_ANNOUNCE, pkt, sizeof(pkt));

}

void sendStatus(const Deck &deck) {
  uint8_t pkt[0xd4] = {0};
  const uint8_t magic[10] = {'Q', 's', 'p', 't', '1', 'W', 'm', 'J', 'O', 'L'};
  memcpy(pkt, magic, sizeof(magic));
  pkt[10] = 0x0a;
  pkt[20] = 0x03;  // CDJ status subtype
  pkt[21] = deck.player;
  pkt[24] = deck.player;
  pkt[27] = deck.playing ? 0x01 : 0x00;

  // Pitch 1 = 100000 (0%). Same encoding as the simulator.
  pkt[0x8d] = 10;
  pkt[0x8e] = 0;
  pkt[0x8f] = 0;

  uint8_t flags = 0;
  if (deck.playing) flags |= 0x40;
  if (deck.master) flags |= 0x20;
  if (deck.sync) flags |= 0x10;
  if (deck.on_air) flags |= 0x08;
  pkt[0x89] = flags;

  const double beatDuration = 60.0 / deck.bpm;
  const uint32_t beatCounter =
      static_cast<uint32_t>(deck.position / beatDuration) + 1;
  const uint8_t beatInBar = static_cast<uint8_t>((beatCounter - 1) % 4) + 1;
  const uint32_t bar = (beatCounter - 1) / 4 + 1;

  const uint16_t rawBpm = static_cast<uint16_t>(round(deck.bpm * 100.0));
  pkt[0x92] = static_cast<uint8_t>(rawBpm >> 8);
  pkt[0x93] = static_cast<uint8_t>(rawBpm & 0xff);

  pkt[0xa0] = static_cast<uint8_t>(beatCounter >> 24);
  pkt[0xa1] = static_cast<uint8_t>(beatCounter >> 16);
  pkt[0xa2] = static_cast<uint8_t>(beatCounter >> 8);
  pkt[0xa3] = static_cast<uint8_t>(beatCounter);
  pkt[0xa6] = beatInBar;
  (void)bar;

  sendPacket(broadcast, PORT_STATUS, pkt, sizeof(pkt));
}

void sendPosition(const Deck &deck) {
  uint8_t pkt[13] = {'O', 'K', 'P', 'S', 0, 0, 0, 0, 0, 0, 0, 0, 0};
  pkt[4] = deck.player;
  const double position = deck.position;
  memcpy(&pkt[5], &position, sizeof(double));
  sendPacket(broadcast, PORT_POSITION, pkt, sizeof(pkt));
}

void sendTrackInfo(const Deck &deck) {
  uint8_t pkt[1400];
  size_t pos = 0;
  pkt[pos++] = 'O';
  pkt[pos++] = 'K';
  pkt[pos++] = 'T';
  pkt[pos++] = 'I';
  pkt[pos++] = deck.player;

  const size_t titleLen = strnlen(deck.title, 255);
  pkt[pos++] = static_cast<uint8_t>(titleLen);
  memcpy(&pkt[pos], deck.title, titleLen);
  pos += titleLen;

  const size_t artistLen = strnlen(deck.artist, 255);
  pkt[pos++] = static_cast<uint8_t>(artistLen);
  memcpy(&pkt[pos], deck.artist, artistLen);
  pos += artistLen;

  const double duration = TRACK_SECONDS;
  memcpy(&pkt[pos], &duration, sizeof(double));
  pos += sizeof(double);

  pkt[pos++] = static_cast<uint8_t>(PEAK_COUNT & 0xff);
  pkt[pos++] = static_cast<uint8_t>((PEAK_COUNT >> 8) & 0xff);
  memcpy(&pkt[pos], deck.peaks, PEAK_COUNT);
  pos += PEAK_COUNT;

  pkt[pos++] = deck.cue_count;
  for (uint8_t i = 0; i < deck.cue_count; i++) {
    memcpy(&pkt[pos], &deck.cues[i], sizeof(double));
    pos += sizeof(double);
  }

  sendPacket(broadcast, PORT_TRACK_INFO, pkt, pos);
}

void updateOnAir(uint32_t now) {
  if (now < nextOnAir) return;
  const uint8_t primary = static_cast<uint8_t>(nextRandom() % DECK_COUNT);
  const bool addSecond = (nextRandom() % 4) == 0;
  uint8_t secondary = primary;
  if (addSecond) {
    secondary = static_cast<uint8_t>((primary + 1 + nextRandom() % (DECK_COUNT - 1)) % DECK_COUNT);
  }
  for (uint8_t i = 0; i < DECK_COUNT; i++) {
    decks[i].on_air = (i == primary) || (addSecond && i == secondary);
  }
  nextOnAir = now + 6000 + (nextRandom() % 8000);
  Serial.print("on-air:");
  for (uint8_t i = 0; i < DECK_COUNT; i++) {
    if (decks[i].on_air) {
      Serial.print(' ');
      Serial.print(decks[i].player);
    }
  }
  Serial.println();
}

void logState(uint32_t now) {
  if (now - lastLog < 5000) return;
  lastLog = now;
  Serial.print("alive tx=");
  Serial.print(packetsOut);
  for (uint8_t i = 0; i < DECK_COUNT; i++) {
    const Deck &d = decks[i];
    Serial.print(" | ");
    Serial.print(d.player);
    Serial.print(' ');
    Serial.print(d.bpm, 1);
    Serial.print("bpm ");
    Serial.print(static_cast<unsigned long>(d.position));
    Serial.print("s");
    if (d.on_air) Serial.print(" AIR");
    if (d.master) Serial.print(" MST");
  }
  Serial.println();
}

}  // namespace

void setup() {
  Serial.begin(115200);
  delay(250);
  Serial.println();
  Serial.println("OpenKontrol Pro DJ Link deck generator");
  Serial.println("4 x CDJ-3000, no audio, no SD");

  // Seed the deterministic-ish waveform/air randomness from the clock.
  lcg ^= micros();

  if (!Ethernet.begin(hostMac, 4000, 1000)) {
    const IPAddress linkLocal(169, 254, 1 + hostMac[4] % 254, 1 + hostMac[5] % 254);
    Ethernet.begin(hostMac, linkLocal, IPAddress(0, 0, 0, 0),
                   IPAddress(0, 0, 0, 0), IPAddress(255, 255, 0, 0));
  }
  ip = Ethernet.localIP();
  if (!udp.begin(PORT_STATUS)) {
    Serial.println("ERROR: UDP begin failed");
  }
  Serial.print("IP ");
  Serial.print(ip[0]);
  Serial.print('.');
  Serial.print(ip[1]);
  Serial.print('.');
  Serial.print(ip[2]);
  Serial.print('.');
  Serial.println(ip[3]);
  Serial.println("Broadcasting deck data on the local Ethernet segment.");
  Serial.print("link ");
  Serial.println(Ethernet.linkStatus() == LinkON ? "ON" : "OFF");

  initDeck(decks[0], 1, "Demo 124 - Opening", "OpenKontrol", 124.0);
  initDeck(decks[1], 2, "Demo 126 - Pressure", "OpenKontrol", 126.0);
  initDeck(decks[2], 3, "Demo 128 - Build", "OpenKontrol", 128.0);
  initDeck(decks[3], 4, "Demo 132 - Peak", "OpenKontrol", 132.0);
  decks[0].on_air = true;

  const uint32_t now = millis();
  lastAnnounce = now - ANNOUNCE_MS;
  lastTrackInfo = now - TRACK_INFO_MS;
  lastStatus = now - STATUS_MS;
  lastPosition = now - POSITION_MS;
  nextOnAir = now + 4000;
}

void loop() {
  static uint32_t lastTick = millis();
  const uint32_t now = millis();
  const double dt = (now - lastTick) / 1000.0;
  lastTick = now;

  for (uint8_t i = 0; i < DECK_COUNT; i++) {
    Deck &d = decks[i];
    if (d.playing) {
      d.position += dt;
      if (d.position >= TRACK_SECONDS) {
        d.position = fmod(d.position, TRACK_SECONDS);
      }
    }
  }

  updateOnAir(now);
  Ethernet.maintain();
  ip = Ethernet.localIP();

  if (now - lastAnnounce >= ANNOUNCE_MS) {
    lastAnnounce = now;
    for (uint8_t i = 0; i < DECK_COUNT; i++) sendAnnounce(decks[i]);
  }

  if (now - lastTrackInfo >= TRACK_INFO_MS) {
    lastTrackInfo = now;
    for (uint8_t i = 0; i < DECK_COUNT; i++) sendTrackInfo(decks[i]);
  }

  if (now - lastStatus >= STATUS_MS) {
    lastStatus = now;
    for (uint8_t i = 0; i < DECK_COUNT; i++) sendStatus(decks[i]);
  }

  if (now - lastPosition >= POSITION_MS) {
    lastPosition = now;
    for (uint8_t i = 0; i < DECK_COUNT; i++) sendPosition(decks[i]);
  }

  logState(now);
  delay(2);
}
