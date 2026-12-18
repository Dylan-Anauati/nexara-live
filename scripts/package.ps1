# Builds and packages the Cargo.toml version of NEXARA LIVE for Windows:
#
#   dist\NexaraLive-X.Y.Z-windows-x64.zip         the app, its licenses and its source code
#   dist\NexaraLive-X.Y.Z-windows-x64.zip.sha256  its checksum
#
# The source (this folder as it is, committed or not, minus .gitignore) goes inside
# because the GPL-3.0 requires offering it to whoever receives the app.
#
# NEXARA_BUILD_JOBS limits the parallel compilations (8 by default).

$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot)
$root = (Get-Location).Path

$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.*)"' | Select-Object -First 1).Matches[0].Groups[1].Value
$name = "NexaraLive-$version-windows-x64.zip"

$cargo = (Get-Command cargo -ErrorAction SilentlyContinue).Source
if (-not $cargo) { $cargo = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe' }
$env:PATH = "$(Split-Path $cargo);$env:PATH"

# Unlike a development build: the C runtime goes inside the .exe (other PCs may not
# have the Visual C++ one) and the paths of this PC, with the user name, stay out.
# It has its own target folder, so it doesn't invalidate the development build.
# C code (aws-lc) keeps the paths of its sources in the .exe and no flag reaches it:
# with the crates downloaded under the user profile they would carry the user name.
# The package gets a crate cache of its own outside the profile instead.
$env:CARGO_HOME = if ($env:NEXARA_CARGO_HOME) { $env:NEXARA_CARGO_HOME } else { Join-Path $env:SystemDrive 'nexara-cargo' }
$env:CARGO_ENCODED_RUSTFLAGS = @(
    '-Ctarget-feature=+crt-static'
    "--remap-path-prefix=$env:CARGO_HOME=cargo"
    "--remap-path-prefix=$env:USERPROFILE=~"
    "--remap-path-prefix=$root=nexara-live"
) -join [char]0x1f
$env:CARGO_TARGET_DIR = Join-Path $root 'target\package'
$env:CARGO_BUILD_JOBS = if ($env:NEXARA_BUILD_JOBS) { $env:NEXARA_BUILD_JOBS } else { '8' }

& $cargo build --release --locked
if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }
$exe = Join-Path $env:CARGO_TARGET_DIR 'release\nexara-live.exe'

# Without rc.exe the build only warns: don't package an .exe without icon or version.
if ((Get-Item $exe).VersionInfo.ProductName -ne 'NEXARA LIVE') {
    throw 'nexara-live.exe has no icon or version: install the Windows SDK (rc.exe), delete target\package and package again.'
}
$text = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes($exe))
if ($text -match '(?i)vcruntime140') { throw 'nexara-live.exe still needs the Visual C++ runtime.' }
if ($text.IndexOf($env:USERPROFILE, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
    throw "nexara-live.exe contains paths of $env:USERPROFILE."
}

$stage = Join-Path $root 'dist\windows'
if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
$app = Join-Path $stage 'NEXARA LIVE'
New-Item -ItemType Directory $app -Force | Out-Null
Copy-Item $exe, LICENSE, NOTICE.md, THIRD_PARTY_LICENSES.md, scripts\LEEME.txt $app

# A temporary index collects the files without touching the real one or committing.
$env:GIT_INDEX_FILE = Join-Path $stage 'index'
try {
    git -c core.safecrlf=false add -A
    if ($LASTEXITCODE -ne 0) { throw 'git add failed' }
    $tree = git write-tree
    if ($LASTEXITCODE -ne 0) { throw 'git write-tree failed' }
    git archive --format=zip "--prefix=nexara-live-$version/" -o (Join-Path $app 'codigo-fuente.zip') $tree
    if ($LASTEXITCODE -ne 0) { throw 'git archive failed' }
} finally {
    Remove-Item Env:GIT_INDEX_FILE
}

$zip = Join-Path $root "dist\$name"
Remove-Item $zip, "$zip.sha256" -ErrorAction SilentlyContinue
# The files go loose at the root: scripts\install.ps1 and the updater (src\update.rs)
# look for nexara-live.exe there.
Compress-Archive -Path (Join-Path $app '*') -DestinationPath $zip
Remove-Item $stage -Recurse -Force

# Same format as `shasum -a 256`: checksum, two spaces, file name.
$hash = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLower()
[IO.File]::WriteAllText("$zip.sha256", "$hash  $name`n")

Write-Host "Package: $zip"
