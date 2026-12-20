# Builds the files to upload to the portal into dist\:
#   xdownload2.exe         the app
#   xdownload2.exe.sha256  its SHA-256 (sha256sum format)
#   xdownload2.json        what the app's update check reads: { version, url, sha256 }
#
# Usage:  pwsh packaging\release.ps1 [-SkipTests] [-CertThumbprint <thumbprint>]
# With -CertThumbprint (a code-signing certificate in the user's store) the exe is signed
# before the hash is taken. Without it the exe is unsigned and Windows SmartScreen warns.
param(
    [switch] $SkipTests,
    [string] $CertThumbprint = '',
    [string] $BaseUrl = 'https://xtool.duckdns.org/dl'
)
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot)
$env:PATH = "$HOME\.cargo\bin;$env:PATH"

function Invoke-Checked([string] $What, [scriptblock] $Command) {
    & $Command
    if ($LASTEXITCODE -ne 0) { throw "$What failed (exit $LASTEXITCODE)" }
}

$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
if (-not (Select-String -Path CHANGELOG.md -Pattern "^## $([regex]::Escape($version))" -Quiet)) {
    throw "CHANGELOG.md has no entry for $version"
}
if (-not (Select-String -Path assets\xdownload2.manifest -Pattern "version=`"$([regex]::Escape($version)).0`"" -Quiet)) {
    throw "assets\xdownload2.manifest does not carry version $version.0"
}

$root = (Resolve-Path -LiteralPath .).Path
$target = Join-Path $root 'target/x86_64-pc-windows-msvc/release/xdownload2.exe'
$dist = Join-Path $root 'dist'
$previous = Join-Path $root '.dist-previous'
$stage = Join-Path $root ('.dist-stage-' + [guid]::NewGuid().ToString('N'))
[IO.Directory]::CreateDirectory((Join-Path $root 'target')) | Out-Null
$lock = [IO.File]::Open((Join-Path $root 'target/release-package.lock'), 'OpenOrCreate', 'ReadWrite', 'None')

function Remove-GeneratedFolder([string] $Folder) {
    if (-not (Test-Path -LiteralPath $Folder)) { return }
    $resolved = (Resolve-Path -LiteralPath $Folder).Path
    if ($resolved -notin @($stage, $previous) -or (Split-Path $resolved) -ne $root) { throw "Unexpected package path $resolved" }
    if ((Get-Item -LiteralPath $resolved -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Unexpected linked package directory $resolved" }
    foreach ($name in 'xdownload2.exe','xdownload2.exe.sha256','xdownload2.json','xdownload2-browser.zip') {
        $file = Join-Path $resolved $name
        if ([IO.File]::Exists($file)) { Remove-Item -LiteralPath $file -Force }
    }
    # Never remove unrelated files left in a package directory.
    if (-not (Get-ChildItem -LiteralPath $resolved -Force)) { [IO.Directory]::Delete($resolved) }
}

try {
    foreach ($folder in $dist, $previous) {
        if (Test-Path -LiteralPath $folder) {
            $item = Get-Item -LiteralPath $folder -Force
            if (-not $item.PSIsContainer -or $item.FullName -ne $folder -or
                ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw "Unexpected package directory $folder" }
        }
    }
    if ((Test-Path -LiteralPath $previous) -and -not (Test-Path -LiteralPath $dist)) {
        [IO.Directory]::Move($previous, $dist)
    }
    if (-not $SkipTests) {
        Invoke-Checked 'cargo test' { cargo test --release --locked }
    }
    Invoke-Checked 'cargo build' { cargo build --release --locked }
    if (-not (Test-Path $target)) { throw "build produced no $target" }

    New-Item -ItemType Directory -Path $stage | Out-Null
    $exe = Join-Path $stage 'xdownload2.exe'
    Copy-Item $target $exe

    if ($CertThumbprint) {
        $signtool = Get-ChildItem 'C:\Program Files (x86)\Windows Kits\10\bin\*\x64\signtool.exe' | Sort-Object FullName | Select-Object -Last 1
        if (-not $signtool) { throw 'signtool.exe not found (install the Windows SDK)' }
        Invoke-Checked 'signtool' { & $signtool.FullName sign /sha1 $CertThumbprint /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 $exe }
    }

    # The hash is taken last, from the exact file that will be uploaded.
    $hash = (Get-FileHash $exe -Algorithm SHA256).Hash.ToLower()
    "$hash  xdownload2.exe" | Set-Content -LiteralPath (Join-Path $stage 'xdownload2.exe.sha256') -Encoding ascii
    [ordered]@{ version = $version; url = "$BaseUrl/xdownload2.exe"; sha256 = $hash } |
        ConvertTo-Json | Set-Content -LiteralPath (Join-Path $stage 'xdownload2.json') -Encoding utf8

    $fileVersion = (Get-Item $exe).VersionInfo.ProductVersion
    if ($fileVersion -ne $version) { throw "exe reports version $fileVersion, expected $version" }
    $signed = if ($CertThumbprint) { 'signed' } else { 'UNSIGNED' }
    $zip = Join-Path $stage 'xdownload2-browser.zip'
    Compress-Archive -Path 'browser\*' -DestinationPath $zip
    $archive = [IO.Compression.ZipFile]::OpenRead($zip)
    try {
        if (-not ($archive.Entries.FullName -replace '\\','/' -contains 'extension/manifest.json')) { throw 'Browser manifest missing from zip' }
    } finally { $archive.Dispose() }
    if ((Get-Content -Raw -LiteralPath (Join-Path $stage 'xdownload2.json') | ConvertFrom-Json).sha256 -ne $hash -or
        (Get-Content -Raw -LiteralPath (Join-Path $stage 'xdownload2.exe.sha256')).Trim() -ne "$hash  xdownload2.exe") { throw 'Package checksum mismatch' }

    if (Test-Path -LiteralPath $previous) {
        # Keep any additional user files from an earlier release in a separately named backup.
        [IO.Directory]::Move($previous, (Join-Path $root ('.dist-backup-' + [guid]::NewGuid().ToString('N'))))
    }
    if (Test-Path -LiteralPath $dist) { [IO.Directory]::Move($dist, $previous) }
    try { [IO.Directory]::Move($stage, $dist) }
    catch {
        if (Test-Path -LiteralPath $previous) { [IO.Directory]::Move($previous, $dist) }
        throw
    }
    try { Remove-GeneratedFolder $previous }
    catch { Write-Warning "New release is ready. Previous files retained at $previous ($($_.Exception.Message))" }
    Write-Host "dist ready: xdownload2.exe $version ($signed, $([math]::Round((Get-Item (Join-Path $dist 'xdownload2.exe')).Length / 1MB, 1)) MB)"
} finally {
    try { Remove-GeneratedFolder $stage } finally { $lock.Dispose() }
}
