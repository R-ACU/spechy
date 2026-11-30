# TESTCODE (2026-11-29): builds a sandbox Spechy-Setup.exe with the dummy payload.
# Output: installer\target\sandbox\release\Spechy-Setup.exe. Every side effect of that build
# goes to %TEMP%\spechy-setup-sandbox (never the real Run key, desktop or settings).
# Remove together with dummy-payload\ and the `sandbox` feature.
$ErrorActionPreference = 'Stop'
$here = $PSScriptRoot
$installer = Split-Path $here -Parent
& cargo build --release --manifest-path (Join-Path $here 'Cargo.toml')
if ($LASTEXITCODE -ne 0) { throw "dummy payload build failed ($LASTEXITCODE)" }
$env:SPECHY_PAYLOAD = Join-Path $here 'target\release\dummy-payload.exe'
$env:SPECHY_EXE_BYTES = '8539136'
& cargo build --release --features sandbox --manifest-path (Join-Path $installer 'Cargo.toml') --target-dir (Join-Path $installer 'target\sandbox')
$code = $LASTEXITCODE
Remove-Item Env:SPECHY_PAYLOAD, Env:SPECHY_EXE_BYTES
if ($code -ne 0) { throw "sandbox setup build failed ($code)" }
Get-Item (Join-Path $installer 'target\sandbox\release\Spechy-Setup.exe')
