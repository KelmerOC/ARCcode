# Investigación Factual: Hallazgos Empíricos en Windows 11

> **Fecha de verificación:** Diciembre de 2026  
> **Entorno real medido:** Windows 11 Home 25H2 x64; toolchain Rust `+stable-x86_64-pc-windows-gnu` (WinLibs `mingw64\bin`). Herramientas detectadas en el host: `pwsh 7.7.1`, `powershell.exe 5.1`, `opencode 1.17.18`, `sh`, `git` (`claude`, `codex` y `gemini` no estaban instalados en este equipo).

---

## 1. Tiempos de Arranque de PowerShell (`$PROFILE` Real) y Latencias PTY

Mediciones realizadas en el host Windows 11 con `$PROFILE` real activo (`fastfetch` + `Starship`):

| Escenario medido | Resultado observado | Notas |
| :--- | :--- | :--- |
| **OS directo — `pwsh 7.7.1` con `$PROFILE` real** | **`1,982.9 ms` – `2,362.0 ms`** | Con `-NoProfile`: **`673.8 ms` – `754.8 ms`**. |
| **OS directo — `powershell.exe 5.1` con `$PROFILE` real** | **`1,502.1 ms` – `1,764.7 ms`** | Línea base directa del sistema. |
| **`portable-pty 0.9.0` sin parches (`pwsh`)** | `spawn = 2,118.0 ms`, `elapsed = 5,081.1 ms` | Fallo de arranque / pantalla vacía tras superar `5 s`. |
| **`herdr-core v0.1.23` (`hc server start --json` frío)** | **`176.0 ms` – `203.1 ms`** | Daemon headless con `conpty\conpty.dll` + `OpenConsole.exe`. |
| **`pwsh 7.7.1` dentro de `herdr-core v0.1.23`** | **`2,881.5 ms`** (`3,131.5 ms` incl. spawn) | Hasta prompt real `╰─❯`. |
| **`powershell.exe 5.1` dentro de `herdr-core v0.1.23`** | **`2,513.0 ms`** (`2,596.7 ms` incl. spawn) | Hasta prompt listo. |
| **Ráfaga de salida PTY en `herdr-core`** | **`271.9 ms`** | `1..500 \| ForEach-Object` hasta `BURST_DONE`. |
| **Latencia CLI `hc keys->read` (10 muestras)** | Media **`400.8 ms`** (1.ª `52.1 ms`, p95 `463.2 ms`, máx `501.8 ms`) | Incluye 2+ spawns de `hc.exe`. |
| **Latencia CLI `hc send->read` (10 muestras en `pwsh`)** | Media **`250.8 ms`** (p95 `292.3 ms`, máx `353.8 ms`) | Envío de comando y lectura. |
| **Latencia JSON-RPC persistente `hc connect` (10 muestras)** | Media **`696.4 ms`** (p95 `751.4 ms`, máx `1,034.3 ms`) | `terminal.keys` (6–7 teclas + `ctrl+c`) + `terminal.read`. |
| **Envío multilínea `hc send` (`1,261` chars a `pwsh`)** | **`188.8 ms`**, `first_enter_ok=True` | Sin necesidad de `Enter` extra. |
| **Envío `hc send` a Python REPL (`199` chars)** | **`45.9 ms`**, `first_enter_ok=True` | Entrega directa limpia. |
| **Limpieza de procesos `hc kill` + 2 s** | **0 procesos huérfanos** | `opencode.exe`, `bash.exe` x2 y `sleep.exe` terminados vía Job Object. |

---

## 2. Hallazgos de ConPTY, Consultas VT y Subprocesos en Windows

1. **Limitaciones del ConPTY nativo del sistema:** el ConPTY integrado en Windows (`kernel32.dll`) descarta secuencias Kitty Keyboard y escapes críticos para TUIs modernos, motivo por el cual `herdr-core` distribuye `conpty\conpty.dll` + `OpenConsole.exe` (`LoadLibraryW`, fallback a `kernel32.dll`).
2. **Bloqueo por consultas VT no respondidas:** si el emulador VT (`alacritty_terminal`) descarta `TermEvent::ColorRequest` (`OSC 10/11/12`) y `TermEvent::TextAreaSizeRequest` (`CSI 18t`), `pwsh` + `PSReadLine` y TUIs como `opencode` sufren bloqueos de **`2–5+ s`** esperando respuesta hasta agotar timeout.
3. **Comportamiento de `portable-pty 0.9.0` con variables de entorno en Windows:**
   - `CommandBuilder::new()` reconstruye el entorno base leyendo el Registro de Windows (`HKLM`/`HKCU`) en lugar de heredar `std::env::vars_os()`, borrando `PATH`, `PSModulePath`, `XDG_*` y shims activos de la sesión.
   - Su mapa interno de entorno en Windows es sensible a mayúsculas/minúsculas (`Path` vs `PATH`, `PSModulePath` vs `PSMODULEPATH`); re-aplicar `std::env::vars_os()` sin `cmd.env_clear()` previo deja claves obsoletas o duplicadas.
4. **Flashes de consola en subprocesos auxiliares:** lanzar `git.exe` u otros binarios de soporte sin el flag Win32 `CREATE_NO_WINDOW` (`0x08000000`) provoca parpadeos continuos de ventanas negras de consola en Windows.
5. **Terminación en cascada de procesos:** `WindowsJobObject` con `KILL_ON_JOB_CLOSE` termina el árbol completo de subprocesos; sin embargo, en `herdr-core#638` se reportan hijos de Git Bash suspendidos fuera del Job Object en ciertos flujos (en la prueba `hc kill` directa con `opencode` + Git Bash `sleep 30` sí se limpiaron con 0 huérfanos).

---

## 3. Preservación de Entorno y OAuth de CLIs Instalados en Windows

### 3.1 Rutas Reales de Configuración, Variables Override y Trampas de Auth

| CLI | Rutas reales en Windows | Variables override | Variable que anula OAuth |
| :--- | :--- | :--- | :--- |
| **OpenCode** | `%USERPROFILE%\.config\opencode\opencode.json[c]` (respeta `%XDG_CONFIG_HOME%`, fallback `%APPDATA%\opencode\`), `%USERPROFILE%\.local\share\opencode\auth.json` (`%XDG_DATA_HOME%`), `%ProgramData%\opencode\`, `%USERPROFILE%\.opencode\bin\opencode.exe` | `OPENCODE_CONFIG`, `OPENCODE_CONFIG_DIR`, `XDG_CONFIG_HOME`, `XDG_DATA_HOME` | Variables de proveedor (`ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, etc.) o `{env:...}` en JSON |
| **Claude Code** | `%USERPROFILE%\.claude\` (`settings.json`, `settings.local.json`, `.credentials.json`, `.claude.json`); Desktop: `%APPDATA%\Claude\` | `CLAUDE_CONFIG_DIR` | **`ANTHROPIC_API_KEY`** *(anula la suscripción OAuth `/login` y factura por API)* |
| **Codex CLI** | `%USERPROFILE%\.codex\` (`config.toml`, `auth.json`) | `CODEX_HOME` (o `CODEX_DIR`) | **`OPENAI_API_KEY`** *(anula el login OAuth de ChatGPT)* |
| **Gemini CLI** | `%USERPROFILE%\.gemini\` (`settings.json`, `.env`); Sistema: `%ProgramData%\gemini-cli\` | `GEMINI_CLI_SYSTEM_DEFAULTS_PATH` | **`GEMINI_API_KEY` / `GOOGLE_API_KEY`** *(anulan el login OAuth de Google)* |

### 3.2 Causas de Fallo Observadas y Verificación Real

- **Causas verificadas de ruptura en Windows:**
  1. Usar `cmd.exe` como shell por defecto oculta perfiles/módulos de PowerShell.
  2. Aplicar `env_clear()` o eliminar variables de entorno del usuario (`USERPROFILE`, `APPDATA`, `LOCALAPPDATA`, `XDG_*`, `PSModulePath`, `PATH`) borra configuraciones y logins.
  3. Inyectar `OPENAI_BASE_URL` / `ANTHROPIC_BASE_URL` hacia un proxy local sin el token de sesión correspondiente devuelve `401 Unauthorized` y secuestra los proveedores propios del CLI.
  4. Confinar CLIs de usuario en `AppContainer` sin concesiones explícitas rompe la lectura de archivos con ACLs bajo `%USERPROFILE%` y credenciales en DPAPI / Credential Manager.
  5. Lanzar desde GUI/Menú Inicio sin inspeccionar rutas comunes en Windows (`%USERPROFILE%\.opencode\bin`, `%APPDATA%\npm`, `%LOCALAPPDATA%\Programs`, `%USERPROFILE%\.cargo\bin`, `%USERPROFILE%\scoop\shims`) impide hallar binarios si no están en el `PATH` del sistema.
- **Resultado real medido dentro de `herdr-core v0.1.23` (`CreateEnvironmentBlock` + `ExpandEnvironmentStringsForUserW`):**
  - Variables observadas en `pwsh`: `VER=7.7.1`, `PROF=True`, `UP=C:\Users\kelme`, `APPDATA=C:\Users\kelme\AppData\Roaming`, `OC=C:\Users\kelme\.opencode\bin\opencode.exe`.
  - Binarios detectados en `PATH`: `pwsh`, `powershell`, `opencode`, `sh`, `git`.
  - `opencode 1.17.18` arrancó en **`6,390.6 ms`**, manteniendo **`1 MCP` (`pencil connected`)**, más de **10 proveedores configurados** (`OpenCode Free`, `Cerebras`, `DeepSeek`, `Google`, `OpenRouter`, `ZenMux`, `Nvidia`, `Groq`, etc.) y **`0` errores `401`**; comando `hc send '/models'` respondió en **`616.0 ms`**.

---

## 4. Consumo Real de RAM (GPU vs CPU) y Renderizado Medido

| Stack / Proceso medido | Memoria Working Set / Private | Comportamiento observado |
| :--- | :--- | :--- |
| **`iced 0.14.0` con backend GPU `wgpu` (DX12)** | **`182.52 MB` WS** / **`219.53 MB` Private** *(reposo)* | Alto consumo base en reposo frente al presupuesto ligero. |
| **`iced 0.14.0` con backend CPU `tiny-skia`** | **`29.82 MB` WS** / **`10.91 MB` Private** *(reposo)* | Rasterización completa en CPU (`1180×760`); combinada con invalidación de caché por carácter, re-parseo de Markdown por frame y bucle serial síncrono generó **lag severo al teclear**. |
| **`herdr-app v0.1.21` (GPUI GPU) — Arranque** | — | Ventana lista (`herdr-app status` `rc=0`) en **`1,135.2 ms`** (reinicios: `1,225.5`, `1,095.8`, `1,046.4 ms`). |
| **Pila Herdr en reposo (`herdr-app` + `herdr-core` 3 procs + `OpenConsole`)** | **`150.35 MB` WS** / **`110.36 MB` Private** *(solo Herdr)* | Con `1` shell `pwsh` (`113.03 MB` WS): **`263.38 MB` WS total**. |
| **Pila Herdr activa (`pwsh` + `opencode 1.17.18`)** | **`159.78 MB` WS** / **`115.85 MB` Private** *(solo Herdr)* | Con `pwsh` x2 + `opencode` (`759.61 MB` WS): **`1,146.61 MB` WS total**. |

---

## 5. Proveedores Gratuitos y Límites Observados en Pruebas Reales

- **OpenRouter (`GET https://openrouter.ai/api/v1/models`):**
  - El catálogo puede consultarse incluso sin API key, identificando gratuitos mediante `pricing.prompt == "0"` y `pricing.completion == "0"` o sufijo `:free`.
  - Límites reales observados: **`20 RPM`**, **`50 RPD`** (<\$10 comprados) o **`1,000 RPD`** (\$10+ lifetime all-time), reset `00:00 UTC`, **límite global por cuenta** (múltiples keys de la misma cuenta comparten cuota).
  - En sondas reales (`max_tokens: 1`, timeout `20 s`), algunos backends `:free` devuelven `429` frecuentes antes del tope global, superan `20 s` de respuesta o devuelven `400` si requieren `tools` no vacíos.
- **Google AI Studio (`GET https://generativelanguage.googleapis.com/v1beta/models`):**
  - El endpoint lista modelos no aptos para chat/código junto a los conversacionales (`nano-banana-*`, `*-image`, `*-transcribe*`, `*-tts`, embeddings, `robotics-*`, `deep-research-*`, `*-customtools`, `gemini-omni-*`), además de alias auto-actualizables (`gemini-flash-latest`, `gemini-flash-lite-latest`, `gemini-pro-latest`).
  - Algunos modelos listados responden `402` / `403` por facturación requerida o cuota gratuita `0` (`limit: 0`, `billing required`) en claves gratuitas.
  - Límites free tier observados: Flash/Flash-Lite ~10–15 RPM, ~250K TPM; Pro/Exp ~5 RPM, 25–100 RPD, ~250K TPM (reset `00:00 PT`).
- **Cerebras (`GET https://api.cerebras.ai/v1/models`) y Ollama (`GET <base_url>/api/tags`):**
  - Cerebras Free Trial: 5–30 RPM, techo hasta 14,400 RPD, 30K–60K TPM uncached (~90K cached), 1M TPD sin tarjeta, velocidad ~1,850–3,000+ tok/s.
  - Ollama local: `num_ctx` por defecto 2K–4K (ampliable según VRAM del KV cache); modelos 7B–8B presentan *schema drift* en llamadas a herramientas frente a ≥32B.

---

## 6. Particularidades Verificadas del Sistema Operativo Windows 10/11

- **Teclado y atajos reservados:**
  - En teclados ES/LATAM, **`Ctrl+Alt+<letra>` equivale a `AltGr`**.
  - **`Alt+Shift`** alterna el idioma/distribución del teclado.
  - Atajos reservados/conflictivos del sistema: `Alt+F4`, `Ctrl+Shift+Esc` (Administrador de Tareas), `Ctrl+Alt+Del`, `Win+*`, `F10`, `F11`.
- **Almacén de credenciales:** **Windows Credential Manager** tiene un límite práctico de **~2,560 bytes por entrada** (requiere una entrada por secreto si son extensos).
- **Audio / Micrófono (WASAPI):** en modo compartido puede abrir a 44.1 o 48 kHz estéreo; si el usuario desactiva el acceso en *Configuración > Privacidad > Micrófono* (`ms-settings:privacy-microphone`), la captura falla con `DeviceNotAvailable` o devuelve silencio plano (`RMS == 0`).
- **Notificaciones (`winrt-notification`):** soporte limitado de botones de acción interactivos y callbacks frente a Linux D-Bus o macOS.
- **Suspensión del sistema:** evitable de forma nativa durante tareas activas mediante Win32 `SetThreadExecutionState` (`ES_CONTINUOUS | ES_SYSTEM_REQUIRED`).
