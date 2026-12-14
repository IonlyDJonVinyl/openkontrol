[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Capture,
    [Parameter(Mandatory)][string]$Decoder
)
$ErrorActionPreference = 'Stop'
$inputPath = (Resolve-Path -LiteralPath $Capture).Path
$decoderPath = (Resolve-Path -LiteralPath $Decoder).Path
if ([IO.Path]::GetExtension($inputPath) -ieq ".pcap") {
    & $decoderPath $inputPath
    if ($LASTEXITCODE -ne 0) { throw "Offline decoder failed with exit code $LASTEXITCODE." }
    return
}
& {
    & tshark -r $inputPath -Y 'ip && (udp.dstport >= 50000 && udp.dstport <= 50002 || udp.dstport == 50004 || udp.dstport == 50005)' -T fields `
        -e frame.time_epoch -e ip.src -e udp.dstport -e udp.payload
    if ($LASTEXITCODE -ne 0) { throw "Could not read the capture (TShark exit code $LASTEXITCODE)." }
} | & $decoderPath
if ($LASTEXITCODE -ne 0) { throw "Offline decoder failed with exit code $LASTEXITCODE." }
