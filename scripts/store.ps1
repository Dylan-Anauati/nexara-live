# Packs the version already built by scripts\package.ps1 for the Microsoft Store:
#
#   dist\NexaraLive-X.Y.Z-store.msix
#
# Same nexara-live.exe as the .zip. The package is NOT signed: the Store signs it on
# submission. resources\store\identidad.json must hold the values that Partner Center
# gives in Product identity; until then it has test ones and the Store rejects it.
#
#   -Layout   leaves the unpacked files in target\store, to register them for testing

param([switch]$Layout)
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot)
$root = (Get-Location).Path

$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.*)"' | Select-Object -First 1).Matches[0].Groups[1].Value
if ($version -notmatch '^\d+\.\d+\.\d+$') { throw "The Store needs an X.Y.Z version, not $version." }
$zip = Join-Path $root "dist\NexaraLive-$version-windows-x64.zip"
if (-not (Test-Path $zip)) { throw "Missing $zip. Run scripts\package.ps1 first." }

$kit = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\makeappx.exe" -ErrorAction SilentlyContinue |
    Sort-Object { [version]$_.Directory.Parent.Name } | Select-Object -Last 1
if (-not $kit) { throw 'makeappx.exe not found: install the Windows SDK.' }
$makepri = Join-Path $kit.DirectoryName 'makepri.exe'

$stage = Join-Path $root 'target\store'
if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
New-Item -ItemType Directory $stage | Out-Null
Expand-Archive $zip $stage
# Its instructions are about the .zip. The licenses and the source code do stay: GPL-3.0.
Remove-Item (Join-Path $stage 'LEEME.txt')
Copy-Item resources\store\Assets $stage -Recurse

$identity = Get-Content resources\store\identidad.json -Raw -Encoding UTF8 | ConvertFrom-Json
$manifest = [IO.File]::ReadAllText((Join-Path $root 'resources\store\AppxManifest.xml'))
# The Store rejects versions that start with 0 and keeps the fourth number for itself:
# the first one always goes up by one (0.4.1 -> 1.4.1.0), so the order never breaks.
$parts = $version.Split('.')
$values = @{ Version = "$([int]$parts[0] + 1).$($parts[1]).$($parts[2]).0" }
foreach ($field in 'Name', 'Publisher', 'PublisherDisplayName', 'DisplayName') { $values[$field] = $identity.$field }
foreach ($field in $values.Keys) {
    $manifest = $manifest.Replace("{$field}", [Security.SecurityElement]::Escape($values[$field]))
}
[IO.File]::WriteAllText((Join-Path $stage 'AppxManifest.xml'), $manifest)

# The index that finds each icon size (Square44x44Logo.scale-200.png...).
$config = Join-Path $root 'target\store-priconfig.xml'
& $makepri createconfig /cf $config /dq es-ES /pv 10.0.0 /o | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'makepri createconfig failed' }
# One index for every size: by default it splits them in packages that a lone .msix doesn't have.
[xml]$xml = Get-Content $config
$packaging = $xml.resources.SelectSingleNode('packaging')
if ($packaging) { [void]$xml.resources.RemoveChild($packaging); $xml.Save($config) }
& $makepri new /pr $stage /cf $config /of (Join-Path $stage 'resources.pri') /mn (Join-Path $stage 'AppxManifest.xml') /o | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'makepri new failed' }
Remove-Item $config

$msix = Join-Path $root "dist\NexaraLive-$version-store.msix"
& $kit.FullName pack /d $stage /p $msix /o | Select-Object -Last 2
if ($LASTEXITCODE -ne 0) { throw 'makeappx failed' }
if (-not $Layout) { Remove-Item $stage -Recurse -Force }

Write-Host "Store package: $msix (Store version $($values.Version))"
if ($identity.Publisher -eq 'CN=Prueba') { Write-Warning 'Test identity: fill resources\store\identidad.json before submitting.' }
