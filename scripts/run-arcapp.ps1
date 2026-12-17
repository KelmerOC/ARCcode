param(
    [string]$HomeDir = "",
    [string]$Session = "arcapp",
    [Parameter(ValueFromRemainingArguments = $true)]
    [string[]]$AppArgs
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
$distDir = Join-Path $repoRoot "dist\arcapp"
$arcappExe = Join-Path $distDir "arcapp.exe"

if (-not (Test-Path $arcappExe)) {
    throw "ARCapp no esta compilado en $arcappExe. Ejecuta scripts\build-stage1.ps1 primero."
}

$env:HC_SESSION = $Session
$env:DO_NOT_TRACK = "1"
$env:HERDR_TELEMETRY = "0"
$env:HERDR_APP_NO_UPDATE = "1"

if (-not [string]::IsNullOrWhiteSpace($HomeDir)) {
    $env:ARCAPP_HOME = $HomeDir
    $env:HERDR_APP_HOME = $HomeDir
}

$gitBin = "C:\Program Files\Git\bin"
if (Test-Path $gitBin) {
    $env:PATH = "$distDir;$gitBin;$env:PATH"
} else {
    $env:PATH = "$distDir;$env:PATH"
}

& $arcappExe @AppArgs
exit $LASTEXITCODE
