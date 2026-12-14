#Requires -RunAsAdministrator
[CmdletBinding(SupportsShouldProcess)]
param(
    [Parameter(Mandatory)]
    [string]$ProgramPath
)

$ErrorActionPreference = 'Stop'
$program = (Resolve-Path -LiteralPath $ProgramPath).Path
if ([IO.Path]::GetExtension($program) -ne '.exe') {
    throw 'Choose the installed OpenKontrol executable.'
}

$hash = [Security.Cryptography.SHA256]::Create()
try {
    $programKey = [BitConverter]::ToString($hash.ComputeHash(
        [Text.Encoding]::UTF8.GetBytes($program.ToLowerInvariant())
    )).Replace('-', '').Substring(0, 16)
} finally {
    $hash.Dispose()
}
$name = "OpenKontrol-DJLink-$programKey"
if ($PSCmdlet.ShouldProcess($program, 'Allow local DJ Link UDP on private and domain profiles')) {
    $existing = Get-NetFirewallRule -Name $name -ErrorAction SilentlyContinue
    if (!$existing) {
        New-NetFirewallRule -Name $name -DisplayName 'OpenKontrol DJ Link' -Program $program `
            -Direction Inbound -Action Allow -Protocol UDP -LocalPort 50000,50001,50002,50004,50005 `
            -RemoteAddress LocalSubnet -Profile Private,Domain | Out-Null
    }
    Get-NetFirewallRule -Name $name
}
