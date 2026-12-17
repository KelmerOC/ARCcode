# AGENTS.md — Guía rápida para sesiones de IA en ARCapp + ArcCode

## Reglas estrictas (no negociables)
1. **No rehacer la UI base:** Conservar la apariencia y flujo oficial de **Herdr Gen 2** (`ARCapp`) y **OpenCode `v2.5.1`** (`ArcCode`). Solo parches mínimos en `patches/` y capas modulares.
2. **Compatibilidad comunitaria 100%:** No romper `api/released/`, `schema/released.openrpc.json`, recarga en caliente en `ARCAPP_HOME`/`HERDR_APP_HOME` ni los esquemas de `layouts/*.json`, `mods/`, `themes/`, `keys.json`.
3. **Aislamiento total en Windows:** Jamás borrar, ocultar ni sobrescribir `%USERPROFILE%\.config\opencode`, `%USERPROFILE%\.local\share\opencode`, `%USERPROFILE%\.config\herdr-app`, `$PROFILE` de PowerShell, cuentas OAuth ni CLIs externos (`claude`, `codex`, `gemini`, `agy`, etc.). Mantener intactos y sin rastrear los archivos `gemini-code-*.md` y sin cambios `docs/research/`.
4. **Privacidad y licencias limpias:** Cero telemetría (no definir `HERDR_APP_RELEASE`), sin auto-actualizador de terceros, sin `win98` (`CC-BY-SA-3.0`) ni regeneración de sus `.ttf`, sin pantalla inicial `frame-welcome` y marcas exclusivas **ARCapp / ArcCode**.

## Mapa del repositorio
- `docs/plan-arcapp.md` — Plan maestro aprobado (Etapas 1–8).
- `docs/research/` — Fichas factuales verificadas (solo lectura; no modificar).
- `patches/` — Parches reproducibles sobre `upstream/herdr-app` (`herdr-app-stage1.patch`, `herdr-app-stage2.patch`, `herdr-app-stage3.patch`).
- `scripts/` — Compilación y lanzamiento (`build-stage1.ps1`, `build-stage2.ps1`, `build-stage3.ps1`, `run-arcapp.ps1`).
- `tools/arccode-launcher/` — Wrapper nativo en Rust (`arccode.exe`) que aísla `OPENCODE_CONFIG_DIR` y `XDG_*` dentro de `<ARCAPP_HOME>\arccode\` y arranca `arccode-router.exe` silenciosamente.
- `tools/arccode-router/` — Servicio nativo en Rust (`arccode-router.exe`): llavero seguro Windows Credential Manager, sonda rápida de 20 s, refresco por proveedor (`models.dev` + `opencode.json`) y enrutador Revólver.
- `upstream/` *(ignorado en git)* — Clones oficiales fijados (`herdr-core v0.1.23`, `herdr-app v0.1.21`, `opencode v2.5.1`).
- `.local-tools/` *(ignorado en git)* — Herramientas portátiles (`zig-0.16.0`, `bun 1.4.5`).
- `dist/arcapp/` *(ignorado en git)* — Paquete autocontenido Windows x64 (`arcapp.exe`, `herdr-core.exe`, `arccode.exe`, `arccode-core.exe`, `arccode-router.exe`, `conpty\`).

## Toolchain y comandos en Windows
- **Visual Studio 2022 Build Tools:** `D:\VSBuildTools\VC\Auxiliary\Build\vcvars64.bat` (Windows SDK `10.0.26100.0`).
- **libclang (bindgen):** `LIBCLANG_PATH=D:\VSBuildTools\VC\Tools\Llvm\x64\bin`
- **Rust / Zig / Bun / sh:** `rustc 1.96.1` (`x86_64-pc-windows-msvc`), `.local-tools\zig-0.16.0\zig.exe`, `.local-tools\bun\bun.exe`, `C:\Program Files\Git\bin\sh.exe`.
- **Compilar todo (Etapa 3):**
  `powershell -NoProfile -ExecutionPolicy Bypass -File d:\Test-repos\LlmCode\scripts\build-stage3.ps1 -StopRunning`
- **Abrir ARCapp + ArcCode:**
  `powershell -NoProfile -ExecutionPolicy Bypass -File d:\Test-repos\LlmCode\scripts\run-arcapp.ps1`
  *(Opcionales: `-ProjectDir <ruta>`, `-HomeDir <ruta>`, `-Session <nombre>`).*

## Lecciones verificadas en Windows (no repetir)
- Nunca usar `AppContainer` (rompe herramientas del usuario y DPAPI); usar worktrees + permisos explícitos.
- Nunca ejecutar `engram sync` (ensucia el repo con `.engram/`); mantener memoria Engram fuera del proyecto.
- Subprocesos auxiliares deben usar `CREATE_NO_WINDOW` (`0x08000000`) / `windowsHide: true` para evitar parpadeos negros.
- Nunca guardar secretos en `docs.json` de Herdr ni en texto plano; 1 entrada por clave en Windows Credential Manager (~2,560 bytes máx/entrada).
- Evitar atajos `Ctrl+Alt+<letra>` (chocan con `AltGr` en teclados ES/LATAM), `Alt+Shift`, `Win+*`, `Alt+F4`, `F10`, `F11`, `Ctrl+Shift+Esc`.
- En scripts PowerShell de verificación, filtrar `$_.ProcessId -ne $PID` antes de inspeccionar `Win32_Process.CommandLine`.
