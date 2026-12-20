# Registers the current user's native-messaging host for Chrome and Edge.
param([string] $Exe = (Join-Path $PSScriptRoot 'xdownload2.exe'), [switch] $Remove)
$ErrorActionPreference = 'Stop'
$hostName = 'org.xdownload2.bridge'
$keys = @("HKCU:\Software\Google\Chrome\NativeMessagingHosts\$hostName",
          "HKCU:\Software\Microsoft\Edge\NativeMessagingHosts\$hostName")
$manifest = Join-Path $env:APPDATA 'Xdownload2\browser-host.json'
if ($Remove) {
    foreach ($key in $keys) {
        if (Test-Path -LiteralPath $key) { Remove-Item -LiteralPath $key }
    }
    if (Test-Path -LiteralPath $manifest) { Remove-Item -LiteralPath $manifest }
    return
}
$path = (Get-Item -LiteralPath $Exe).FullName
$config = @{
    name = $hostName
    description = 'Open a selected URL in Xdownload2'
    path = $path
    type = 'stdio'
    allowed_origins = @('chrome-extension://abpfjpenmlldgdbpkbdngnaecmmfojkm/')
}
[IO.Directory]::CreateDirectory((Split-Path $manifest)) | Out-Null
[IO.File]::WriteAllText($manifest, ($config | ConvertTo-Json))
foreach ($key in $keys) {
    New-Item -Path $key -Force | Out-Null
    Set-Item -LiteralPath $key -Value $manifest
}
Write-Host "Load the extension folder in Chrome or Edge: $(Join-Path $PSScriptRoot 'extension')"
