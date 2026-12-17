param(
    [string]$HomeDir = "",
    [string]$ProjectDir = "",
    [string]$Session = "arcapp",
    [Parameter(ValueFromRemainingArguments = $true)]
    [string[]]$AppArgs
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
$distDir = Join-Path $repoRoot "dist\arcapp"
$arcappExe = Join-Path $distDir "arcapp.exe"

if (-not (Test-Path $arcappExe)) {
    throw "ARCapp no esta compilado en $arcappExe. Ejecuta scripts\build-stage3.ps1 primero."
}

$env:HC_SESSION = $Session
$env:DO_NOT_TRACK = "1"
$env:HERDR_TELEMETRY = "0"
$env:HERDR_APP_NO_UPDATE = "1"

if (-not [string]::IsNullOrWhiteSpace($HomeDir)) {
    $env:ARCAPP_HOME = $HomeDir
    $env:HERDR_APP_HOME = $HomeDir
}

if (-not [string]::IsNullOrWhiteSpace($ProjectDir)) {
    $env:ARCAPP_PROJECT_DIR = (Resolve-Path $ProjectDir).Path
}

$gitBin = "C:\Program Files\Git\bin"
if (Test-Path $gitBin) {
    $env:PATH = "$distDir;$gitBin;$env:PATH"
} else {
    $env:PATH = "$distDir;$env:PATH"
}

& $arcappExe @AppArgs
exit $LASTEXITCODE
