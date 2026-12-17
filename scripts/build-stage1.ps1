param(
    [switch]$SkipCore,
    [switch]$SkipApp
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
$coreDir = Join-Path $repoRoot "upstream\herdr-core"
$appDir = Join-Path $repoRoot "upstream\herdr-app"
$zigDir = Join-Path $repoRoot ".local-tools\zig-0.16.0"
$zigExe = Join-Path $zigDir "zig.exe"
$distDir = Join-Path $repoRoot "dist\arcapp"
$vcvars = "D:\VSBuildTools\VC\Auxiliary\Build\vcvars64.bat"
$libclangDir = "D:\VSBuildTools\VC\Tools\Llvm\x64\bin"

if (-not (Test-Path $vcvars)) { throw "Missing vcvars64.bat at $vcvars" }
if (-not (Test-Path (Join-Path $libclangDir "libclang.dll"))) { throw "Missing libclang.dll at $libclangDir" }
if (-not (Test-Path $zigExe)) { throw "Missing zig.exe at $zigExe" }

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
$env:PATH = "$zigDir;C:\Program Files\Git\bin;$env:PATH"
Remove-Item Env:\HERDR_APP_RELEASE -ErrorAction SilentlyContinue

$target = "x86_64-pc-windows-msvc"

if (-not $SkipCore) {
    Write-Host "=== Building herdr-core ($target) ==="
    Push-Location $coreDir
    try {
        cargo build --release --locked --target $target -p herdr-core
        if ($LASTEXITCODE -ne 0) { throw "herdr-core build failed ($LASTEXITCODE)" }
    } finally {
        Pop-Location
    }
}

if (-not $SkipApp) {
    Write-Host "=== Building ARCapp / herdr-app ($target) ==="
    Push-Location $appDir
    try {
        cargo build --release --locked --target $target
        if ($LASTEXITCODE -ne 0) { throw "herdr-app build failed ($LASTEXITCODE)" }
    } finally {
        Pop-Location
    }
}

Write-Host "=== Assembling $distDir ==="
New-Item -ItemType Directory -Force -Path $distDir | Out-Null

$coreExe = Join-Path $coreDir "target\$target\release\herdr-core.exe"
$appExe = Join-Path $appDir "target\$target\release\herdr-app.exe"
if (-not (Test-Path $coreExe)) { throw "Built herdr-core.exe not found at $coreExe" }
if (-not (Test-Path $appExe)) { throw "Built herdr-app.exe not found at $appExe" }

Copy-Item -Force $coreExe (Join-Path $distDir "herdr-core.exe")
Copy-Item -Force $appExe (Join-Path $distDir "arcapp.exe")
Copy-Item -Force (Join-Path $appDir "LICENSE") (Join-Path $distDir "LICENSE")
Copy-Item -Force (Join-Path $appDir "THIRD-PARTY-NOTICES") (Join-Path $distDir "THIRD-PARTY-NOTICES")
Copy-Item -Force (Join-Path $coreDir "crates\herdr-core\THIRD-PARTY-NOTICES") (Join-Path $distDir "THIRD-PARTY-NOTICES-core.txt")

$fetchConpty = Join-Path $coreDir "scripts\fetch-conpty.ps1"
& $fetchConpty -Dest $distDir
if ($LASTEXITCODE -ne 0) { throw "fetch-conpty.ps1 failed ($LASTEXITCODE)" }

Write-Host "=== Stage 1 bundle ready at $distDir ==="
& (Join-Path $distDir "herdr-core.exe") --version
& (Join-Path $distDir "arcapp.exe") --version
