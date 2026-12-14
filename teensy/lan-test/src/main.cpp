// OpenKontrol Teensy 4.1 LAN proof.
//
// USB: serial console at 115200 (this is the "USB listen" side).
// LAN: NativeEthernet with a static address, UDP 50000 (the "LAN listen" side).
//
// It sends a beacon every second and answers any UDP packet with OKPONG, so the
// laptop can prove both directions without Wireshark or firewall rules:
//
//   .\host\udp-probe.ps1
//
// Configure both ends on an isolated bench link. The defaults use TEST-NET-1.

#include <Arduino.h>
#include <NativeEthernet.h>
#include <NativeEthernetUdp.h>

namespace {

byte mac[] = {0x02, 0x4F, 0x4B, 0x00, 0x00, 0x41};
IPAddress ip(192, 0, 2, 50);
IPAddress laptop(192, 0, 2, 144);
IPAddress broadcast(192, 0, 2, 255);
constexpr uint16_t kPort = 50000;

EthernetUDP udp;
uint32_t lastBeacon = 0;
uint32_t rxPackets = 0;
uint32_t txPackets = 0;

void printIp(const char *label, const IPAddress &addr) {
  Serial.print(label);
  Serial.print(addr[0]);
  Serial.print('.');
  Serial.print(addr[1]);
  Serial.print('.');
  Serial.print(addr[2]);
  Serial.print('.');
  Serial.println(addr[3]);
}

const char *linkLabel() {
  switch (Ethernet.linkStatus()) {
    case LinkON:
      return "ON";
    case LinkOFF:
      return "OFF";
    default:
      return "UNKNOWN";
  }
}

void sendText(const IPAddress &to, const char *text) {
  if (udp.beginPacket(to, kPort) == 0) {
    return;
  }
  udp.write(text);
  if (udp.endPacket() == 1) {
    txPackets++;
  }
}

void sendBeacon() {
  const IPAddress local = Ethernet.localIP();
  char msg[128];
  snprintf(msg, sizeof(msg), "OKLAN ip=%u.%u.%u.%u link=%s rx=%lu tx=%lu",
           local[0], local[1], local[2], local[3], linkLabel(),
           static_cast<unsigned long>(rxPackets),
           static_cast<unsigned long>(txPackets));
  sendText(broadcast, msg);
  sendText(laptop, msg);
}

}  // namespace

void setup() {
  Serial.begin(115200);
  delay(300);
  Serial.println();
  Serial.println("OpenKontrol Teensy 4.1 LAN test");
  Serial.println("USB serial is up. Initialising Ethernet...");

  Ethernet.begin(mac, ip);

  Serial.print("MAC ");
  for (uint8_t i = 0; i < sizeof(mac); i++) {
    if (mac[i] < 16) Serial.print('0');
    Serial.print(mac[i], HEX);
    if (i + 1 < sizeof(mac)) Serial.print(':');
  }
  Serial.println();
  printIp("IP  ", Ethernet.localIP());
  Serial.print("Link ");
  Serial.println(linkLabel());

  if (Ethernet.hardwareStatus() == EthernetNoHardware) {
    Serial.println("ERROR: no Ethernet hardware detected (4.1 Ethernet kit?)");
  }

  if (!udp.begin(kPort)) {
    Serial.println("ERROR: UDP begin failed");
  } else {
    Serial.print("UDP listening on ");
    Serial.println(kPort);
  }
}

void loop() {
  const uint32_t now = millis();

  if (now - lastBeacon >= 1000) {
    lastBeacon = now;
    sendBeacon();
    const IPAddress local = Ethernet.localIP();
    Serial.print("beacon tx=");
    Serial.print(static_cast<unsigned long>(txPackets));
    Serial.print(" link=");
    Serial.print(linkLabel());
    Serial.print(" ip=");
    Serial.print(local[0]);
    Serial.print('.');
    Serial.print(local[1]);
    Serial.print('.');
    Serial.print(local[2]);
    Serial.print('.');
    Serial.println(local[3]);
  }

  const int size = udp.parsePacket();
  if (size > 0) {
    char buffer[200];
    int n = udp.read(buffer, sizeof(buffer) - 1);
    if (n < 0) n = 0;
    buffer[n] = '\0';
    const IPAddress remote = udp.remoteIP();
    const uint16_t remotePort = udp.remotePort();
    rxPackets++;

    Serial.print("RX ");
    Serial.print(size);
    Serial.print(" bytes from ");
    Serial.print(remote[0]);
    Serial.print('.');
    Serial.print(remote[1]);
    Serial.print('.');
    Serial.print(remote[2]);
    Serial.print('.');
    Serial.print(remote[3]);
    Serial.print(':');
    Serial.print(remotePort);
    Serial.print(" -> ");
    Serial.println(buffer);

    char reply[160];
    const IPAddress local = Ethernet.localIP();
    snprintf(reply, sizeof(reply),
             "OKPONG ip=%u.%u.%u.%u link=%s rx=%lu tx=%lu",
             local[0], local[1], local[2], local[3], linkLabel(),
             static_cast<unsigned long>(rxPackets),
             static_cast<unsigned long>(txPackets));
    sendText(remote, reply);
  }

  delay(2);
}

