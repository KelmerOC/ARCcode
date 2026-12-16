# Informe de Fase 1 — Validación Empírica y Gate Go/No-Go en Windows Real

> **Fecha:** 2026-12-16  
> **Rama de trabajo:** `feat/f1-herdr-windows-gate`  
> **Respaldo previo al pivote:** rama `backup/pre-herdr-pivot` (`daa0186`), etiqueta `checkpoint/pre-pivot-snapshot` (15 archivos modificados, `90/91` pruebas pasando; fallo reproducido del PTY antiguo en `windows_local_shell_prefers_pwsh_and_reaches_prompt_under_5s`)  
> **Binarios evaluados (sin fork, verificados por SHA-256):**
> - `herdr-core` **`v0.1.23`** (`sha256: 453e31fdb4827b087ae0e8e596e73882fe66be0d6c9e9d27afe4a90f8b31d723`) + `conpty\conpty.dll` + `OpenConsole.exe`
> - `herdr-app` **`v0.1.21`** (`sha256: f3aa46d831b820315c5df0a07be39cbe7e88adbc0c5fbd648ab3c357806621f1`) con `HERDR_APP_HOME` aislado, `DO_NOT_TRACK=1`, `"telemetry": false` y `"updates": "off"`  
> **Veredicto final:** **GO con Opción 1 (Arquitectura Híbrida Desacoplada)**, aplicando 4 mitigaciones concretas en el lanzador de ARCcode durante Fase 2.

---

## 1. Línea Base Previa al Pivote (Respaldo `backup/pre-herdr-pivot`)

Antes de ejecutar las pruebas de Herdr se respaldaron los 15 archivos rastreados modificados (`+1653/-270` LOC) manteniendo intacto y sin rastrear `gemini-code-1797374567333.md`. Al ejecutar `cargo +stable-x86_64-pc-windows-gnu test --workspace` con WinLibs sobre ese respaldo:

| Crate | Resultado | Detalle |
| :--- | :---: | :--- |
| `arccode-core` | **36 / 36 OK** | Dominio puro, descubrimiento, router, CIR, keymap, DSL |
| `arccode-storage` | **10 / 10 OK** | SQLite WAL+FTS5, Engram, caché modelos, Shadow Git, `keyring` |
| `arccode-ui` | **15 / 15 OK** | Pruebas headless y widget PTY |
| `arccode-voice` | **1 / 1 OK** | Stub `voice` |
| `arccode-runtime` | **28 / 29 OK** | Falló `windows_local_shell_prefers_pwsh_and_reaches_prompt_under_5s` (`crates/arccode-runtime/src/lib.rs:2846`): `spawn = 2,118.0 ms`, `elapsed = 5,081.1 ms`, pantalla vacía |
| **Total respaldo** | **90 / 91 OK** | Confirma empíricamente el bloqueo de arranque lento de `pwsh` en `portable-pty` |

---

## 2. Resultados Medidos del Gate Go/No-Go (Windows 11 Home 25H2 x64)

### 2.1 Tabla Consolidada de Métricas

| Prueba del Gate | Métrica / Comparativa | Resultado Medido | Estado |
| :--- | :--- | :--- | :---: |
| **Línea base OS directa** | `pwsh 7.7.1` (con `$PROFILE` real: fastfetch + Starship) | **`1,982.9 ms` – `2,362.0 ms`** (`-NoProfile`: `673.8–754.8 ms`) | Referencia |
| **Línea base OS directa** | `powershell.exe 5.1` (con `$PROFILE` real) | **`1,502.1 ms` – `1,764.7 ms`** | Referencia |
| **1A. Daemon `herdr-core`** | Arranque en frío (`hc server start --json`) | **`176.0 ms` – `203.1 ms`** | **PASS** |
| **1B. PowerShell 7 en `herdr-core`** | `pwsh 7.7.1` hasta prompt real (`╰─❯`) vs PTY anterior (`> 5,081 ms` vacío) | **`2,881.5 ms`** (`3,131.5 ms` incl. spawn) | **PASS** |
| **1C. PowerShell 5.1 en `herdr-core`** | `powershell.exe 5.1` hasta prompt listo | **`2,513.0 ms`** (`2,596.7 ms` incl. spawn) | **PASS** |
| **2A. Ráfaga de salida PTY** | `1..500 \| ForEach-Object` hasta `BURST_DONE` | **`271.9 ms`** | **PASS** |
| **2B. Latencia CLI `hc`** | `hc keys->read` (10 muestras, incluye 2+ spawns de `hc.exe`) | Media **`400.8 ms`** (1.ª muestra `52.1 ms`, p95 `463.2 ms`, máx `501.8 ms`) | **PASS** |
| **2B. Latencia comandos `hc`** | `hc send->read` (10 muestras en `pwsh`) | Media **`250.8 ms`**, p95 `292.3 ms`, máx `353.8 ms` | **PASS** |
| **2B. Latencia JSON-RPC persistente** | `hc connect` (`terminal.keys` 6–7 teclas + `ctrl+c` + `terminal.read`, 10 muestras) | Media **`696.4 ms`**, p95 `751.4 ms`, máx `1,034.3 ms` *(la escritura interactiva en `herdr-app` va directa por GPUI/ConPTY sin polling)* | Medido |
| **2C. Arranque `herdr-app` GPU** | Inicio hasta ventana activa (`herdr-app status` `rc=0`) | **`1,135.2 ms`** (reinicios: `1,225.5`, `1,095.8`, `1,046.4 ms`) | **PASS** |
| **3. Entorno real y `opencode`** | Variables dentro de `herdr-core` `pwsh` | `VER=7.7.1`, `PROF=True`, `UP=C:\Users\kelme`, `APPDATA=C:\Users\kelme\AppData\Roaming`, `OC=C:\Users\kelme\.opencode\bin\opencode.exe` | **PASS** |
| **3. Herramientas en `PATH`** | Detección real en shell de `herdr-core` | `pwsh`, `powershell`, `opencode`, `sh`, `git` detectados (`claude`/`codex`/`gemini` no instalados en este equipo) | **PASS** |
| **3. `opencode` real (CLI + TUI)** | Versión, MCPs, modelos y TUI interactiva (`opencode 1.17.18`) | Ready en **`6,390.6 ms`**; `1 MCP` (`pencil connected`); 10+ proveedores intactos (`OpenCode Free`, `Cerebras`, `DeepSeek`, `Google`, `OpenRouter`, `ZenMux`, `Nvidia`, `Groq`, etc.); **0 errores `401`** | **PASS** |
| **4A. Envío multilínea (`#661`/`#8`)** | `hc send` de `1,261` chars a `pwsh` | **`188.8 ms`**, `first_enter_ok=True` (`extra_enter=False`) | **PASS** |
| **4A. Envío a `opencode` y REPL** | `hc send '/models'` a `opencode` / `199` chars a Python REPL | `opencode`: **`616.0 ms`** (`ok=True`); REPL: **`45.9 ms`** (`first_enter_ok=True`) | **PASS** |
| **4B. Limpieza de procesos (`#638`)** | `hc kill` + 2 s tras lanzar `opencode` y `Git Bash` (`sleep 30`) | **0 procesos huérfanos** (`opencode.exe`, `bash.exe` x2, `sleep.exe` terminados por Job Object) | **PASS** |
| **5A. Prototipo Layout AGY** | `herdr-app check` + `layouts/arccode.json` + `herdr-app shot` | `check rc=0` en ambos mods; `"layout": "arccode"`, `"errors": []`; cromo estándar oculto y glifos Nerd Font/Starship nítidos | **PASS** |
| **5B. Estabilidad QuickJS (`#2007`)** | 10 hot-reloads consecutivos + 3 reinicios limpios (`app.quit`) | **10/10 hot-reloads** (`failures=0`), **3/3 reinicios** (`exit_code=0`), **0 crashes `SIGABRT`** | **PASS** |
| **5C. RAM Reposo (1 shell `pwsh`)** | `herdr-app` + `herdr-core` (3 procs) + `OpenConsole` | **`150.35 MB` WS / `110.36 MB` Priv** *(+ `pwsh` `113.03 MB` WS = `263.38 MB` WS total)* | **Medido** |
| **5C. RAM Activa (2 agentes: `pwsh` + `opencode`)** | `herdr-app` + `herdr-core` + `OpenConsole` x2 | **`159.78 MB` WS / `115.85 MB` Priv** *(+ `pwsh` x2 + `opencode` `759.61 MB` WS = `1,146.61 MB` WS total)* | **Medido** |
| **5C. Referencia proceso ARCcode** | Medición previa (`STATUS.md`) | `29.82 MB` WS (`10.91 MB` Priv) en `tiny-skia` (`arccode-daemon` headless sin GUI será menor) | Referencia |

---

## 3. Hallazgos Reales en Windows y Mitigaciones Requeridas para Fase 2

Las pruebas empíricas descubrieron **4 comportamientos concretos de `herdr-app v0.1.21` / `herdr-core v0.1.23` en Windows** que deben gestionarse desde el lanzador de ARCcode:

1. **`herdr-app` exige `herdr-core.exe` (`hc`) en `PATH` y no respeta `HC_SESSION` por sí solo:**
   - Cuando `herdr-core.exe` no estaba en `PATH`, `herdr-app` abría su ventana pero `herdr-app status` devolvía `"the window did not answer"`. Al anteponer el directorio de `herdr-core` a `PATH`, `herdr-app status` respondió en ~`1.1 s` y conectó a `\\.\pipe\herdr-core-<user>-default.sock` (ignorando `HC_SESSION`).
   - *Mitigación Fase 2:* el lanzador de ARCcode inyectará siempre la ruta interna de `herdr-core` al frente del `PATH` de `herdr-app` y documentará/aislará el ciclo de vida del core sin interferir con instalaciones externas.
2. **`herdr-app` regenera `HERDR_APP_HOME/mods/win98/` (con fuentes `CC-BY-SA-3.0`) en cada arranque:**
   - Se comprobó que en cada inicio/reinicio `herdr-app.exe` extrae `mods/win98/fonts/*.ttf` (`CC-BY-SA-3.0`) dentro de `HERDR_APP_HOME`.
   - *Mitigación Fase 2:* el paquete distribuido nunca incluirá `win98`, el lanzador eliminará `HERDR_APP_HOME/mods/win98` automáticamente al iniciar y cerrar, y `scripts/check_policy.py` sigue bloqueando la presencia de esos activos en el repositorio.
3. **Overlay `"Welcome to Herdr BETA"` (`frame-welcome`) en primer arranque:**
   - La captura visual `.local-vendor/herdr/state/phase1-arccode-layout.png` confirmó que el layout `arccode.json` oculta completamente el cromo de Herdr (`spaces`, `tabs`, `workspace-chrome`) y renderiza con nitidez nuestra barra superior AGY, la terminal PowerShell con iconos Nerd Font/Starship y la barra de estado inferior; sin embargo, `frame-welcome` apareció superpuesto por ser primer inicio y requerir `{ "id": "frame-welcome" }` en `overlay.close` (o estado inicial en `seen.json`).
   - *Mitigación Fase 2:* pre-inicializar `seen.json` / descartar `frame-welcome` automáticamente antes de mostrar la ventana al usuario final.
4. **Esquema real de `layouts/*.json`:**
   - `herdr-app` espera el nodo raíz directamente en la raíz del JSON (`{"id":"root","type":"column",...}`), sin envoltorio `"root": {...}`.

---

## 4. Verificación de Políticas en `feat/f1-herdr-windows-gate`

- `python scripts/check_policy.py --toolchain +stable-x86_64-pc-windows-gnu`: **PASS** (MSRV >= 1.91, `arccode-core` aislado, 0 activos `win98` `CC-BY-SA-3.0`).
- `cargo +stable-x86_64-pc-windows-gnu check --workspace --all-targets`: **PASS**.
- `cargo +stable-x86_64-pc-windows-gnu test --workspace`: **PASS (`84 / 84` tests)**.
- `cargo +stable-x86_64-pc-windows-gnu clippy --workspace --all-targets -- -D warnings`: **PASS**.

---

## 5. Recomendación Final del Gate

**Recomendación: GO con Opción 1 (Arquitectura Híbrida Desacoplada).**  
Ni Plan B-1 ni Plan B-2 se dispararon en hardware Windows real:
- `herdr-core v0.1.23` arrancó `pwsh 7.7.1` con `$PROFILE` completo en **`2.88 s`** (frente a `>5.08 s` colgado en el PTY anterior), ejecutó `opencode 1.17.18` conservando todos los proveedores y MCPs reales sin `401`, entregó prompts multilínea en **`188.8 ms`** y cerró `pwsh`/`opencode`/`Git Bash` con **0 procesos huérfanos**.
- `herdr-app v0.1.21` arrancó en **`1.14 s`**, renderizó `layouts/arccode.json` con GPU sin cromo duplicado ni lag visual, consumió **`150–160 MB` WS** combinados con `herdr-core` + `OpenConsole`, y superó **10/10 hot-reloads + 3/3 reinicios** sin crashes `#2007`.
- **Siguiente paso sugerido (pendiente de aprobación del usuario):** iniciar **Fase 2** implementando `arccode-daemon`, la suite `ARCcode AGY` (eliminando `frame-welcome` y `mods/win98` en arranque), el agente nativo con bucle de herramientas real y la orquestación multi-agente.
