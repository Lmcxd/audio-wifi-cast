# Builds pc\dist\AudioWiFiCast-Setup-<version>.exe with NSIS (makensis in $env:MAKENSIS, on the PATH
# or in ${env:ProgramFiles(x86)}\NSIS). The version comes from tauri.conf.json unless -Version is passed.
# The panel must be built in release mode first (see pc\README.md).
param([string]$Version)
$ErrorActionPreference = 'Stop'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
if (-not $Version) {
  $conf = Join-Path $here '..\awc-panel\src-tauri\tauri.conf.json'
  $Version = (Get-Content -Raw -Encoding UTF8 $conf | ConvertFrom-Json).version
  if (-not $Version) { throw "No version in ${conf}" }
}
$exe = Join-Path $here '..\target\release\awc-panel.exe'
if (-not (Test-Path $exe)) { throw "${exe} does not exist. Build the panel in release mode first." }
$nsis = $env:MAKENSIS
if (-not $nsis) {
  $cmd = Get-Command 'makensis.exe' -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
  if ($cmd) { $nsis = $cmd.Source }
}
if (-not $nsis -and ${env:ProgramFiles(x86)}) {
  $defaultPath = Join-Path ${env:ProgramFiles(x86)} 'NSIS\makensis.exe'
  if (Test-Path $defaultPath) { $nsis = $defaultPath }
}
if (-not $nsis) { throw 'makensis.exe not found: install NSIS 3 or set $env:MAKENSIS to its path.' }
New-Item -ItemType Directory -Force (Join-Path $here '..\dist') | Out-Null
Push-Location $here
try {
  & $nsis /V2 "/DVERSION=$Version" 'audio-wifi-cast.nsi'
  if ($LASTEXITCODE -ne 0) { throw "makensis failed with exit code ${LASTEXITCODE}" }
} finally { Pop-Location }
Get-ChildItem (Join-Path $here '..\dist') -Filter '*.exe' | Select-Object Name, @{n='MB';e={[math]::Round($_.Length/1MB,2)}}
