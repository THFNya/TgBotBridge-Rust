param(
    [ValidateSet("debug", "release")]
    [string]$Configuration = "release"
)

$ErrorActionPreference = "Stop"
$root = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$app = Join-Path $root "App"
$dl = Join-Path $root "Tools\dl"
$build = Join-Path $root "Tools\build"

Write-Host "Preparing App in $app"
if (Test-Path $app) { Remove-Item -Recurse -Force $app }
New-Item -ItemType Directory -Force -Path $app | Out-Null

# ---- main executable ----
$candidates = @(
    (Join-Path $root "target\x86_64-pc-windows-gnu\$Configuration\tgbotbridge.exe"),
    (Join-Path $root "target\$Configuration\tgbotbridge.exe")
)
$exe = $candidates | Where-Object { Test-Path $_ } | Select-Object -First 1
if (!$exe) {
    throw "tgbotbridge.exe not found. Run cargo build first."
}
Copy-Item -LiteralPath $exe -Destination (Join-Path $app "TgBotBridge.exe") -Force

# ---- bundled native tg-ws-proxy-rs ----
$tgwsExe = Join-Path $app "tg-ws-proxy.exe"
$tgwsZip = Get-ChildItem $dl -Filter "tg-ws-proxy-*windows*.zip" -ErrorAction SilentlyContinue | Select-Object -First 1
if ($tgwsZip) {
    $tmp = Join-Path $build "tgws-extract"
    if (Test-Path $tmp) { Remove-Item -Recurse -Force $tmp }
    New-Item -ItemType Directory -Force -Path $tmp | Out-Null
    Expand-Archive -LiteralPath $tgwsZip.FullName -DestinationPath $tmp -Force
    $found = Get-ChildItem $tmp -Recurse -Filter "tg-ws-proxy.exe" | Select-Object -First 1
    if (!$found) { throw "tg-ws-proxy.exe not found inside $($tgwsZip.Name)" }
    Copy-Item -LiteralPath $found.FullName -Destination $tgwsExe -Force
    Remove-Item -Recurse -Force $tmp
} elseif (Test-Path (Join-Path $dl "tg-ws-proxy.exe")) {
    Copy-Item -LiteralPath (Join-Path $dl "tg-ws-proxy.exe") -Destination $tgwsExe -Force
} else {
    throw "tg-ws-proxy.exe not found. Put tg-ws-proxy-x86_64-pc-windows-gnu.zip into Tools\dl."
}

# ---- docs and licenses ----
$docsDst = Join-Path $app "Docs"
New-Item -ItemType Directory -Force -Path $docsDst | Out-Null
Get-ChildItem (Join-Path $root "Docs") -Filter "*.md" | ForEach-Object {
    Copy-Item -LiteralPath $_.FullName -Destination (Join-Path $docsDst $_.Name) -Force
}
$licDst = Join-Path $app "licenses"
New-Item -ItemType Directory -Force -Path $licDst | Out-Null
if (Test-Path (Join-Path $root "Licenses")) {
    Get-ChildItem (Join-Path $root "Licenses") -File | ForEach-Object {
        Copy-Item -LiteralPath $_.FullName -Destination (Join-Path $licDst $_.Name) -Force
    }
}

# ---- versioned release zip for GitHub Releases ----
$cargoToml = Get-Content (Join-Path $root "Cargo.toml") -Raw
$m = [regex]::Match($cargoToml, '(?m)^version\s*=\s*"([^"]+)"')
$version = if ($m.Success) { $m.Groups[1].Value } else { "0.0.0" }
$releaseDir = Join-Path $root "Release"
New-Item -ItemType Directory -Force -Path $releaseDir | Out-Null
$zipOut = Join-Path $releaseDir "TgBotBridge-Rust-$version-Windows.zip"
$stage = Join-Path $build "release-stage"
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force -Path $stage | Out-Null
Copy-Item -LiteralPath $app -Destination (Join-Path $stage "App") -Recurse -Force
if (Test-Path $zipOut) { Remove-Item -LiteralPath $zipOut -Force }
Add-Type -AssemblyName System.IO.Compression.FileSystem
[System.IO.Compression.ZipFile]::CreateFromDirectory($stage, $zipOut, [System.IO.Compression.CompressionLevel]::Optimal, $false)
Remove-Item -Recurse -Force $stage

$files = Get-ChildItem $app -Recurse -File
$sizeMb = [math]::Round(($files | Measure-Object Length -Sum).Sum / 1MB, 1)
Write-Host ""
Write-Host "App ready:"
Write-Host "  exe:          $app\TgBotBridge.exe"
Write-Host "  tg-ws-proxy:  $tgwsExe"
Write-Host "  files:        $($files.Count), $sizeMb MB"
Write-Host "  release zip:  $zipOut"
