# Genera pc\dist\AudioWiFiCast-Setup-<version>.exe con NSIS (makensis en $env:MAKENSIS, en el PATH
# o en ${env:ProgramFiles(x86)}\NSIS). La versión sale de tauri.conf.json, salvo que se pase -Version.
# Antes hay que compilar el panel en release (ver pc\README.md).
param([string]$Version)
$ErrorActionPreference = 'Stop'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
if (-not $Version) {
  $conf = Join-Path $here '..\awc-panel\src-tauri\tauri.conf.json'
  $Version = (Get-Content -Raw -Encoding UTF8 $conf | ConvertFrom-Json).version
  if (-not $Version) { throw "No hay version en ${conf}" }
}
$exe = Join-Path $here '..\target\release\awc-panel.exe'
if (-not (Test-Path $exe)) { throw "No existe ${exe}. Compila el panel en release primero." }
$nsis = $env:MAKENSIS
if (-not $nsis) {
  $cmd = Get-Command 'makensis.exe' -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
  if ($cmd) { $nsis = $cmd.Source }
}
if (-not $nsis -and ${env:ProgramFiles(x86)}) {
  $porDefecto = Join-Path ${env:ProgramFiles(x86)} 'NSIS\makensis.exe'
  if (Test-Path $porDefecto) { $nsis = $porDefecto }
}
if (-not $nsis) { throw 'No encuentro makensis.exe: instala NSIS 3 o define $env:MAKENSIS con su ruta.' }
New-Item -ItemType Directory -Force (Join-Path $here '..\dist') | Out-Null
Push-Location $here
try {
  & $nsis /V2 "/DVERSION=$Version" 'audio-wifi-cast.nsi'
  if ($LASTEXITCODE -ne 0) { throw "makensis fallo con codigo ${LASTEXITCODE}" }
} finally { Pop-Location }
Get-ChildItem (Join-Path $here '..\dist') -Filter '*.exe' | Select-Object Name, @{n='MB';e={[math]::Round($_.Length/1MB,2)}}
