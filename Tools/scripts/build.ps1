param(
    [switch]$Release,
    [switch]$Run
)

$ErrorActionPreference = "Stop"
$root = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$toolchain = Join-Path $root "Tools\toolchain"
$cargoHome = Join-Path $toolchain "cargo"
$mingw = Join-Path $toolchain "mingw64\mingw64\bin"

if (Test-Path (Join-Path $mingw "gcc.exe")) {
    $env:PATH = "$cargoHome\bin;$mingw;$env:PATH"
}
if (Test-Path (Join-Path $cargoHome "bin\cargo.exe")) {
    $cargo = Join-Path $cargoHome "bin\cargo.exe"
} else {
    $cmd = Get-Command cargo -ErrorAction SilentlyContinue
    if (!$cmd) {
        throw "cargo not found. Install Rust or extract the toolchain into Tools\toolchain."
    }
    $cargo = $cmd.Source
}

$config = "debug"
$cargoArgs = @("build")
if ($Release) {
    $config = "release"
    $cargoArgs += "--release"
}

Push-Location $root
try {
    Write-Host "cargo $($cargoArgs -join ' ')"
    & $cargo @cargoArgs
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed: $LASTEXITCODE" }
} finally {
    Pop-Location
}

& (Join-Path $PSScriptRoot "prepare-app.ps1") -Configuration $config
if ($LASTEXITCODE -ne 0) { throw "prepare-app failed" }

if ($Run) {
    Start-Process -FilePath (Join-Path $root "App\TgBotBridge.exe") -WorkingDirectory (Join-Path $root "App")
}
