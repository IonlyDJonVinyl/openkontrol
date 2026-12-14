[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [string]$Installer,

    [Parameter(Mandatory)]
    [switch]$DisposableVM
)

$ErrorActionPreference = 'Stop'
if (!$DisposableVM) { throw 'Run the installer acceptance test inside a disposable clean Windows VM.' }
$setup = (Resolve-Path -LiteralPath $Installer).Path
$msi = [IO.Path]::GetExtension($setup) -eq '.msi'
if (!$msi -and [IO.Path]::GetExtension($setup) -ne '.exe') {
    throw 'Select an OpenKontrol MSI or NSIS Setup EXE.'
}
$configPath = Join-Path $env:APPDATA 'com.openkontrol.app/config.json'
if (Test-Path -LiteralPath $configPath) { throw "Existing OpenKontrol config found at $configPath." }
if (Get-Process '*openkontrol*' -ErrorAction SilentlyContinue) { throw 'OpenKontrol is already running.' }
$root = Join-Path ([IO.Path]::GetTempPath()) ("OpenKontrol-install-test-" + [Guid]::NewGuid())
$profilesBefore = @(Get-NetFirewallProfile | Sort-Object Name | Select-Object Name,Enabled,DefaultInboundAction,DefaultOutboundAction | ConvertTo-Json -Compress)

if ($msi) {
    $install = Start-Process -FilePath msiexec.exe -ArgumentList "/i `"$setup`" /qn /norestart INSTALLDIR=`"$root`"" -Wait -PassThru -WindowStyle Hidden
} else {
    $install = Start-Process -FilePath $setup -ArgumentList "/S /D=$root" -Wait -PassThru -WindowStyle Hidden
}
if ($install.ExitCode -ne 0) { throw "Installer returned $($install.ExitCode)." }
$app = Get-ChildItem -LiteralPath $root -File -Filter '*.exe' |
    Where-Object Name -NotMatch 'uninstall|webview' | Select-Object -First 1
if (!$app) { throw 'Installed desktop executable not found.' }

$desktop = Start-Process -FilePath $app.FullName -WorkingDirectory $root -PassThru -WindowStyle Hidden
try {
    $status = $null
    $webviewReady = $false
    $deadline = [DateTime]::UtcNow.AddSeconds(45)
    while ([DateTime]::UtcNow -lt $deadline) {
        $desktop.Refresh()
        if ($desktop.HasExited) { throw "Desktop stopped early with exit code $($desktop.ExitCode)." }
        try {
            $status = Invoke-RestMethod 'http://127.0.0.1:8080/status' -TimeoutSec 2
            $webviewReady = $desktop.MainWindowHandle -ne 0 -or [bool](Get-CimInstance Win32_Process -Filter "ParentProcessId=$($desktop.Id) AND Name='msedgewebview2.exe'")
            if ($webviewReady) { break }
        } catch {}
        Start-Sleep -Milliseconds 400
    }
    $desktop.Refresh()
    if (!$status -or !$webviewReady) { throw 'Desktop window or bridge did not start.' }
    if (!$status.show.required -or $status.show.armed) { throw 'Fail-closed first run check failed.' }
    $config = Get-Content -Raw -LiteralPath $configPath | ConvertFrom-Json
    if (!$config.require_show_arm -or $config.api.bind_address -ne '127.0.0.1') {
        throw 'Unexpected first-run config or non-loopback API.'
    }
    $packet = New-Object byte[] 36
    [Text.Encoding]::ASCII.GetBytes('Qspt1WmJOL').CopyTo($packet, 0)
    $packet[10] = 6
    [Text.Encoding]::ASCII.GetBytes('CDJ-3000').CopyTo($packet, 12)
    $packet[24] = 1
    $packet[25] = 1
    ([byte[]](2, 0, 0, 0, 0, 1)).CopyTo($packet, 26)
    ([byte[]](127, 0, 0, 1)).CopyTo($packet, 32)
    $udp = [Net.Sockets.UdpClient]::new()
    try {
        $seen = $false
        for ($attempt = 0; $attempt -lt 8; $attempt++) {
            [void]$udp.Send($packet, $packet.Length, '127.0.0.1', 50000)
            Start-Sleep -Milliseconds 250
            $devices = Invoke-RestMethod 'http://127.0.0.1:8080/devices' -TimeoutSec 2
            if ($devices | Where-Object { $_.ip -eq '127.0.0.1' -and $_.player_number -eq 1 }) {
                $seen = $true
                break
            }
        }
        if (!$seen) { throw 'The installed app did not surface the synthetic UDP discovery packet.' }
    } finally { $udp.Dispose() }

    $profilesAfter = @(Get-NetFirewallProfile | Sort-Object Name | Select-Object Name,Enabled,DefaultInboundAction,DefaultOutboundAction | ConvertTo-Json -Compress)
    if (Compare-Object $profilesBefore $profilesAfter) { throw 'Installer or first run changed firewall profile policy.' }
    Write-Output 'PASS: installation, desktop and bridge, secure defaults, local UDP discovery, unchanged firewall profiles.'
} finally {
    $desktop.Refresh()
    if (!$desktop.HasExited) {
        [void]$desktop.CloseMainWindow()
        if (!$desktop.WaitForExit(10000)) {
            Stop-Process -Id $desktop.Id
        }
    }
}
if ($msi) {
    $removal = Start-Process -FilePath msiexec.exe -ArgumentList "/x `"$setup`" /qn /norestart" -Wait -PassThru -WindowStyle Hidden
} else {
    $uninstaller = Get-ChildItem -LiteralPath $root -Filter 'uninstall*.exe' -File | Select-Object -First 1
    if (!$uninstaller) { throw 'Installed uninstaller not found.' }
    $removal = Start-Process -FilePath $uninstaller.FullName -ArgumentList '/S' -Wait -PassThru -WindowStyle Hidden
}
if ($removal.ExitCode -ne 0 -or (Test-Path -LiteralPath $app.FullName)) { throw 'Uninstall check failed.' }
Write-Output 'PASS: silent uninstall removed the installed executable.'
