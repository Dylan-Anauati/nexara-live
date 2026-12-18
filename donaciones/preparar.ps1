# Busca Node.js o baja uno a esta carpeta (no instala nada en el equipo) y abre publicar.mjs.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$version = 'v24.24.0'
$sha256 = '97cde0e6f2bfc44422cdb37ea507ca06f257b8bd70852ee532d44684e46561fc'
$local = Join-Path $PSScriptRoot "node\node-$version-win-x64"

# Wrangler, la herramienta de Cloudflare, pide Node.js 22.19 o posterior.
function Test-Node($exe) {
    try { $found = & $exe -p 'process.versions.node' } catch { return $false }
    return $LASTEXITCODE -eq 0 -and [version]$found -ge [version]'22.19.0'
}

$installed = Get-Command node.exe -ErrorAction SilentlyContinue
if (-not ($installed -and (Test-Node $installed.Source))) {
    if (-not (Test-Node (Join-Path $local 'node.exe'))) {
        Write-Host 'Bajando Node.js de nodejs.org (unos 35 MB, solo la primera vez)...'
        try {
            [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
            $folder = Join-Path $PSScriptRoot 'node'
            New-Item -ItemType Directory -Force $folder | Out-Null
            $zip = Join-Path $folder 'node.zip'
            Invoke-WebRequest "https://nodejs.org/dist/$version/node-$version-win-x64.zip" -OutFile $zip -UseBasicParsing
            if ((Get-FileHash $zip -Algorithm SHA256).Hash -ne $sha256) { throw 'La descarga llegó dañada.' }
            Expand-Archive $zip $folder -Force
            Remove-Item $zip
        } catch {
            Write-Host "No se pudo preparar Node.js: $($_.Exception.Message)"
            Write-Host 'Comprueba tu conexión y vuelve a abrir publicar.cmd.'
            exit 1
        }
    }
    $env:PATH = "$local;$env:PATH"
}
& node.exe (Join-Path $PSScriptRoot 'publicar.mjs')
exit $LASTEXITCODE
