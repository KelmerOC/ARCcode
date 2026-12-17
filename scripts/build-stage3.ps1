param(
    [switch]$BuildCore,
    [switch]$RebuildOpencode,
    [switch]$SkipApp,
    [switch]$StopRunning
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
$coreDir = Join-Path $repoRoot "upstream\herdr-core"
$appDir = Join-Path $repoRoot "upstream\herdr-app"
$opencodeDir = Join-Path $repoRoot "upstream\opencode"
$routerDir = Join-Path $repoRoot "tools\arccode-router"
$launcherDir = Join-Path $repoRoot "tools\arccode-launcher"
$zigDir = Join-Path $repoRoot ".local-tools\zig-0.16.0"
$zigExe = Join-Path $zigDir "zig.exe"
$bunDir = Join-Path $repoRoot ".local-tools\bun"
$bunExe = Join-Path $bunDir "bun.exe"
$distDir = Join-Path $repoRoot "dist\arcapp"
$vcvars = "D:\VSBuildTools\VC\Auxiliary\Build\vcvars64.bat"
$libclangDir = "D:\VSBuildTools\VC\Tools\Llvm\x64\bin"

if (-not (Test-Path $vcvars)) { throw "Missing vcvars64.bat at $vcvars" }
if (-not (Test-Path (Join-Path $libclangDir "libclang.dll"))) { throw "Missing libclang.dll at $libclangDir" }
if (-not (Test-Path $zigExe)) { throw "Missing zig.exe at $zigExe" }
if (-not (Test-Path $bunExe)) { throw "Missing bun.exe at $bunExe" }

if ($StopRunning) {
    Write-Host "=== Stopping active ARCapp processes under $distDir ==="
    Get-CimInstance Win32_Process | Where-Object {
        $_.ProcessId -ne $PID -and
        $_.ExecutablePath -and
        $_.ExecutablePath.StartsWith($distDir, [System.StringComparison]::OrdinalIgnoreCase)
    } | ForEach-Object {
        Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue
    }
    Start-Sleep -Milliseconds 600
}

Write-Host "=== Loading VS Build Tools (x64) environment ==="
$envDump = cmd /c "`"$vcvars`" >nul 2>&1 && set"
if ($LASTEXITCODE -ne 0) { throw "vcvars64.bat failed with exit code $LASTEXITCODE" }
foreach ($line in $envDump) {
    $idx = $line.IndexOf('=')
    if ($idx -gt 0) {
        $k = $line.Substring(0, $idx)
        $v = $line.Substring($idx + 1)
        [Environment]::SetEnvironmentVariable($k, $v, "Process")
    }
}

$env:ZIG = $zigExe
$env:LIBCLANG_PATH = $libclangDir
$env:PATH = "$bunDir;$zigDir;C:\Program Files\Git\bin;$env:PATH"
Remove-Item Env:\HERDR_APP_RELEASE -ErrorAction SilentlyContinue

$target = "x86_64-pc-windows-msvc"
New-Item -ItemType Directory -Force -Path $distDir | Out-Null

if ($BuildCore -or -not (Test-Path (Join-Path $distDir "herdr-core.exe"))) {
    Write-Host "=== Building herdr-core ($target) ==="
    Push-Location $coreDir
    try {
        cargo build --release --locked --target $target -p herdr-core
        if ($LASTEXITCODE -ne 0) { throw "herdr-core build failed ($LASTEXITCODE)" }
    } finally {
        Pop-Location
    }
    Copy-Item -Force (Join-Path $coreDir "target\$target\release\herdr-core.exe") (Join-Path $distDir "herdr-core.exe")
    Copy-Item -Force (Join-Path $coreDir "crates\herdr-core\THIRD-PARTY-NOTICES") (Join-Path $distDir "THIRD-PARTY-NOTICES-core.txt")
}

if (-not (Test-Path (Join-Path $distDir "conpty\conpty.dll"))) {
    Write-Host "=== Fetching ConPTY ==="
    & (Join-Path $coreDir "scripts\fetch-conpty.ps1") -Dest $distDir
    if ($LASTEXITCODE -ne 0) { throw "fetch-conpty.ps1 failed ($LASTEXITCODE)" }
}

if ($RebuildOpencode -or -not (Test-Path (Join-Path $distDir "arccode-core.exe"))) {
    Write-Host "=== Building ArcCode core (OpenCode v2.5.1) ==="
    $env:OPENCODE_VERSION = "2.5.1"
    $env:OPENCODE_CHANNEL = "arcapp"
    Push-Location (Join-Path $opencodeDir "packages\cli")
    try {
        & $bunExe run script/build.ts --single --skip-install
        if ($LASTEXITCODE -ne 0) { throw "OpenCode build failed ($LASTEXITCODE)" }
    } finally {
        Pop-Location
        Remove-Item Env:\OPENCODE_VERSION -ErrorAction SilentlyContinue
        Remove-Item Env:\OPENCODE_CHANNEL -ErrorAction SilentlyContinue
    }
    $ocExe = Join-Path $opencodeDir "packages\cli\dist\cli-windows-x64\bin\opencode.exe"
    if (-not (Test-Path $ocExe)) { throw "Built opencode.exe not found at $ocExe" }
    Copy-Item -Force $ocExe (Join-Path $distDir "arccode-core.exe")
    Copy-Item -Force (Join-Path $opencodeDir "LICENSE") (Join-Path $distDir "LICENSE-opencode.txt")
}

Write-Host "=== Building arccode-router.exe ($target) ==="
Push-Location $routerDir
try {
    cargo build --release --locked --target $target
    if ($LASTEXITCODE -ne 0) { throw "arccode-router build failed ($LASTEXITCODE)" }
} finally {
    Pop-Location
}
Copy-Item -Force (Join-Path $routerDir "target\$target\release\arccode-router.exe") (Join-Path $distDir "arccode-router.exe")

Write-Host "=== Building arccode.exe isolation launcher ($target) ==="
Push-Location $launcherDir
try {
    cargo build --release --offline --target $target
    if ($LASTEXITCODE -ne 0) { throw "arccode-launcher build failed ($LASTEXITCODE)" }
} finally {
    Pop-Location
}
Copy-Item -Force (Join-Path $launcherDir "target\$target\release\arccode.exe") (Join-Path $distDir "arccode.exe")

if (-not $SkipApp) {
    Write-Host "=== Building ARCapp / herdr-app ($target) ==="
    Push-Location $appDir
    try {
        cargo build --release --locked --target $target
        if ($LASTEXITCODE -ne 0) { throw "herdr-app build failed ($LASTEXITCODE)" }
    } finally {
        Pop-Location
    }
    Copy-Item -Force (Join-Path $appDir "target\$target\release\herdr-app.exe") (Join-Path $distDir "arcapp.exe")
    Copy-Item -Force (Join-Path $appDir "LICENSE") (Join-Path $distDir "LICENSE")
    Copy-Item -Force (Join-Path $appDir "THIRD-PARTY-NOTICES") (Join-Path $distDir "THIRD-PARTY-NOTICES")
}

Write-Host "=== Stage 3 bundle ready at $distDir ==="
& (Join-Path $distDir "herdr-core.exe") --version
& (Join-Path $distDir "arcapp.exe") --version
& (Join-Path $distDir "arccode.exe") --version
& (Join-Path $distDir "arccode-router.exe") --version
