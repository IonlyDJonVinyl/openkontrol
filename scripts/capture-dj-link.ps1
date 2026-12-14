[CmdletBinding()]
param(
    [ValidateSet("pcap", "pcapng")][string]$Format = "pcap",
    [Parameter(Mandatory)][string]$Interface,
    [switch]$IncludeSimulator,
    [Parameter(Mandatory)][string]$Output,
    [ValidateRange(1, 3600)][int]$Seconds = 60
)
$ErrorActionPreference = 'Stop'
if (Test-Path -LiteralPath $Output) { throw 'Capture already exists.' }
$filter = if ($IncludeSimulator) { 'udp portrange 50000-50002 or udp portrange 50004-50005' } else { 'udp portrange 50000-50002' }
& tshark -i $Interface -f $filter -a "duration:$Seconds" -F $Format -w $Output
if ($LASTEXITCODE -ne 0) { throw "Capture failed with exit code $LASTEXITCODE." }
