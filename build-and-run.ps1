# Repressurizer - Windows Build & Run Script
# Prerequisites: Rust (rustup.rs), Bun (bun.sh), Visual Studio Build Tools

param(
    [switch]$SkipChecks,
    [switch]$RebuildSidecars,
    [switch]$Force,
    [switch]$NoRun
)

$ErrorActionPreference = "Stop"
Set-Location $PSScriptRoot

Write-Host "=== Repressurizer Build & Run ===" -ForegroundColor Cyan

# Check prerequisites
if (-not (Get-Command rustc -ErrorAction SilentlyContinue)) {
    Write-Host "ERROR: Rust not found. Install from https://rustup.rs" -ForegroundColor Red
    exit 1
}
if (-not (Get-Command bun -ErrorAction SilentlyContinue)) {
    Write-Host "ERROR: Bun not found. Install from https://bun.sh" -ForegroundColor Red
    exit 1
}

if (-not (Test-Path "node_modules")) {
    Write-Host "Installing dependencies..." -ForegroundColor Yellow
    bun install --frozen-lockfile
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}

$target = "x86_64-pc-windows-msvc"
$samSidecarExe = Join-Path $PSScriptRoot "src-tauri\binaries\repressurizer-sam-$target.exe"
$samEmbedded = Join-Path $PSScriptRoot "src-tauri\binaries\repressurizer-sam-embedded.bin"
if ($Force -or $RebuildSidecars -or -not (Test-Path $samSidecarExe) -or -not (Test-Path $samEmbedded)) {
    Write-Host "Building SAM sidecar..." -ForegroundColor Yellow
    $env:REPRESSURIZER_SAM_TARGET = $target
    bun run build:sam-sidecar
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
} else {
    Write-Host "Skipping SAM sidecar (up to date)..." -ForegroundColor DarkGray
}

$mcpAdapterExe = Join-Path $PSScriptRoot "src-tauri\binaries\repressurizer-mcp-$target.exe"
if ($Force -or $RebuildSidecars -or -not (Test-Path $mcpAdapterExe)) {
    Write-Host "Building MCP adapter..." -ForegroundColor Yellow
    $env:REPRESSURIZER_MCP_TARGET = $target
    bun run build:mcp-adapter
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
} else {
    Write-Host "Skipping MCP adapter (up to date)..." -ForegroundColor DarkGray
}

$distIndex = Join-Path $PSScriptRoot "dist\index.html"
$frontendNeedsBuild = $Force -or -not (Test-Path $distIndex)
if (-not $frontendNeedsBuild) {
    $distTime = (Get-Item $distIndex).LastWriteTimeUtc
    $frontendInputs = @(
        Get-ChildItem -Path (Join-Path $PSScriptRoot "src") -Recurse -File
        Get-Item -Path (Join-Path $PSScriptRoot "index.html"), (Join-Path $PSScriptRoot "package.json"), (Join-Path $PSScriptRoot "vite.config.ts"), (Join-Path $PSScriptRoot "tsconfig.json") -ErrorAction SilentlyContinue
    )
    if ($frontendInputs | Where-Object { $_.LastWriteTimeUtc -gt $distTime } | Select-Object -First 1) {
        $frontendNeedsBuild = $true
    }
}

if ($frontendNeedsBuild) {
    if (-not $SkipChecks) {
        Write-Host "Running project checks..." -ForegroundColor Yellow
        bun run check
        if ($LASTEXITCODE -ne 0) {
            Write-Host "Project checks failed!" -ForegroundColor Red
            exit $LASTEXITCODE
        }
    }

    Write-Host "Building frontend..." -ForegroundColor Yellow
    bun --bun run build
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
} else {
    Write-Host "Skipping checks & frontend build (up to date)..." -ForegroundColor DarkGray
}

$exe = Join-Path $PSScriptRoot "src-tauri\target\$target\release\repressurizer.exe"
$rustNeedsBuild = $Force -or -not (Test-Path $exe)
if (-not $rustNeedsBuild) {
    $exeTime = (Get-Item $exe).LastWriteTimeUtc
    $rustInputs = @(
        Get-Item -Path $distIndex -ErrorAction SilentlyContinue
        Get-ChildItem -Path (Join-Path $PSScriptRoot "src-tauri\src") -Recurse -File
        Get-ChildItem -Path (Join-Path $PSScriptRoot "src-tauri\binaries") -File -ErrorAction SilentlyContinue
        Get-ChildItem -Path (Join-Path $PSScriptRoot "packages\rust\src") -Recurse -File -ErrorAction SilentlyContinue
        Get-Item -Path (Join-Path $PSScriptRoot "src-tauri\Cargo.toml"), (Join-Path $PSScriptRoot "src-tauri\Cargo.lock"), (Join-Path $PSScriptRoot "src-tauri\build.rs"), (Join-Path $PSScriptRoot "packages\rust\Cargo.toml") -ErrorAction SilentlyContinue
        Get-Item -Path (Join-Path $PSScriptRoot "src-tauri\tauri*.json") -ErrorAction SilentlyContinue
    )
    if ($rustInputs | Where-Object { $_.LastWriteTimeUtc -gt $exeTime } | Select-Object -First 1) {
        $rustNeedsBuild = $true
    }
}

if ($rustNeedsBuild) {
    Write-Host "Building Repressurizer ($target)..." -ForegroundColor Yellow
    cargo build --manifest-path "src-tauri\Cargo.toml" --release --bin repressurizer --target $target --features tauri/custom-protocol
    if ($LASTEXITCODE -ne 0) {
        Write-Host "Build failed!" -ForegroundColor Red
        exit $LASTEXITCODE
    }
} else {
    Write-Host "Skipping Repressurizer Rust build (up to date)..." -ForegroundColor DarkGray
}

if (-not (Test-Path $exe)) {
    Write-Host "ERROR: Built executable not found at $exe" -ForegroundColor Red
    exit 1
}

Write-Host ""
Write-Host "=== Build Complete ===" -ForegroundColor Green
Write-Host "Executable: $exe"

if (-not $NoRun) {
    Write-Host "Launching Repressurizer..." -ForegroundColor Cyan
    Start-Process -FilePath $exe
}
