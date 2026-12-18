# Packs the donation page for people who don't program: dist\NexaraLive-donaciones.zip
# The guide (nexara.lat/live/donaciones) links to this name in the latest release.
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot)
$stage = Join-Path (Get-Location) 'dist\donaciones'
$zip = Join-Path (Get-Location) 'dist\NexaraLive-donaciones.zip'
if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
New-Item -ItemType Directory $stage | Out-Null
$files = 'LEEME.txt', 'publicar.cmd', 'preparar.ps1', 'publicar.mjs', 'worker.js', 'pagina.js', 'wrangler.toml', 'package.json', 'package-lock.json', 'fuentes'
foreach ($file in $files) { Copy-Item "donaciones\$file" $stage -Recurse }
Copy-Item LICENSE $stage
if (Test-Path $zip) { Remove-Item $zip }
Compress-Archive -Path (Join-Path $stage '*') -DestinationPath $zip
Remove-Item $stage -Recurse -Force
Write-Host "Package: $zip"
