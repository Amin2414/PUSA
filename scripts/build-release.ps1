# Builds a release: GUI executable, setup executable, portable ZIP and setup
# ZIP, and signs everything that can be signed when a certificate is configured.
#
# Unsigned builds are fine for development. For distribution, point these
# environment variables at an Authenticode certificate and Windows Defender,
# SmartScreen and Smart App Control will treat the download as trusted:
#
#   $env:PUSA_SIGN_PFX       = 'C:\cert\pusa.pfx'      # file-based certificate
#   $env:PUSA_SIGN_PASSWORD  = '...'                    # its password
#   # or use a certificate already installed in the Windows certificate store:
#   $env:PUSA_SIGN_THUMBPRINT = 'AB12CD...'             # CurrentUser\My
#   $env:PUSA_SIGN_TIMESTAMP  = 'http://timestamp.digicert.com'   # optional
#
# Usage:
#   powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1
#   powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1 -SkipTests

param(
    [switch]$SkipTests
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

function Find-SignTool {
    $onPath = Get-Command signtool.exe -ErrorAction SilentlyContinue
    if ($onPath) { return $onPath.Source }
    $kits = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin'
    if (-not (Test-Path $kits)) { return $null }
    Get-ChildItem $kits -Directory |
        Sort-Object Name -Descending |
        ForEach-Object { Join-Path $_.FullName 'x64\signtool.exe' } |
        Where-Object { Test-Path $_ } |
        Select-Object -First 1
}

$signTool = Find-SignTool
$signThumbprint = $env:PUSA_SIGN_THUMBPRINT
$signPfx = $env:PUSA_SIGN_PFX
$timestamp = if ($env:PUSA_SIGN_TIMESTAMP) { $env:PUSA_SIGN_TIMESTAMP } else { 'http://timestamp.digicert.com' }

function Sign-File([string]$path) {
    if (-not (Test-Path $path)) { throw "cannot sign missing file: $path" }
    if (-not $signTool) {
        Write-Host "signtool.exe not found; leaving $path unsigned."
        return
    }
    if ($signThumbprint) {
        & $signTool sign /sha1 $signThumbprint /fd SHA256 /tr $timestamp /td SHA256 $path
    } elseif ($signPfx) {
        if (-not $env:PUSA_SIGN_PASSWORD) { throw 'PUSA_SIGN_PFX is set but PUSA_SIGN_PASSWORD is empty' }
        & $signTool sign /f $signPfx /p $env:PUSA_SIGN_PASSWORD /fd SHA256 /tr $timestamp /td SHA256 $path
    } else {
        Write-Host "no certificate configured; leaving $path unsigned."
        return
    }
    if ($LASTEXITCODE -ne 0) { throw "signtool failed for $path" }
    & $signTool verify /pa /v $path | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "signature verification failed for $path" }
}

Write-Host '== cargo fmt =='
cargo fmt --all
if ($LASTEXITCODE -ne 0) { throw 'cargo fmt failed' }

if (-not $SkipTests) {
    Write-Host '== cargo test =='
    cargo test --workspace
    if ($LASTEXITCODE -ne 0) { throw 'tests failed' }
}

Write-Host '== cargo build --release =='
cargo build --release --workspace
if ($LASTEXITCODE -ne 0) { throw 'release build failed' }

# The GUI executable is signed before the setup embeds it, so the copy inside
# the setup payload carries the signature too.
Sign-File (Join-Path $root 'target\release\pusa.exe')

Write-Host '== building PUSA_Setup.exe =='
cargo run --release --example make_pusa_setup
if ($LASTEXITCODE -ne 0) { throw 'setup build failed' }

# Signing must happen after the payload is appended; otherwise the signature
# would cover only the stub and the file would be rejected.
Sign-File (Join-Path $root 'dist\PUSA_Setup.exe')

Write-Host '== packaging =='
$portable = Join-Path $root 'dist\PUSA-portable-win64'
Copy-Item (Join-Path $root 'target\release\pusa.exe') (Join-Path $portable 'pusa.exe') -Force
Compress-Archive -Path (Join-Path $portable '*') -DestinationPath (Join-Path $root 'dist\PUSA-portable-win64.zip') -Force

$staging = Join-Path $root 'dist\setup-zip'
if (Test-Path $staging) { Remove-Item $staging -Recurse -Force }
New-Item -ItemType Directory -Path $staging | Out-Null
Copy-Item (Join-Path $root 'dist\PUSA_Setup.exe') $staging -Force
$version = (Select-String -Path (Join-Path $root 'Cargo.toml') -Pattern '^version = "(.+)"$').Matches[0].Groups[1].Value
@(
    "PUSA $version setup",
    "",
    "Run PUSA_Setup.exe to install PUSA for the current user.",
    "If Windows or the browser blocked the plain .exe download, extract this",
    "ZIP first, then right-click PUSA_Setup.exe, choose Properties, tick",
    "Unblock and run it again.",
    "",
    "Setup log: %TEMP%\PUSA_Setup.log"
) | Set-Content (Join-Path $staging 'README.txt') -Encoding ASCII
Compress-Archive -Path (Join-Path $staging '*') -DestinationPath (Join-Path $root 'dist\PUSA-Setup-win64.zip') -Force

Get-ChildItem (Join-Path $root 'dist\PUSA_Setup.exe'),
              (Join-Path $root 'dist\PUSA-Setup-win64.zip'),
              (Join-Path $root 'dist\PUSA-portable-win64.zip') |
    ForEach-Object {
        $hash = (Get-FileHash $_.FullName -Algorithm SHA256).Hash
        '{0}  {1} bytes  SHA256 {2}' -f $_.Name, $_.Length, $hash
    }
