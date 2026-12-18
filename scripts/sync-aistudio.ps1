param([switch]$NoRun)
$ErrorActionPreference = "Stop"
Set-Location "D:\Test-repos\LlmCode"

# 1) Detectar el último ZIP o carpeta arccode-* en la raíz
$zip = Get-ChildItem -Filter "arccode-*.zip" -File | Sort-Object LastWriteTime -Descending | Select-Object -First 1
$dir = Get-ChildItem -Filter "arccode-*" -Directory | Sort-Object LastWriteTime -Descending | Select-Object -First 1

if (-not $dir -and $zip) {
  $dirPath = Join-Path $PWD ($zip.BaseName)
  Expand-Archive -Path $zip.FullName -DestinationPath $dirPath -Force
  $dir = Get-Item $dirPath
}
if (-not $dir) { throw "No se encontró ningún arccode-*.zip ni carpeta arccode-* en $PWD" }

$src = $dir.FullName
Write-Host "==> Sincronizando desde: $($dir.Name)" -ForegroundColor Cyan

# 2) Copiar solo Rust (si existe) y parches incrementales (ignora archivos web de AI Studio)
foreach ($rel in @("tools\arccode-launcher\src", "tools\arccode-router\src")) {
  if (Test-Path (Join-Path $src $rel)) {
    Copy-Item (Join-Path $src "$rel\*") $rel -Recurse -Force
  }
}

$pendingPatches = @()
$srcPatchesDir = Join-Path $src "patches"
if (Test-Path $srcPatchesDir) {
  foreach ($p in (Get-ChildItem $srcPatchesDir -Filter "opencode-stage5-*.patch" -File)) {
    $destPatch = Join-Path "patches" $p.Name
    Copy-Item $p.FullName $destPatch -Force
    $pendingPatches += $destPatch
  }
}

# 3) Limpiar ZIP y carpeta temporal
Remove-Item $dir.FullName -Recurse -Force
if ($zip -and (Test-Path $zip.FullName)) { Remove-Item $zip.FullName -Force }

# 4) Cerrar procesos previos
Get-Process arccode-router, arccode-core, arccode -ErrorAction SilentlyContinue | Stop-Process -Force

# 5) Recompilar Rust SOLO si cambió algo en tools/
if (git status --porcelain tools\arccode-router) {
  Write-Host "==> Probando y compilando arccode-router..." -ForegroundColor Yellow
  cargo test --manifest-path tools\arccode-router\Cargo.toml
  if ($LASTEXITCODE -ne 0) { throw "Falló cargo test en arccode-router" }
  cargo build --release --manifest-path tools\arccode-router\Cargo.toml
  if ($LASTEXITCODE -ne 0) { throw "Falló build en arccode-router" }
  Copy-Item tools\arccode-router\target\release\arccode-router.exe dist\arcapp\arccode-router.exe -Force
}

if (git status --porcelain tools\arccode-launcher) {
  Write-Host "==> Probando y compilando arccode-launcher..." -ForegroundColor Yellow
  cargo test --manifest-path tools\arccode-launcher\Cargo.toml
  if ($LASTEXITCODE -ne 0) { throw "Falló cargo test en arccode-launcher" }
  cargo build --release --manifest-path tools\arccode-launcher\Cargo.toml
  if ($LASTEXITCODE -ne 0) { throw "Falló build en arccode-launcher" }
  $exe = if (Test-Path tools\arccode-launcher\target\release\arccode.exe) { "tools\arccode-launcher\target\release\arccode.exe" } else { "tools\arccode-launcher\target\release\arccode-launcher.exe" }
  Copy-Item $exe dist\arcapp\arccode.exe -Force
}

# 6) Aplicar parches TUI nuevos (omitiendo los ya aplicados) y compilar arccode-core.exe
$appliedAny = $false
foreach ($p in $pendingPatches) {
  $absPatch = (Resolve-Path $p).Path
  cmd /c "git -C upstream\opencode apply --reverse --check ""$absPatch"" >nul 2>nul"
  if ($LASTEXITCODE -eq 0) {
    Write-Host "==> Omitiendo $p (ya estaba aplicado)" -ForegroundColor DarkGray
    continue
  }
  Write-Host "==> Aplicando parche: $p" -ForegroundColor Yellow
  git -C upstream\opencode apply --check $absPatch
  if ($LASTEXITCODE -ne 0) { throw "Conflicto al verificar $p" }
  git -C upstream\opencode apply $absPatch
  if ($LASTEXITCODE -ne 0) { throw "Error al aplicar $p" }
  $appliedAny = $true
}

if ($appliedAny) {
  Write-Host "==> Typecheck y compilación de arccode-core.exe..." -ForegroundColor Yellow
  $bunExe = (Resolve-Path ".local-tools\bun\bun.exe").Path
  & $bunExe run --cwd upstream\opencode\packages\tui typecheck
  if ($LASTEXITCODE -ne 0) { throw "Falló typecheck de TUI" }

  $env:OPENCODE_VERSION = "2.5.1"
  $env:OPENCODE_CHANNEL = "arcapp"
  Push-Location "upstream\opencode\packages\cli"
  try {
    & $bunExe run script/build.ts --single --skip-install
    if ($LASTEXITCODE -ne 0) { throw "Falló build de OpenCode" }
  } finally {
    Pop-Location
    Remove-Item Env:\OPENCODE_VERSION -ErrorAction SilentlyContinue
    Remove-Item Env:\OPENCODE_CHANNEL -ErrorAction SilentlyContinue
  }
  Copy-Item -Force "upstream\opencode\packages\cli\dist\cli-windows-x64\bin\opencode.exe" "dist\arcapp\arccode-core.exe"
}

Write-Host "==> Listo. Estado de Git:" -ForegroundColor Green
git status --short

if (-not $NoRun) {
  .\dist\arcapp\arccode.exe
}

