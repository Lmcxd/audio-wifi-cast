# Genera pc\dist\AudioWiFiCast-Setup-<version>.exe con NSIS (makensis en el PATH o en $env:MAKENSIS).
# Antes hay que compilar el panel en release (ver pc\README.md).
param([string]$Version = '0.1.0')
$ErrorActionPreference = 'Stop'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$exe = Join-Path $here '..\target\release\awc-panel.exe'
if (-not (Test-Path $exe)) { throw "No existe ${exe}. Compila el panel en release primero." }
New-Item -ItemType Directory -Force (Join-Path $here '..\dist') | Out-Null
Push-Location $here
try {
  $nsis = if ($env:MAKENSIS) { $env:MAKENSIS } else { 'makensis.exe' }
  & $nsis /V2 "/DVERSION=$Version" 'audio-wifi-cast.nsi'
  if ($LASTEXITCODE -ne 0) { throw "makensis fallo con codigo ${LASTEXITCODE}" }
} finally { Pop-Location }
Get-ChildItem (Join-Path $here '..\dist') -Filter '*.exe' | Select-Object Name, @{n='MB';e={[math]::Round($_.Length/1MB,2)}}
