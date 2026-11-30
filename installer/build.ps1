# Builds Spechy-Setup.exe around a finished Tauri NSIS setup (used by scripts/release.ps1).
#   .\installer\build.ps1 -Payload src-tauri\target\release\bundle\nsis\Spechy_0.1.19_x64-setup.exe `
#       -Version 0.1.19 -ExeBytes (Get-Item src-tauri\target\release\spechy.exe).Length
# Output: installer\target\release\Spechy-Setup.exe (or <TargetDir>\release\Spechy-Setup.exe).
# Never redirect this script's output with *> or 2>&1: cargo reports progress on stderr.
param(
    [Parameter(Mandatory = $true)][string]$Payload,
    [Parameter(Mandatory = $true)][string]$Version,
    [Parameter(Mandatory = $true)][long]$ExeBytes,
    [string]$TargetDir
)
$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$payloadFile = Get-Item -LiteralPath $Payload
if ($payloadFile.Length -lt 1000000) { throw "The payload $($payloadFile.FullName) is too small for an NSIS setup." }
if ($Version -notmatch '^\d+\.\d+\.\d+$') { throw 'Use a stable three-part version.' }
$cargoArgs = @('build', '--release', '--locked', '--manifest-path', (Join-Path $root 'Cargo.toml'))
if ($TargetDir) { $cargoArgs += @('--target-dir', $TargetDir) }
$env:SPECHY_PAYLOAD = $payloadFile.FullName
$env:SPECHY_VERSION = $Version
$env:SPECHY_EXE_BYTES = "$ExeBytes"
try {
    & cargo @cargoArgs
    if ($LASTEXITCODE -ne 0) { throw "Spechy-Setup build failed with exit code $LASTEXITCODE" }
} finally {
    Remove-Item Env:SPECHY_PAYLOAD, Env:SPECHY_VERSION, Env:SPECHY_EXE_BYTES -ErrorAction SilentlyContinue
}
$out = if ($TargetDir) { Join-Path $TargetDir 'release\Spechy-Setup.exe' } else { Join-Path $root 'target\release\Spechy-Setup.exe' }
$setup = Get-Item -LiteralPath $out
if ($setup.VersionInfo.ProductVersion -ne $Version) { throw "Spechy-Setup.exe reports version $($setup.VersionInfo.ProductVersion), expected $Version." }
if ($setup.Length -le $payloadFile.Length) { throw 'Spechy-Setup.exe does not carry the NSIS setup.' }
$setup
