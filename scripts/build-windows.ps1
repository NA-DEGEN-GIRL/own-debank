# Builds the Windows app into out\own-debank.exe.
param([ValidateSet('release', 'quick')][string]$Profile = 'release', [switch]$Mock)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$root = Split-Path $PSScriptRoot
$target = $env:CARGO_TARGET_DIR ? $env:CARGO_TARGET_DIR : "$root\target"
$features = $Mock ? @('--features', 'mock') : @()
Push-Location $root
try {
    cargo build -p own-debank-desktop --profile $Profile @features
    New-Item -ItemType Directory -Force out | Out-Null
    $exe = $Mock ? 'out\own-debank-mock.exe' : 'out\own-debank.exe'
    Copy-Item "$target\$Profile\own-debank.exe" $exe
    Get-Item $exe | Select-Object Name, Length
} finally { Pop-Location }
