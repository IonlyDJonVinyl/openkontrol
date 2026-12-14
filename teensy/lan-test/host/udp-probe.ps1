param(
  [string]$TeensyIp = "192.0.2.50",
  [int]$Port = 50000,
  [int]$TimeoutMs = 5000
)

# Bind the same port the daemon uses, so the firewall rule for UDP 50000
# covers the reply too. The Teensy also sends its beacons here.
$udp = New-Object System.Net.Sockets.UdpClient($Port)
$udp.Client.ReceiveTimeout = 500
$message = [Text.Encoding]::ASCII.GetBytes("OKPING from laptop")

try {
  [void]$udp.Send($message, $message.Length, $TeensyIp, $Port)
  $deadline = (Get-Date).AddMilliseconds($TimeoutMs)
  $sawBeacon = $false

  while ((Get-Date) -lt $deadline) {
    try {
      $remote = New-Object System.Net.IPEndPoint([Net.IPAddress]::Any, 0)
      $data = $udp.Receive([ref]$remote)
      $text = [Text.Encoding]::ASCII.GetString($data)
      if ($text -like "OKPONG*") {
        "reply from $($remote.Address):$($remote.Port): $text"
        exit 0
      }
      if ($text -like "OKLAN*") {
        $sawBeacon = $true
        "beacon: $text"
      }
    } catch [System.Net.Sockets.SocketException] { }
  }

  if ($sawBeacon) {
    "beacons received, but no OKPONG reply from ${TeensyIp}:${Port}"
  } else {
    "NO REPLY and NO BEACONS from ${TeensyIp}:${Port}"
  }
  exit 1
} finally {
  $udp.Close()
}
