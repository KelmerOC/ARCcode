# Plan Maestro de Arquitectura y Desarrollo: ARCcode

> **Estado del documento:** Plan Maestro definitivo (Fases 1–4) — **Auditado y corregido integralmente tras la Auditoría Fase 5 (High + Neon)**  
> **Proyecto:** **ARCcode** (binario `arccode`, crates `arccode-*`)  
> **Alcance:** Exclusivamente investigación, arquitectura, diseño UI/UX, tabla de atajos, diagramas, plan por fases y gobierno de documentación/Git. **Cero código fuente escrito en esta sesión.**  
> **Fecha de referencia técnica:** Diciembre 2026

---

## 0. Decisiones Fundamentales, Identidad y Sistemas Operativos

### 0.1 Elección del Nombre del Proyecto
Se evaluaron las cuatro opciones candidatas (`freecode`, `llmcode`, `freellmcode` y `ARCcode`):
- **Nombre provisional y recomendado a largo plazo:** **`ARCcode`** (binario CLI/app: `arccode`; espacio de crates: `arccode-core`, `arccode-runtime`, `arccode-storage`, `arccode-voice`, `arccode-ui`).
- **Por qué se descartan las alternativas:** `freecode` genera colisión de marca y búsqueda con *freeCodeCamp* y encasilla la herramienta como "solo gratuita"; `llmcode` y `freellmcode` atan el producto a la jerga temporal "LLM" y pierden sentido cuando el usuario combina modelos locales, CLIs externos o cuentas BYOK de pago.
- **Por qué `ARCcode`:** Breve, memorable, neutral frente al modelo de negocio (gratuito, local o BYOK), evoca *Agentic Routing & Control*, y es cómodo de escribir en terminal y nombres de paquetes.

### 0.2 Sistemas Operativos Objetivo y Matriz de Diferencias
ARCcode se diseña desde el inicio para **tres plataformas de primera clase**:
1. **Windows 10 (compilación 1809+, mínimo para ConPTY) y Windows 11**
2. **macOS 13+ (Apple Silicon e Intel)**
3. **Linux (X11 y Wayland; PipeWire / PulseAudio / ALSA)**

| Dimensión técnica | Windows 10 (1809+) / 11 | macOS 13+ (Apple Silicon / Intel) | Linux (X11 / Wayland) | Abstracción / Crate Rust |
| :--- | :--- | :--- | :--- | :--- |
| **Terminal integrada (PTY)** | **ConPTY** (`CreatePseudoConsole`), secuencias VT100/ANSI vía API Win32. | **POSIX PTY** (`openpty` / `forkpty`). | **POSIX PTY** (`openpty` / `forkpty`). | `portable-pty = "0.9.0"` + `alacritty_terminal = "0.26.0"` (widget custom `iced` en Fase 2a) |
| **Renderizado GPU, IME y Fallback** | `tiny-skia` por defecto en arranque (`< 40 MB` RAM) con override `ICED_BACKEND=wgpu` para DirectX 12. Manejo IME (`Preedit`/`Commit` en `iced 0.14.0`) para tildes y teclas muertas ES/LATAM. | `tiny-skia` por defecto con override `ICED_BACKEND=wgpu` (Metal). Eventos IME nativos en `iced 0.14.0`. | `tiny-skia` por defecto con override `ICED_BACKEND=wgpu` (Vulkan X11/Wayland). Manejo explícito IME (`Preedit`/`Commit`) para Wayland/IBus/Fcitx. | `iced = "0.14.0"` |
| **Micrófono y permisos** | **WASAPI** (modo compartido; puede abrir a 44.1/48 kHz estéreo). Si Privacidad > Micrófono está bloqueada, falla con `DeviceNotAvailable` o audio plano (`RMS == 0`). Enlace directo: `ms-settings:privacy-microphone`. | **CoreAudio**. Obligatorio `NSMicrophoneUsageDescription` en `Info.plist` (bundle `.app`). Si se ejecuta desde CLI/terminal, TCC vincula el permiso al terminal padre y tras un rechazo entrega **silencio puro (`RMS == 0`)**. Enlace directo: `x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone`. | **PipeWire** (estándar actual), **PulseAudio** o **ALSA**. En Flatpak/Snap requiere portal de audio; en nativo suele ser inmediato. | `cpal = "0.18.2"` (feature opcional `voice`) |
| **Modificador primario (`Mod`) y teclas conflictivas** | `Mod = Ctrl`. `Win+*` reservado. **`Ctrl+Alt+<letra>` equivale a `AltGr`** en teclados ES/LATAM (prohibido). **`Alt+Shift` cambia el idioma del teclado** (evitado en PTT). `Fn` en laptops afecta `F1–F12`. | `Mod = Cmd`. `Option` genera símbolos (`@`, `#`, `~`). `Ctrl` queda libre para señales de terminal (`Ctrl+C/A/E/J`). **`Ctrl+Space` cambia Input Source** (evitado). `F1–F12` en laptops suelen exigir `Fn`. | `Mod = Ctrl`. `Super+*` reservado por WM/DE. **`Ctrl+Space`** suele activar IBus/Fcitx (evitado). IBus intercepta `Ctrl+Shift+U`, `Ctrl+Shift+E` y en algunas distros GNOME `Ctrl+.` (emoji picker). `Fn` afecta `F1–F12`. | Motor de keybindings en `arccode-core` mapeando `Mod` lógico según SO |
| **Atajos reservados del SO (prohibidos)** | `Alt+F4`, `Ctrl+Shift+Esc`, `Ctrl+Alt+Del`, `Win+*`, `Alt+Shift` (idioma). `F10` (menú clásico), `F11` (pantalla completa). | `Cmd+Q`, `Cmd+H`, `Cmd+M`, `Cmd+Tab`, `Cmd+Space` (Spotlight), ``Cmd+` `` (ciclar ventanas), `Ctrl+Up/Down`, `Ctrl+Space` (Input Source). `Ctrl+Cmd+F` (pantalla completa). | `Ctrl+Alt+F1..F7` (TTY), `Alt+F4`, `Ctrl+Alt+L` (bloqueo), `Super+*`, `Ctrl+Space` (IME). `F10` (menú), `F11` (pantalla completa). | Validador estático + advertencia en editor de atajos |
| **Notificaciones nativas** | Toast Notifications vía `winrt-notification`: **informativas / click-to-focus básico** (sin depender de botones interactivos WinRT avanzados). | Notification Center (`UNUserNotificationCenter`; requiere bundle firmado para acciones avanzadas). | D-Bus (`org.freedesktop.Notifications` en GNOME, KDE, `dunst`, `mako`). | `notify-rust = "4.19.0"` |
| **Almacén seguro de secretos** | **Windows Credential Manager** (límite práctico ~2,560 bytes por entrada; una clave por entrada). | **macOS Keychain** (puede pedir confirmación si cambia la firma del binario). | **Secret Service API** (D-Bus: `gnome-keyring`, `kwallet`) o `keyutils` del kernel. | `keyring = "4.2.0"` |
| **Rutas de config / datos / caché** | `%APPDATA%\ARCcode\` y `%LOCALAPPDATA%\ARCcode\`. | `~/Library/Application Support/ARCcode/` y `~/Library/Caches/ARCcode/`. | XDG: `~/.config/arccode/`, `~/.local/share/arccode/`, `~/.cache/arccode/`. | `directories = "6.0.0"` |
| **Aislamiento (Sandbox)** | **Default compatible:** **Job Objects** (`KILL_ON_JOB_CLOSE` + cuotas RAM/CPU) + **Restricted Token** + ACL dedicada al worktree + Env Scrubbing + Proxy localhost. **AppContainer** como perfil estricto opcional (con advertencia sobre toolchains/loopback) o WSL2 opcional. | **Seatbelt (`sandbox-exec -f profile.sb`)** por defecto (bloqueo `EPERM` a `~/.ssh`, `~/.aws`); opcional Apple Containerization Framework en macOS Tahoe+ Apple Silicon. | **Bubblewrap (`bwrap`)** (namespaces sin root) + **Landlock LSM** (+ `seccomp-bpf` opcional). | `windows-sys = "0.101.0"` (Win) y `libc = "0.2.191"` (Unix) aislados en `arccode-runtime/src/platform/` |

---

## 1. Síntesis de la Fase 1: Investigación Verificada (2026)

### 1.1 Verificación de Nombres Reales de Proyectos y Comandos

| Término consultado | Identidad / Repositorio real verificado (2026) | Licencia / Tipo | Conclusión práctica para ARCcode |
| :--- | :--- | :--- | :--- |
| **OpenCode** | **`anomalyco/opencode`** *(antes `sst/opencode`)* | MIT (Rust + TS/SolidJS; migró desktop de Tauri v2 a Electron) | Confirmó el riesgo de divergencias WebKitGTK vs WebView2 en Tauri y el costo RAM de Electron. Adoptamos su separación clara entre modo lectura/plan y ejecución. |
| **Gentle Shell** | **`Gentleman-Programming/gentle-shell`** | MIT (Harness/orquestador Pi-native) | Adoptamos su filosofía de memoria persistente (*Engram*) y control sobrio orientado a desarrolladores. |
| **Gentle UI (desktop)** | **`Gentleman-Programming/gentle-shell-gpui`** *(no existe repo público llamado `gentle-ui`)* | MIT (100% Rust + GPUI) | **Molde base principal:** arquitectura `gentle-core` pura, comunicación estructurada desacoplada, estética *Zero-Chrome* (bordes 1px, superficies tonales), perfiles de densidad (*Comfort/Compact*) e inspector de agentes. |
| **hrder / hrderm** | **`Herdr`** (`ogulcancelik/herdr` / `herdrdev/herdr`) | Apache 2.0 (Rust TUI + daemon) | **Molde multi-agente:** máquina de estados explícita (`Working`, `Blocked`, `Idle/Done`, `Error`), **Roll-up jerárquico** al sidebar y separación de capa de ejecución respecto a la UI. |
| **Agy / Antigravity** | **Google Antigravity** (`agy` CLI / IDE) | Propietario / CLI | Comandos reales verificados: **`/swarm`** (coordinador + workers en slices/workspaces + verificador sobre tablero con `@mención`) y **`/grill-me`** (entrevista previa 1 pregunta a la vez con respuesta recomendada). Ambos se adoptan como flujos nativos de ARCcode. |
| **Omniroute** | **`OmniRoute`** (`cheaper-inference/OmniRoute`, antes `diegosouzapw/OmniRoute`) | MIT (TS/Node) | Referencia de combos/fallbacks, gateway local compatible OpenAI y soporte MCP. |
| **claucodeFree** | *Variación no literal.* Equivalentes reales: **`free-claude-code`** (`Rishurajgautam24/free-claude-code`) y **`CLIProxyAPI`** (`router-for-me/CLIProxyAPI`) | Open-source (Python / Go) | Demuestran el valor de un proxy local multi-protocolo en el host para exponer rutas/credenciales sin filtrar claves al proceso del CLI. |
| **llmfree** | *Variación no literal.* Equivalentes reales: **`Free-LLM`** (`nejib1/Free-LLM`) y **`FreeLLMAPI`** (`tashfeenahmed/freellmapi`) | Open-source (Python / TS) | Referencia de agregación de APIs gratuitas con rotación ante `429`. |
| **OrcaRouter** | **`OrcaRouter`** (`api.orcarouter.ai` / `OrcaRouter Lite`, MIT) | Gateway / Router BYOK | **No es un proveedor de cómputo gratuito**; es una capa de enrutamiento BYOK y screening de tool calls. Referencia conceptual, no fuente de tokens gratis. |
| **Playwright CLI** | **`@playwright/cli`** (Microsoft, Playwright `v1.59+`), junto a **`agent-browser`** (Vercel Labs, Rust+CDP) y **`Lightpanda`** (Zig+V8, MCP nativo) | Open-source | Sustituyen el Playwright MCP pesado mediante **snapshots compactos + referencias `@e1`, `@e2`**, ahorrando decenas de miles de tokens en modelos gratuitos. |

> **Profundización verificada en GitHub (Top 10 por proyecto, Multi-CLI y Matriz de Rescate):** El análisis línea por línea de los repositorios `anomalyco/opencode` (`v2.5.1`), `Gentleman-Programming/{gentle-shell,gentle-shell-gpui,engram}`, `herdrdev/herdr` (`v0.9.5`) + `smtg-ai/claude-squad` + `kcosr/herdr-web`, enrutadores gratuitos (`OmniRoute`, `free-claude-code`, `CLIProxyAPI`, `Free-LLM`, `freellmapi`) y `agy` reside íntegro en [`research/research-github-top10-and-multicli.md`](research/research-github-top10-and-multicli.md).
> - **Trucos prácticos copiados tal cual (sin añadir crates fuera de `ADR-003`):** modos `Build`/`Plan` (`Mod+Shift+B`), pestañas *lazy* (`TabState::Unbuilt`), auto-contraste *Ink Nudge* WCAG AA + `OLED Black`, flag `CREATE_NO_WINDOW` en Windows, limpieza real de payloads compactados + precomputación background con buffer `max(15%, 16k)`, cancelación de `oneshot` huérfanos, guarda `HTTP 499`, inspección de errores en `HTTP 200`, tope `max_trusted_cooldown`, `session_id` sticky, pings SSE keepalive en `<think>`, `session-profile-freeze`, catálogo embebido estilo `models.dev`, memoria FTS5 en 3 capas estilo Engram, `Undo`/`Redo` sincronizado CIR + Shadow Git con guarda `tooBroad`, motor híbrido Multi-CLI estilo Herdr en JSON + OSC + `--seq` con `PendingIdleConfirmation` (3×100 ms/700 ms) + `IdleScreenScanSkipInput` (`content_seq`) + `AgentJobTracker` + `ARCCODE_ENV=1` + pausa 100 ms pre-`Enter` + diffs lazy en 2 niveles (`numstat`).
> - **Anti-patrones descartados explícitamente:** `wry`/WebView2/WebKitGTK y `rquickjs`, lanzar Node.js por pestaña, dependencia de `tmux` externo y polling por `capture-pane` + SHA-256, hooks shell en cada tool call (`PreToolUse`/`PostToolUse`/`Stop`), fondos de video / reproductor Python de 150 MB, `libghostty-vt` en Zig y plugins `.dll`/`.so`.

### 1.2 Elección de Lenguaje y GUI Desktop: Por qué 100% Rust + `iced 0.14.0`
Tras comparar las alternativas estables vigentes (`iced 0.14.0`, `gpui 0.3.0`, `eframe/egui 0.38.0`, `slint 1.19.0`, `dioxus 0.7.10`, `tauri 2.13.0` + Solid/Preact):
- **Decisión:** **100% Rust (MSRV `1.91+`, fijado en `rust-toolchain.toml`) con `iced = "0.14.0"`**, sin Node, sin npm, sin Electron y sin WebView.
- **Justificación con datos verificados:**
  - **Consumo y peso mínimos:** `iced 0.14.0` consume **~20–40 MB de RAM en reposo** y compila a un binario único de ~10–20 MB, sin recolector de basura JavaScript ni procesos WebView2 (que en Tauri suben a 60–150 MB activos).
  - **Paridad real en Windows, macOS y Linux:** Renderizado GPU nativo vía `wgpu` (DirectX 12, Metal y Vulkan) con fallback software `tiny-skia` en equipos sin GPU acelerada, evitando tanto la inmadurez actual de `gpui 0.3.0` en Windows como las inconsistencias entre WebView2 y WebKitGTK que llevaron a OpenCode a migrar a Electron.
  - **Modificabilidad sin saturación:** Arquitectura Elm limpia, widget `pane_grid` integrado para paneles reacomodables y sistema de paletas/estilos dinámicos alimentados por JSON. Al mantener `arccode-ui` detrás de un contrato de eventos/comandos, la capa visual sigue siendo intercambiable a futuro sin tocar el núcleo.

### 1.3 Proveedores Gratuitos Confiables (Estado Real 2026)

| Tier | Proveedor | Límites reales (Free Tier 2026) | Velocidad / Contexto | Tool Calling (Agentes/MCP) | Rol en ARCcode |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **Tier 1 (Agentes)** | **Google AI Studio** (Gemini API) | Flash/Lite: ~10–15 RPM, ~250K TPM. Pro/Exp: ~5 RPM, 25–100 RPD. Reset 00:00 PT. *(Caveat: datos usados para mejora en free tier).* | Alta (80–150+ tok/s) / 128K–1M+ | **Muy fiable** en multi-turn y esquemas complejos | Primario recomendado en combos agénticos gratuitos. |
| **Tier 1 (Agentes)** | **OpenRouter** (`:free` / `openrouter/free`) | **20 RPM**. **50 RPD** (<$10 comprados) o **1,000 RPD** ($10+ lifetime). Reset 00:00 UTC. **Límite global por cuenta.** *(Backends `:free` upstream pueden limitar antes del tope global).* | Variable / 32K–256K+ | **Bueno** (`openrouter/free` filtra por soporte de `tools`) | Agregador principal y respaldo con telemetría exacta (`/api/v1/key`, `/api/v1/generation` con retardo 500–1500 ms). |
| **Tier 1 (Velocidad)** | **Cerebras** (Free Trial) | 5–30 RPM, hasta 14,400 RPD techo, 30K–60K TPM uncached, **1M TPD**. Sin tarjeta. | **Extrema** (1,850–3,000+ tok/s) / 32K–128K | **Moderado-Bueno** (exige validación JSON estricta en cliente) | Primario ultrarrápido incluido desde MVP con validación de esquema en Rust y fallback automático. |
| **Tier 1 (Local/Privado)** | **Ollama / Local** | Sin cuotas externas (limitado por VRAM/RAM local). | Según hardware / `num_ctx` configurable | **Fiable en ≥32B**; frágil en 7B–8B (*schema drift*) | Respaldo offline, privacidad total y salida ante cortes de internet. |
| **Tier 2 (Con límites)** | **Groq** (Free Tier) | 30 RPM, ~100–1,000 RPD, **8,000 TPM** (cuello de botella crítico), ~200K TPD. | Muy alta (300–500+ tok/s) / 32K–128K nominal (**8K efectivo/turno**) | **Frágil en agentes** (prompts + MCP superan 8K TPM en 1–2 turnos) | Protegido por `effective_tpm_cap` en el Guard; útil para tareas cortas/resúmenes y advertido en combos MCP/paralelos. |
| **Tier 2 (Con límites)** | **NVIDIA NIM** (`build.nvidia.com`) | **~40 RPM** dinámico (prototipado, sin expiración). | Media-Alta / 32K–128K | Soportado, sensible a ráfagas (`429`) | Respaldo secundario con pacing/cooldown. |
| **Tier 2 (Con límites)** | **Mistral** (La Plateforme / Codestral) | **1 RPS estricto**, ~30 RPM, 300K–500K TPM. *(Caveat: verificación telefónica/prepago y entrenamiento en Experiment).* | Media-Alta / 128K–256K | Bueno en código puntual; 1 RPS frena agentes paralelos | Recomendado para tareas individuales de código; advertido si se asigna a múltiples trabajadores `/swarm`. |
| **Tier 3 (Respaldo)** | **SambaNova Cloud** | 20 RPM, **20–200 RPD**, 200K TPD por modelo. | Alta / 32K–128K | Variable según modelo preview | Último recurso en combos gratuitos largos. |
| **Descartados como gratis** | **GitHub Models**, **Chutes.ai**, **Hugging Face Inference** | GitHub Models **retirado**; Chutes.ai solo **pago** ($3–$20/mes); HF Inference **$0 créditos gratis** (`HTTP 402`). | — | — | **No incluidos** en los presets gratuitos de fábrica (disponibles solo si el usuario añade credenciales BYOK donde aplique). |

---

## 2. Fase 2: Diseño del Núcleo del Sistema

### 2.1 Lista Mínima Definitiva de Tecnologías y Presupuesto de Recursos

**Lenguaje único:** Rust (**MSRV `1.91+`**, exigido por `notify = "9.0.0"` y fijado en `rust-toolchain.toml`).  
**Prohibición de saturación:** Sin runtimes JS/Node/Python embebidos, sin crates redundantes de TOML/YAML (todo se serializa en JSON versionado con `serde_json`), sin crates de hashing criptográfico extra para detección de cambios locales (FNV-1a 64-bit en Rust `std` + longitud + `mtime`), sin OpenSSL del sistema (`rustls-tls`), y sin dependencias pre-release (como `ort 2.0.0-rc.x`).

| Categoría | Crate / Componente | Versión estable exacta | Features / Alcance y por qué es indispensable |
| :--- | :--- | :--- | :--- |
| **Interfaz GPU** | `iced` | **`0.14.0`** | `features = ["canvas", "wgpu", "tiny-skia"]`; GUI 100% Rust con **`tiny-skia` por defecto** (`< 40 MB` RAM) y override `ICED_BACKEND=wgpu`, `pane_grid` nativo, GenUI en `iced::widget::canvas` (sin `svg`/`resvg`), temas dinámicos y soporte IME (`Preedit`/`Commit`) en Win/macOS/Linux. |
| **Runtime Async** | `tokio` | **`1.54.2`** | Concurrencia multi-agente, canales `mpsc` en memoria, timers TTFT/idle-chunk y gestión de subprocesos. |
| **Cliente HTTP/SSE** | `reqwest` | **`0.13.5`** | **`features = ["stream", "rustls-tls"]`** (cero dependencia de OpenSSL en Linux). Combinado con un **módulo parser SSE puro en `arccode-runtime`** (framing `\n\n`, reensamblado de UTF-8 partido entre chunks TCP y eventos `event:` de OpenAI/Anthropic/Gemini). |
| **Proxy HTTP Local** | `axum` | **`0.8.9`** | Servidor HTTP/1.1 + SSE local en `127.0.0.1` para el Proxy de Credenciales/LLM multi-protocolo (comparte stack Tokio/Hyper con `rmcp 3.15.0` sin duplicar motores). |
| **Serialización** | `serde` + `serde_json` | **`1.0.230`** / **`1.0.157`** | Historial interno (CIR), payloads de APIs, esquemas MCP y todos los archivos de config/temas/combos/atajos en JSON con `schema_version`. |
| **Base de datos local** | `rusqlite` | **`0.44.0`** | **`features = ["bundled"]`** (garantiza SQLite WAL + FTS5 en Windows y Linux sin requerir `libsqlite3-dev`) para historiales, memoria, checkpoints, búsqueda y registro de puertos. |
| **Protocolo MCP** | `rmcp` | **`3.15.0`** | SDK oficial de MCP en Rust (`client`, `server`, `macros`, `transport-io`). |
| **Terminal / PTY** | `portable-pty` + `alacritty_terminal` | **`0.9.0`** / **`0.26.0`** | Abstracción ConPTY/POSIX PTY (`portable-pty`) y emulación VT100/ANSI (`alacritty_terminal`) montada sobre widget custom `Canvas`/`Shader` en `iced` (implementación incremental: visor de salida ANSI en F1, terminal interactiva completa + IME en F2a). |
| **File Watching** | `notify` | **`9.0.0`** | Detección eficiente de ediciones externas del usuario fuera de la app (combinado con debounce 500–1000 ms + FNV-1a 64-bit/`len`/`mtime` en `std`). |
| **Git nativo** | `gix` | **`0.70.0`** | **`default-features = false`** (solo lectura rápida, diffs hunk-por-hunk y rev-walk en Rust puro sin FFI C). El binario **`git` CLI** del sistema se invoca para operaciones de escritura compleja (`worktree add/remove`, `merge`/`apply` y creación/restauración de refs de checkpoint). |
| **Estimación de tokens** | `tiktoken-rs` | **`0.12.1`** | Conteo BPE local rápido cuando un proveedor omite `usage`, calibrado por EMA con respuestas reales. |
| **Secretos del SO** | `keyring` | **`4.2.0`** | Guarda API keys y tokens MCP en Credential Manager / Keychain / Secret Service sin texto plano. |
| **Avisos nativos** | `notify-rust` | **`4.19.0`** | Notificaciones agrupadas nativas (D-Bus Linux, Notification Center macOS, Toast informativo/click-to-focus en Windows). |
| **Rutas estándar** | `directories` | **`6.0.0`** | Ubicación limpia de config, datos y caché fuera de las carpetas de proyectos del usuario. |
| **Primitivas OS (Windows)** | `windows-sys` | **`0.101.0`** | `[target.'cfg(windows)'.dependencies]` restringido a `arccode-runtime/src/platform/`: Job Objects (`KILL_ON_JOB_CLOSE`), **`CREATE_NO_WINDOW` (`0x08000000`) obligatorio en todo subproceso** (evita flashes negros de `git.exe`/CLIs), Restricted Tokens, ACLs de worktree y AppContainer opcional. |
| **Primitivas OS (Unix)** | `libc` | **`0.2.191`** | `[target.'cfg(unix)'.dependencies]` restringido a `arccode-runtime/src/platform/`: `setpgid`/`killpg` para terminación de árboles de procesos y syscalls Landlock LSM en Linux. |
| **Voz (Feature opcional `voice`, lazy)** | `cpal` + `nnnoiseless` + binario externo `whisper-cli` | **`0.18.2`** / **`0.5.2`** / `whisper.cpp` estable | Captura multiplataforma (`cpal`), pipeline DSP puro en Rust (mezcla mono + adaptación 44.1→48 kHz + AGC `f32` + `nnnoiseless` denoise/VAD con pre-roll/hangover + decimador FIR 3:1 a 16 kHz + cabecera WAV RIFF de 44 bytes en `std`, 0 crates extra) y subproceso efímero `whisper-cli` descargado bajo demanda en `data_local_dir/voice_bin/`. |

#### Presupuesto de Recursos y Presets de Consumo
- **Metas estrictas de consumo:**
  - **Reposo (ventana abierta sin proyectos activos):** `< 40 MB RAM`, `< 0.5% CPU`, `0 FPS` sin eventos.
  - **Ventana minimizada o en segundo plano:** Redibujo pausado (`0% GPU` en backend `wgpu`; `0% CPU de render` en fallback software `tiny-skia`), watchers con debounce 1000 ms, suspensión de polling de cuotas.
  - **1 proyecto activo (1 agente + 1 sesión de terminal):** `< 120 MB RAM`, `< 3% CPU` en espera de red.
  - **3 proyectos abiertos (1 activo + 2 en segundo plano hibernados):** `< 220 MB RAM`.
  - **Pico transitorio de dictado por voz (`whisper-cli` `small-q5_0`):** `+400–550 MB RAM` durante los **2–5 s** de transcripción en CPU normal y **`0 MB` residuales** al finalizar el subproceso (o al expirar el TTL opcional de 30 s en Equilibrado/Intensivo).
- **Estrategias de bajo consumo:** Proceso único en memoria sin sobrecosto IPC en MVP–v1.0; **pestañas *lazy* (`TabState::Unbuilt`)** que solo instancian widgets/PTY al activarse; carga *lazy* de voz, paneles secundarios y árboles de diff en 2 niveles (`numstat` en tarjetas, diff completo solo al enfocar); hibernación automática de proyectos inactivos (> 5 min sin actividad: vacía mensajes de RAM a SQLite manteniendo solo estado de alerta); virtualización de listas largas, *ring-buffer* acotado en cada terminal y **evicción real de payloads compactados** en memoria (evitando fugas OOM de sesiones largas).
- **Presets de consumo seleccionables:**

| Preset | Agentes paralelos máx. | Proyectos calientes en RAM | Scrollback por PTY | Política `whisper-cli` y modelo sugerido | Uso recomendado |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **Eco (Ligero)** | 2 | 1 (resto hibernados) | 2,000 líneas | Cierre inmediato (**0 MB residuales**) · `small-q5_0` (~190 MB) | Laptops 8 GB RAM / batería |
| **Equilibrado (Default)** | 4 | 2 | 5,000 líneas | TTL opcional **30 s** para dictados encadenados (luego 0 MB) · `small-q5_0` | Equipos normales 8–16 GB RAM |
| **Intensivo** | 8 | 4 | 10,000 líneas | TTL opcional **30 s** (luego 0 MB) · `large-v3-turbo-q8_0` (~880 MB) | Workstations ≥ 16 GB RAM |

### 2.2 Base Modificable por Crates, `CommandRegistry` y `schema_version`

Inspirado en `gentle-core` + `herdr`, el workspace se divide en **5 crates con fronteras unidireccionales**:
- **Modelo de proceso para MVP–v1.0:** **Proceso único** donde `arccode-ui` y `arccode-runtime` se comunican mediante canales **`tokio::sync::mpsc` en memoria** (máxima ligereza `< 40 MB` RAM y cero sobrecosto de serialización IPC). Al respetarse estrictamente la frontera de eventos/comandos entre ambos crates, el runtime queda listo para extraerse como daemon IPC (Unix socket / named pipe) en **Post-v1.0** sin reescribir la UI ni el núcleo.

1. **`arccode-core` (100% Rust puro, sin UI ni I/O):** Tipos de dominio, CIR, modos **`Build`/`Plan`**, máquinas de estado de agentes (`Working`, `Blocked`, `Idle`, `Done`, `Error`), reglas de router/combos/circuit-breaker/`max_trusted_cooldown`/`session-profile-freeze`, motor declarativo de detección Multi-CLI en JSON (`schema_version: 1`), `CommandRegistry`, mapa/validador de atajos, `list_nav` / cálculos *Ink Nudge* WCAG AA, políticas de recorte/evicción real y esquemas versionados. Verificado en CI con `cargo tree -e normal -p arccode-core`.
2. **`arccode-runtime` (motor de ejecución):** Orquestación y ejecución de combos, cliente HTTP/SSE (`reqwest` + parser SSE propio), proxy local multi-protocolo (`axum 0.8.9`), Secret Redactor, cliente/servidor MCP (`rmcp 3.15.0`), adaptadores de CLIs externos (1 módulo por CLI), mediador de paralelismo, gestión de PTYs y sandbox/primitivas OS en `src/platform/`.
3. **`arccode-storage` (persistencia externa al proyecto):** SQLite WAL + FTS5 (`rusqlite` `bundled`), memoria persistente, shadow checkpoints / shadow git para carpetas sin `.git`, registro de puertos, migradores de `schema_version`, retención/limpieza y exportación/importación portátil.
4. **`arccode-voice` (feature opcional `voice`, lazy):** Captura `cpal`, pipeline DSP en Rust puro (mono, 44.1→48 kHz, AGC `f32`, `nnnoiseless` denoise + VAD con pre-roll/hangover, decimador 3:1 a 16 kHz, WAV 44 bytes) y ciclo de vida del subproceso `whisper-cli`. Desactivable completamente en compilación o ajustes.
5. **`arccode-ui` (`iced 0.14.0`, intercambiable):** Renderizado GPU/software, temas JSON dinámicos, `pane_grid`, vista limpia, vista multi-agente, cola de aprobaciones, paleta de comandos, IME e i18n (ES/EN). Solo envía `CommandInvocation` y consume `UiEvent`.

#### Registro Central de Acciones (`CommandRegistry`)
Toda función de ARCcode se registra una sola vez en `arccode-core::commands`:
- Estructura: `{ id: CommandId, title_key, category, allowed_zones: Vec<FocusZone>, default_profiles, requires_confirmation, args_schema }`.
- **Única fuente de verdad:** Botones de UI, Cola de Aprobaciones, Paleta de Comandos (`Mod+Shift+P`), comandos con `/` en el chat, teclas `F1–F12`, atajos estándar, Leader Key (`Mod+E`), voz y futuras macros/botones rápidos invocan el mismo `CommandId`.

#### Formato Versionado (`schema_version`) y Puntos de Extensión
- Todos los archivos JSON (`settings.json`, `combos.json`, `keybindings.json`, `themes/*.json`, `mcps.json`, `skills-manifest.json`, `arccode-backup.json`) incluyen `"schema_version": 1`.
- **Migración sin pérdida:** Copia `.bak` automática, migradores puros encadenados (`v1 -> v2 -> ...`) y preservación de campos desconocidos (`extra_fields`).
- **Puntos de extensión sin tocar el núcleo:** `ProviderAdapter`, `ExternalCliAdapter`, `ThemePack` (JSON en tiempo de ejecución), `InputTrigger` y **`PanelSlot`** (extensibilidad modular en tiempo de compilación en Rust/`iced` y, en Post-v1.0, paneles declarativos vía JSON/MCP — **no** librerías `.dll`/`.so` dinámicas sin ABI estable).

### 2.3 Sistema de Combos (Normales y de Orquestación), CIR y Recorte de Salidas

#### Combos Normales y Combos de Orquestación
- **Modelo suelto:** Puntero directo a `(provider_id, model_id, account_profile)`.
- **Combo Normal:** Lista ordenada por tiers de prioridad y peso (`tier 1..N`), con políticas configurables:
  - `on_capability_mismatch`: `downgrade_compatible` (solo hacia modelos que conserven las capacidades requeridas) o `pause_and_ask`.
  - `on_all_failed`: `pause_and_notify` (default), `wait_shortest_cooldown` o `fallback_local_ollama`.
- **Combo de Orquestación:** Define un equipo completo reutilizable:
  - **Orquestador:** Modelo suelto, combo normal o CLI externo.
  - **Trabajadores (1..N roles):** Pueden **reutilizar combos existentes por referencia** (`combo_id`), **crear combos inline al momento** o asignar un CLI externo.
  - **Verificador opcional:** Rol dedicado a ejecutar pruebas/checks sobre el resultado de los trabajadores (integrado con `/swarm`).
  - **Advertencia preventiva de cuotas en paralelo:** Al crear o lanzar un Combo de Orquestación con múltiples trabajadores, ARCcode alerta si algún rol asigna un proveedor de cuota baja (`< 100 RPD` como OpenRouter sin recarga, `<= 1 RPS` como Mistral o `8K TPM` como Groq), sugiriendo escalonar concurrencia o usar Tier 1 (Google AI Studio / Cerebras / Ollama).

#### Historial Interno Común (CIR — Canonical Intermediate Representation)
- Almacena cada turno de forma agnóstica al proveedor: `role` (`system`, `user`, `assistant`, `tool`) + bloques estructurados (`Text`, `Reasoning`, `ToolCall { id, name, args_json }`, `ToolResult { call_id, content, is_error }`).
- **Traductores al vuelo por proveedor:** OpenAI (`/v1/chat/completions` y `/v1/responses`), Anthropic (`/v1/messages` con alternancia estricta `user`/`assistant`) y Gemini (`function_call`/`function_response`).
- **Atomicidad de streaming, `session_id` sticky e idempotencia:** Si un stream cae a mitad de un `ToolCall` incompleto, se descarta el acumulador parcial corrupto y se reintenta el turno limpio en el candidato de respaldo; `call_id` impide ejecuciones duplicadas de herramientas ya completadas. Cada sesión conserva un **`session_id` sticky** (sin regenerarlo en round-robin) para preservar el *prompt caching* de los proveedores, y congela el perfil de modelo/esfuerzo heredado al arrancar (**`session-profile-freeze`**) para que cambios globales no alteren sesiones activas.
- **Descubrimiento dinámico de modelos por proveedor, caché SQLite y auto-curación (`ADR-012`, estándar obligatorio para todos los proveedores presentes y futuros):**
  - **Cero listas fijas obsoletas:** Al elegir un proveedor, guardar su API key, pulsar refresco manual o iniciar la app en segundo plano (si la caché SQLite supera `6–12` horas), `arccode-runtime` consulta los endpoints oficiales (`/api/v1/models` en OpenRouter incluso sin clave, `/v1beta/models` filtrado por `generateContent` en Google AI Studio, `/v1/models` en Cerebras y `<base_url>/api/tags` en Ollama) leyendo ventanas de contexto reales y soporte de `tools`.
  - **Cero modelos fantasma — Prioridad Live -> Caché SQLite (`arccode.db`) real -> Vacío (`0` modelos):** Con internet y clave válida (u Ollama activo) manda la lista real devuelta por la API; offline se usa únicamente la última caché real guardada en `arccode.db`. Sin clave en AI Studio/Cerebras o sin servidor Ollama local, se muestran **`0` modelos** con mensaje claro y nunca se inyectan modelos inventados ni proveedores no configurados en `Combo Auto`.
  - **Filtro inteligente, orden por generación y validación universal de `20 s` (`Solo gratuitos disponibles`):** Por defecto se excluyen modelos no aptos para chat/código (`*-image`, `nano-banana-*`, `*-transcribe*`, TTS, embeddings, `robotics-*`, `deep-research-*`, `*-customtools`, `gemini-omni-*`), snapshots fechados y generaciones antiguas (`gemini-2.5-*`, `gemini-3-flash-preview`, `gemini-3.1-*-preview`), priorizando alias recomendados (`gemini-flash-latest`, `gemini-flash-lite-latest`, `gemini-pro-latest`, `openrouter/free`) seguidos de generaciones descendentes (`4.x` -> `3.8` -> `3.5` -> `gemma-4`). Una sonda universal (`max_tokens: 1` / `maxOutputTokens: 1`, concurrencia `3`, timeout **`20 s`**) verifica **todos** los modelos filtrados: los `200 OK` quedan como `✓ Gratis`; los que devuelven cuota `0` / `402` / `403` de facturación pasan a **Solo pago** por huella de clave; y los que exceden `20 s` (`Timeout 20s`), responden `429`, `400 Solo tools` o `5xx` se degradan al fondo con **`✕`** y salen de `Combo Auto` hasta refresco manual, saneando los errores (`sanitize_provider_error_text`). Si un combo apunta a un modelo retirado o de pago, la UI avisa en español y ofrece sustituirlo automáticamente.

#### Reglas de Cambio Automático (Failover) y `effective_tpm_cap`
1. **Pensando lento vs. Colgado y Keepalive SSE:**
   - `ttft_timeout` (**8–12 s**): si tras `200 OK` no llega el primer token, corta y rota.
   - `chunk_idle_timeout` (**15–20 s**): se reinicia con cada chunk (incluyendo tokens de `reasoning`), evitando falsos cortes en modelos pensantes mientras detecta streams TCP colgados. El proxy local emite además **pings keepalive SSE** mientras modelos razonadores procesan bloques `<think>` para evitar timeouts prematuros del cliente.
   - `request_timeout` (**90–180 s**): techo absoluto por turno.
2. **Clasificación estricta de errores HTTP (incluyendo `HTTP 499` y falsos `200 OK`):**
   - **Guarda `HTTP 499` (aborto del cliente):** Si el usuario o el cliente cancela el stream, se detiene el turno inmediatamente; **jamás** se clasifica como error transitorio ni dispara reintentos fantasma en la cadena de combos.
   - **Inspección de errores en `HTTP 200 OK`:** Antes de asumir éxito, el parser inspecciona payloads/eventos de error embebidos en respuestas `200 OK` (patrón observado en proxies de Antigravity/proveedores upstream) para activar failover correctamente.
   - **Rotación inmediata (si 0 tokens emitidos al usuario):** `429` (respetando `Retry-After` y `X-RateLimit-Reset` + backoff exponencial con jitter), `502`, `503`, `529` y fallos de red/TLS. **`429` jamás se clasifica como fallo de credencial OAuth** (no desactiva cuentas sanas).
   - **Error `400 Bad Request`:** Nunca rotar ciegamente; si indica exceso de contexto, dispara compactación CIR y reintenta; si es error de esquema, corrige/informa.
   - **Errores `401` / `402` / `403`:** Desactivar la clave/perfil específico y avisar al usuario (solo rotar si existe otra cuenta o proveedor distinto en el combo; el motor de combos siempre respeta circuitos abiertos por `401`/`invalid_grant`).
3. **Circuit Breaker y Cooldown por Cuenta (`max_trusted_cooldown`):**
   - Estado `Closed -> Open -> Half-Open` por `(provider_id, model_id, account_id)` (clave para OpenRouter `:free`, cuyo límite es global por cuenta, sin contaminar modelos hermanos).
   - Tras `allowed_fails = 2..3`, entra en `Open` por `cooldown_time` (`15–60 s` o hasta `X-RateLimit-Reset`), siempre acotado por un techo configurable **`max_trusted_cooldown`** (impide bloqueos de 7 días / 166 h por cabeceras de reset semanal). *Safety Valve:* si todos los candidatos están `Open`, prueba en `Half-Open` el de cooldown más corto o aplica `on_all_failed`.
4. **Capability, Context & TPM Guard (`effective_tpm_cap`):**
   - Cada proveedor declara `max_context_tokens` y **`effective_tpm_cap`** (ej. Groq Free = `8,000` TPM reales aunque su ventana nominal sea 128K).
   - El Guard exige `estimated_prompt_tokens <= min(max_context_tokens, effective_tpm_cap)` y coincidencia estricta de `supports_tools`, `supports_json_schema` y `supports_vision`. **Regla inviolable:** Si el turno usa herramientas/MCP, nunca hace downgrade silencioso a un modelo sin `tools`.

#### Recorte, Compactación Precomputada y Evicción Real de Memoria
1. **Saneamiento:** Elimina secuencias ANSI y líneas repetitivas de barras de progreso.
2. **Recorte *Head + Tail*:** Salidas > 150 líneas (~3,000 tokens) conservan primeras 40 y últimas 80 líneas; el log íntegro se guarda en `cache_dir/truncated_outputs/<id>.log` con puntero para lectura paginada.
3. **Compactación CIR al 80% con buffer mínimo y precomputación background:** Reserva un buffer libre mínimo de **`max(15%, 16k tokens)`** (adaptado al tamaño de ventana en modelos pequeños), **precomputa el resumen estructurado en segundo plano / ventana de inactividad** para hacer instantáneo el cambio de ventana y aplica **evicción real de `state.output` y adjuntos antiguos de RAM** (no solo un flag lógico) evitando fugas OOM en sesiones largas. Al cerrar o cancelar una sesión, todos los canales **`oneshot`** de permisos pendientes se cancelan explícitamente para eliminar tareas huérfanas.

### 2.4 Integración Multi-CLI Externa y Honestidad sobre Límites Reales

ARCcode detecta automáticamente en `PATH` y rutas comunes los CLIs instalados (**Claude Code** `claude`, **OpenCode CLI** `opencode`, **Codex CLI** `codex`, **Antigravity CLI / Agy Shell** `agy`, **Gemini CLI** `gemini`, **Cline CLI** `cline`, **Kimi Code CLI** `kimi`).
- **Aislamiento por módulo:** Cada CLI reside en `arccode-runtime/src/cli_adapters/<nombre>.rs` implementando `ExternalCliAdapter`.
- **Proxy local multi-protocolo (`axum 0.8.9` en `127.0.0.1`):** Expone rutas entrantes diferenciadas (`/v1/chat/completions`, `/v1/responses`, `/v1/messages`) con traductores hacia los combos de ARCcode para CLIs que aceptan `OPENAI_BASE_URL`/`ANTHROPIC_BASE_URL`. Los CLIs con autenticación propietaria cerrada (como **`agy`** con ADC/Google) no pasan por el proxy LLM y se ejecutan con su flujo nativo dentro del sandbox/worktree.

#### Arquitectura Interna de Orquestación Multi-CLI (Inspirada en Herdr + `claude-squad`)
Para supervisar y coordinar múltiples CLIs en paralelo con precisión real y `0% CPU` en reposo sin depender de `tmux` externo ni saturar con hooks (detalle completo en [`research/research-github-top10-and-multicli.md`](research/research-github-top10-and-multicli.md)):
1. **Motor Híbrido de Detección de 3 Fuentes (sin hooks por tool call):**
   - Siguiendo la lección verificada de Herdr (`claude_settings.rs`), ARCcode **evita instalar hooks shell por cada tool call** (`PreToolUse`/`PostToolUse`/`Stop`), limitando los hooks nativos únicamente a **`SessionStart`** (captura de identidad de sesión) y confiando el estado vivo a:
     - **(a) Manifiestos declarativos por región en JSON (`config_dir/agent-detection/<cli>.json`, `schema_version: 1`, 0 crate `toml` y 0 crate `regex`):** Evaluados en `arccode-core` mediante un **DSL declarativo en Rust puro (`std`, inmune a ReDoS)** con primitivos `prefix`, `contains`, `contains_all`, `char_range`, `min_repeat`, `column_zero` y `not` acotados a `bottom_non_empty_lines(N)`, `after_last_horizontal_rule`, `prompt_box_body`, `top_non_empty_lines(N)`, con soporte de overrides locales del usuario.
     - **(b) Secuencias OSC (`osc_title` OSC 0/2 y `osc_progress` OSC 9;4):** Parseadas sobre `alacritty_terminal 0.26.0` (incluyendo spinners Braille/lunares, `"Action Required"` y restauración de colores OSC 10/11/12).
     - **(c) Protocolo abierto *Self-Reporting* con `--seq` monotónico:** Reportes explícitos de estado (`report_agent --seq <N>`, `report_agent_session` con `resume_argv` validado ≤64 args / ≤8 KiB) que descartan eventos atrasados fuera de orden.
2. **Estabilidad y `0% CPU` en Reposo:**
   - **`PendingIdleConfirmation`:** Antes de transicionar `Working -> Idle/Done` sin señal explícita `visible_idle`, retiene `Working` y exige **3 re-chequeos cada `100 ms` (tope `700 ms`)**, eliminando falsos `Done` entre tool calls.
   - **`IdleScreenScanSkipInput` (`content_seq`):** Si el panel está estable en `Idle` y el contador `content_seq` del búfer VT no cambió, se omite el escaneo de pantalla (`0% CPU` en reposo).
   - **Diagnóstico `agent explain`:** Comando `/explain` o `arccode agent explain <id> --json` que expone la regla JSON, región y señal OSC exactas que clasificaron el estado.
3. **Ciclo de Vida Seguro y Anti-Anidamiento:**
   - **`AgentJobTracker (pid, start_token)`:** Distingue suspensión `Ctrl+Z` (`Background`) de salida real o reciclaje de PID del SO.
   - **Guarda `ARCCODE_ENV=1`:** Exportada junto a `ARCCODE_PANE_ID` en todo PTY para bloquear el auto-lanzamiento recursivo de `tmux` en dotfiles del usuario.
4. **Inyección de Subtareas e Intervención Humana Segura:**
   - **Guarda `agent_blocked`:** Si un CLI está en estado `Blocked`, `agent prompt` rechaza la inyección para no sobrescribir diálogos `[y/N]` por accidente.
   - **Pausa de `100 ms` antes de `Enter`:** Al enviar prompts multilínea al PTY interactivo, espera `100 ms` entre el texto y `Enter` para evitar envíos partidos.
   - **Diffs lazy en 2 niveles:** Cálculo ligero tipo `numstat` para tarjetas de agentes y diff hunk-por-hunk (`gix 0.70.0`) únicamente al enfocar el panel del agente.
   - **Attach / Takeover humano:** El usuario puede tomar foco de escritura directo en el PTY bloqueado y salir con `Shift+Esc`.

#### Matriz de Honestidad: Motor Propio de ARCcode vs. CLIs Externos

| Capacidad | Motor Propio de ARCcode | CLIs Externos (`claude`, `codex`, `agy`, `gemini`, `cline`, `kimi`, `opencode`) | Cómo lo maneja y comunica ARCcode |
| :--- | :--- | :--- | :--- |
| **Cambio automático de modelo mid-turn** | **Sí (100%)** vía CIR + atomicidad SSE. | **No soportado nativamente** por ningún CLI (tokenizadores y esquemas internos incompatibles). | ARCcode permite cambio **entre turnos** (reanudando/reiniciando sesión) o mediante el proxy `axum` en CLIs compatibles con `BASE_URL`. La UI deshabilita "Relevo mid-turn" en agentes CLI con explicación transparente. |
| **Medición exacta de contexto y cuota** | **Exacta** (`usage`, headers, `/api/v1/key`, `/api/v1/generation` tras 500–1500 ms) o **Estimada** (`tiktoken-rs` + EMA). | **Parcial u opaca** (solo si el CLI emite JSON con tokens o `agy usage`; las cuotas 5h/semanales de `agy` difieren entre IDE/CLI). | La UI muestra **`Gestionado por CLI`** o **`Estimado`** en vez de inventar porcentajes exactos. |
| **Aprobación paso a paso y estado `Blocked`** | **Sí (100%)** en la Cola de Aprobaciones. | **Parcial:** depende de flags/hooks nativos del CLI (`--permission-mode`, `--approval-mode`, `--allowedTools`). | En CLIs con modo JSON/hooks se detecta `Blocked` mediante eventos estructurados; en modo PTY interactivo mediante detección de prompt + sandbox/worktree, informando qué nivel de permiso nativo está activo. |
| **Pausar y "Corregir en vivo"** | **Sí (100%)** en pausa real entre pasos de herramienta. | **En CLIs headless** (`claude -p`, `codex exec`, `gemini -p`, `opencode run`) no aceptan stdin en vivo ni `SIGSTOP` seguro (rompe conexiones HTTP). | En CLIs headless, "Pausar/Corregir en vivo" **cancela el turno actual y reanuda la sesión con la corrección** (`--resume` / nuevo turno), informado claramente en la tarjeta del agente. |
| **Aislamiento de archivos y reversión por agente** | **Sí (100%)** vía Git Worktree (o shadow git externo si no hay `.git`). | **Sí (100%)** porque ARCcode confina cada CLI a su propio worktree o shadow git externo. | Diffs (`gix`) y "Revertir solo este agente" funcionan de forma idéntica en ambos casos. |

### 2.5 Entrada por Micrófono (Voz a Texto) Ligera y Privada

- **Privacidad absoluta:** El stream de `cpal` **no existe** hasta que el usuario pulsa el botón o atajo de voz. Cero escucha pasiva (*no wake-word*), cero envío de audio a servidores externos, 100% procesamiento local. Audio temporal exclusivamente vía `stdin` de `whisper-cli` o en `cache_dir/voice_tmp/` borrado inmediatamente al terminar (jamás toca la carpeta del proyecto).
- **Distribución ligera bajo demanda ($0 USD):** Para mantener el binario base de ARCcode ligero (~10–20 MB), la primera vez que el usuario activa voz se muestra un diálogo de consentimiento con progreso y verificación **SHA-256** que descarga:
  1. El binario `whisper-cli` precompilado desde releases verificados de `whisper.cpp` hacia `data_local_dir/voice_bin/` (o reutiliza un `whisper-cli` ya presente en `PATH`).
  2. El modelo por defecto **`ggml-small-q5_0.bin`** (~190 MB) desde Hugging Face ($0 USD) hacia `data_local_dir/voice_models/` (y opcionalmente **`ggml-large-v3-turbo-q8_0.bin`**, ~880 MB, para equipos ≥ 16 GB RAM).
- **Pipeline DSP en Rust puro (`arccode-voice`, 0 crates extra):**
  1. **Captura y detección de permisos bloqueados:** `cpal = "0.18.2"` abre el micrófono en su formato nativo (44.1/48 kHz, mono o estéreo). Si se detecta **audio plano (`RMS == 0` durante > 1 s)**, ARCcode alerta de permiso de micrófono bloqueado y muestra un botón directo a `ms-settings:privacy-microphone` (Windows) o `x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone` (macOS).
  2. **Adaptación de entrada:** Mezcla multi-canal -> mono y remuestreo lineal/cúbico ligero de tasa nativa (ej. 44.1 kHz) a **48,000 Hz** (exigido por `nnnoiseless`).
  3. **Voces suaves (AGC):** Normalización/ganancia automática suave en `f32` (objetivo `-16 dBFS`, tope `0.85` sin clipping) + deslizador manual de sensibilidad.
  4. **Ruido ambiente y VAD sin cortes:** `nnnoiseless = "0.5.2"` procesa frames exactos de 480 muestras (10 ms a 48 kHz), suprime ruido de ventiladores/teclado y usa su probabilidad **VAD nativa** con **ring-buffer pre-roll de 200 ms y hangover de 300 ms** para no amputar consonantes iniciales ni pausas naturales.
  5. **Decimación 3:1 y WAV en `std`:** Filtro pasa-bajos anti-aliasing + decimador exacto **3:1 (48 kHz -> 16 kHz)** y generación de **cabecera WAV RIFF de 44 bytes en `std`** (cero crates extra).
  6. **Transcripción y liberación de RAM:** Ejecución de `whisper-cli` con *initial prompt* técnico configurable (`commit`, `merge`, `trait`, `async`, `Cargo.toml`, `endpoint`, `worktree`) en modo **Mixto ES/EN**. Latencia realista en frío en CPU normal: **2–5 s**. En preset **Eco**, el subproceso cierra al instante (**0 MB residuales**); en **Equilibrado/Intensivo**, puede mantener un **TTL opcional de 30 s** para dictados encadenados antes de cerrarse devolviendo el 100% de la RAM.
- **Controles de usuario:** Selector de dispositivo, sensibilidad/nivel en vivo, interruptor de denoise, modo **Pulsar para hablar (PTT)** o **Alternar (Toggle)**, selector de idioma (`Español`, `Inglés`, `Mixto ES/EN` default) y modo de entrega (**Revisar en caja [default]** o **Enviar directo**).

### 2.6 Aislamiento (Sandbox), Terminal, Checkpoints y Seguridad

- **Sandbox opcional por proyecto (activable al crear/abrir):**
  - **Windows:** **Default compatible** = Job Objects (`KILL_ON_JOB_CLOSE` + cuotas RAM/CPU) + **`CREATE_NO_WINDOW` obligatorio en todo `Command` de subprocesos** (evitando parpadeos de consolas negras de `git.exe`/CLIs) + **Restricted Token** + ACL dedicada al worktree + Env Scrubbing + Proxy localhost (implementado con `windows-sys 0.101.0`). **AppContainer** se ofrece como **perfil estricto opcional** (con advertencia explícita sobre compatibilidad de toolchains locales y loopback), junto a WSL2 opcional.
  - **macOS:** Seatbelt (`sandbox-exec -f profile.sb`) heredado por todos los subprocesos (`EPERM` en `~/.ssh`, `~/.aws` y perfiles de navegador); soporte opcional para Apple Containerization Framework en macOS Tahoe+ Apple Silicon.
  - **Linux:** `bwrap` (mount/user namespaces sin root exponiendo solo el worktree) + Landlock LSM vía `libc 0.2.191` (+ `seccomp-bpf` opcional).
- **Compatibilidad Sandbox + CLIs externos sin romper OAuth ni exponer secretos:**
  1. Nunca se monta `$HOME` completo; solo el worktree del proyecto (RW) y los binarios/runtimes requeridos (RO).
  2. *Env Scrubbing* antes de `spawn`: se eliminan variables sensibles del host.
  3. **Proxy local multi-protocolo (`axum 0.8.9` en `127.0.0.1`)** para proveedores de ARCcode y CLIs compatibles con `BASE_URL`: el host inyecta API keys; el proceso aislado jamás ve las claves reales.
  4. **Sesiones OAuth de CLIs externos (`claude`, `codex`, `agy`, `gemini`):** Se monta en **RW acotado exclusivamente** el archivo o subdirectorio de sesión del CLI seleccionado para permitir la renovación automática (*OAuth token refresh*) sin errores `EROFS`/`EPERM`, bloqueando estrictamente el resto de `$HOME`, `~/.ssh` y `~/.aws`.
- **Modos de Trabajo (`Build` / `Plan`) y Modos de Terminal por agente:**
  - **Modo `Build` vs. Modo `Plan` (`Mod+Shift+B`):** En **`Plan`** (solo lectura), las herramientas de edición/escritura quedan denegadas por defecto y cualquier comando shell pide confirmación explícita; en **`Build`**, el agente opera según el modo de terminal elegido.
  - **Modo Seguro (default):** Permite lecturas seguras configurables y envía comandos riesgosos, instalaciones o escrituras sensibles a la Cola de Aprobaciones (cancelando cualquier canal `oneshot` pendiente si se cierra la sesión).
  - **Modo Turbo:** Ejecución continua con **guardrails inviolables**: confinamiento al worktree/sandbox, bloqueo de borrado fuera del proyecto, límite de comandos por minuto, **Shadow Checkpoint automático obligatorio** antes de acciones grandes y **Parada de Emergencia** siempre disponible.
- **Checkpoints automáticos, `Undo`/`Redo` sincronizado y Parada de Emergencia (`Mod+Shift+Backspace`):**
  - Antes de refactors masivos, turnos destructivos o ráfagas en Modo Turbo, se crea un **Shadow Checkpoint** (ref oculta en `.git` o en el repositorio *shadow git* externo si el proyecto no usa Git). Los comandos **`/undo`** y **`/redo`** revierten o rehacen de forma atómica **conversación CIR + snapshot de archivos** (con **guarda `tooBroad`** que bloquea `/`, `$HOME` y `data_dir` para proteger repositorios de *dotfiles*).
  - **Protocolo de Parada de Emergencia:** (1) Cancela todos los streams HTTP, colas de turno y canales `oneshot` de permisos pendientes; (2) Termina el árbol completo de procesos (`Job Object` vía `windows-sys` en Win; `SIGTERM` a PGID -> 2 s -> `SIGKILL` vía `libc` en Unix); (3) Cierra transacciones SQLite WAL y libera leases de puertos y mutex de lockfiles; (4) **Conserva intactos los borradores escritos/dictados** y muestra banner con 2 opciones claras: **"Inspeccionar cambios"** o **"Revertir al último checkpoint"**.
- **Secretos protegidos:** Claves guardadas solo en `keyring 4.2.0` (nunca en JSON plano ni en el proyecto). Un **Secret Redactor** en `arccode-runtime` (activo desde Fase 1) enmascara cualquier secreto conocido antes de escribir logs o devolver salidas al LLM.

### 2.7 Mediador de Trabajo en Paralelo, Almacenamiento y Recuperación

#### Mediador de Concurrencia (`arccode-runtime::mediator` — 6 Vectores Coordinados)
1. **Edición de archivos:** Cada agente paralelo opera en su propio **Git Worktree** externo (`git worktree add` con ramas slugificadas y comprobación de `.git` en limpieza). **Proyectos sin `.git`:** ARCcode inicializa un **repositorio shadow git externo en `data_local_dir/checkpoints/<project_hash>/`** (jamás dentro de la carpeta del usuario), protegido por la **guarda `tooBroad`** (bloquea `/`, `$HOME` y `data_local_dir`), garantizando que `gix 0.70.0`, los **diffs lazy en 2 niveles (`numstat` en tarjetas / hunk completo al enfocar)**, `/undo`/`/redo` y la reversión por agente funcionen de forma idéntica incluso en carpetas sin Git.
2. **Operaciones Git (`index.lock`):** Cada worktree tiene su propio `index`; prohibido ejecutar dos procesos Git simultáneos en el mismo worktree; todas las integraciones hacia la rama principal pasan por una **cola serializada del mediador**.
3. **Comandos pesados e instalación de paquetes:** Mutex por lockfile/gestor (`Cargo.lock`, `package-lock.json`, `pnpm-lock.yaml`, `uv.lock`) ejecutado **dentro de cada worktree** mientras se coordinan caches/stores compartidos (`target/`, `pnpm` store) para impedir corrupción o `SQLITE_BUSY`.
4. **Puertos locales (`EADDRINUSE`):** Tabla `port_leases` en SQLite que asigna puertos efímeros (`PORT=0`) o rangos dedicados por agente e inyecta `PORT`, liberando el registro al terminar el proceso o en crash/Parada de Emergencia.
5. **Límites de comandos y recursos:** Semáforo global gobernado por el Preset de Consumo (Eco/Equilibrado/Intensivo) + Sandbox.
6. **Cambios externos del usuario:** `notify = "9.0.0"` con **debounce de 500–1000 ms** + firma rápida **`FNV-1a 64-bit (std) + tamaño + mtime`**. Si el usuario edita un archivo fuera de ARCcode, el mediador **bloquea también la cola de integración (`GIT_Q`) sobre esa ruta**, pausa el agente afectado y ofrece *Aceptar cambio del usuario / Ver diff / Fusionar* sin sobrescribir jamás al usuario.

#### Almacenamiento Fuera del Proyecto y Limpieza de Disco
ARCcode **nunca crea ni modifica archivos propios dentro de la carpeta del proyecto ni en su Git visible**. Todo vive en rutas estándar del SO (`directories 6.0.0`):
- `config_dir/`: `settings.json`, `combos.json`, `keybindings.json`, `mcps.json`, `themes/*.json`.
- `data_local_dir/`: `arccode.db` (SQLite WAL + FTS5), `worktrees/<project_hash>/<agent_id>/`, `checkpoints/<project_hash>/` (incluye shadow git para proyectos sin `.git`), `skills/`, `voice_bin/` (binario `whisper-cli`), `voice_models/` (modelos `.bin`).
- `cache_dir/`: `logs/` (redactados), `truncated_outputs/`, `voice_tmp/` (borrado inmediato).
- **Retención y limpieza:** Cuota máxima configurable (default **2 GB**), purga automática de worktrees cerrados, rotación de logs > 7 días, últimos 20 checkpoints por proyecto y botón de limpieza con desglose de disco.

#### Recuperación ante Fallos (Crash, Bloqueo y Corte de Red)
- **Borradores a salvo:** Autosave en SQLite cada 2 s y al cambiar de hilo/proyecto.
- **Crash recovery:** Al reiniciar tras un cierre brusco, lee el diario WAL, libera leases de puertos y mutex huérfanos, restaura borradores y ofrece *Reanudar / Revisar pendientes / Limpiar worktrees huérfanos*.
- **Corte de internet:** Pausa limpia con reintento exponencial al volver la red u oferta instantánea de continuar con **Ollama local** si está configurado.

### 2.8 Memoria Persistente, MCPs y Regla Estricta de Skills

- **Memoria persistente con *Progressive Disclosure* en 3 capas (estilo Engram sobre SQLite FTS5):** Dos ámbitos en SQLite (`Global` y `Por Proyecto`) con `topic_key` tipo *upsert* e higiene temporal (`active` vs `needs_review`), editable/borrable por el usuario y acotada a un presupuesto estricto (default ≤ 800 tokens inyectados). En lugar de volcar todo el historial al prompt, el agente recupera contexto en 3 pasos: **`mem_search`** (~100 tokens/ítem: ID + título + snippet) -> **`mem_timeline`** (contexto cronológico acotado) -> **`mem_get_observation`** (detalle completo bajo demanda).
- **Presupuesto techo de personalización (`20,000` tokens máximo):** Inspirado en Antigravity (`agy`), todas las skills activas en el proyecto, definiciones MCP cargadas, reglas y workflows comparten un **techo verificable de 20,000 tokens** (contabilizado con `tiktoken-rs 0.12.1`) con aviso preventivo antes de degradar free tiers.
- **MCPs (`rmcp 3.15.0`) + Deferred Tool Search obligatorio:** El prompt base recibe solo un índice mínimo (**`< 2,000` tokens**) y resuelve esquemas completos bajo demanda, eliminando el *context bloat* de 50K–150K tokens.
  - **Set mínimo preconfigurado por defecto (3 piezas ligeras, $0 USD, sin API keys obligatorias):**
    1. **Workspace / Coding Tools nativas:** Lectura paginada, parches multi-archivo y búsqueda acotada al proyecto.
    2. **Context7:** Documentación actualizada de librerías bajo demanda (< 200 tokens iniciales).
    3. **`Fetch` local ligero ($0 USD, sin API key):** Lectura web limpia en Markdown (~1.2K tokens). **`Exa`** queda disponible como alternativa **opcional BYOK** si el usuario añade su propia clave.
  - **Regla Git/GitHub:** Si `gh` CLI está autenticado, se omite el MCP de GitHub para ahorrar miles de tokens.
  - **Navegación web ligera (activable bajo demanda):** `agent-browser` (Vercel Labs, Rust+CDP, < 50 ms, snapshots `@e1`/`@e2`) por defecto; `@playwright/cli` para multi-navegador/tests; `Lightpanda` para crawling ultra-ligero; `chrome-devtools-mcp` solo bajo demanda para depuración frontend avanzada.
- **Skills del sistema vs. Repositorio de Skills del usuario:**
  - **Skills del sistema (base):** Conjunto mínimo embebido desde Fase 2b (protocolos `/grill-me`, `/swarm`, uso seguro de herramientas y sandbox).
  - **Repositorio de Skills del usuario — REGLA ESTRICTA DE CERO CONTAMINACIÓN:** Instaladas y gestionadas en `data_local_dir/skills/`. **Ninguna skill instalada entra al contexto del chat ni consume tokens** salvo que: (1) el usuario la active explícitamente en ese proyecto, (2) la invoque directamente con `/skill <nombre>`, o (3) la instale explícitamente en el perfil activo de ese proyecto.

---

## 3. Fase 3: Diseño de Interfaz y Experiencia de Usuario (UI/UX)

Molde base: **Gentle UI (`gentle-shell-gpui`)** (*Zero-Chrome*, contraste tonal, bordes 1px) + supervisión multi-agente estilo **Herdr**.

### 3.1 Apariencias, Idioma y Distribución Personalizable
- **Temas JSON (`themes/<id>.json`, `schema_version: 1`) + *Ink Nudge* WCAG AA:** Tres bloques (`ui`, `ansi` 0–15, `syntax`). Incluidos: Oscuro Zero-Chrome (default), **`OLED Black`** (`#000000` / modo `solid`), Claro Editorial y Alto Contraste; auto-contraste automático ***Ink Nudge*** en `arccode-core` (`INK_COVERAGE = 0.92`, verificando contraste **WCAG AA 4.5:1 texto / 3:1 UI** para que ningún tema de usuario quede ilegible); tamaño de fuente (11–20 px), densidad (`Compacta` / `Amplia-Comfort`) y soporte para crear/editar/importar temas sin recompilar.
- **Paneles reacomodables (`iced::widget::pane_grid`), pestañas *lazy* y Generative UI nativa:** Sidebar de proyectos (izquierda o superior), diffs/aprobaciones y terminal plegables, redimensionables y reubicables con persistencia por workspace. Las pestañas inactivas se mantienen como **`TabState::Unbuilt`** hasta activarse para conservar el arranque instantáneo. En Fases 3–4 se añaden superficies básicas de **Generative UI 100% nativas con widgets nativos de `iced` + `iced::widget::canvas`** (`features = ["canvas", "wgpu", "tiny-skia"]`: tablas, checklists, formularios y diagramas, **sin `wry`/WebView ni `svg`/`resvg`**).
- **Idioma (i18n):** Español e Inglés completos desde MVP con cambio en caliente.

### 3.2 Control Total por Teclado, Micrófono y Modos de Uso
- **3 Perfiles de Atajos:**
  1. **`Estándar Editor` (default):** Controles habituales de programación (`Mod+Shift+P`, `Mod+K`, `Mod+B`, `Mod+N`, `Mod+W`, `Mod+L`, `Mod+P`, `Mod+F`, `Mod+J`, `Mod+1..9`, `Mod+,`) + `F1` ayuda y `F11` pantalla completa.
  2. **`Directo F1–F12`:** Mantiene los controles de editor y suma acceso de una tecla en `F1–F9` y `F12` (con supresión de *auto-repeat* en `F6` PTT y aviso claro de `Fn` en laptops).
  3. **`Personalizado`:** Edición interactiva tecla por tecla, botón "Restablecer perfil" y guía rápida (`F1` / `Mod+Shift+H`).
- **Prevención estricta de colisiones (5 Zonas Activas y precedencia):**
  1. `ApprovalQueue` / Modales activos (incluye input modal de "Corregir en vivo")
  2. `EmbeddedTerminal` (PTY activo — pass-through estricto)
  3. `ChatInput` (cuadro de redacción)
  4. `MultiAgentView` (sala de control multi-agente)
  5. `Global`
- **Frontera segura de `EmbeddedTerminal`:** Pass-through total de `Ctrl+C/D/Z/R/K/A/E/J`, `Ctrl+Space`, `Esc`, `Tab`, `F1–F10`. Escape principal, único y visible: **`Shift+Esc`** con píldora fija en la cabecera del PTY (*"Foco en PTY: teclas van al CLI · `Shift+Esc` para salir"*). En Perfil `Directo F1–F12`, la píldora añade *"F1–F12 van al CLI"*. La Parada de Emergencia (**`Mod+Shift+Backspace`**) permanece siempre en la allowlist.
- **Leader Key sin choques con SO/IME/PTY:** **`Mod+E`** seguido de `h/j/k/l` (foco), `s/v` (split), `z` (zoom), `w` (cerrar panel) — elimina `Ctrl+Space` que chocaba con macOS Input Source, Linux IBus/Fcitx y `NUL`/`tmux` en PTY.
- **Modos de uso y comandos `/`:** Alternancia entre **Modo Limpio** y **Modo Completo** (`Mod+Shift+L` / `F12`), alternancia **Modo `Build` <-> Modo `Plan`** (`Mod+Shift+B`), comandos `/grill-me`, `/swarm`, `/skill`, `/model`, `/combo`, `/diff`, `/checkpoint`, **`/undo`**, **`/redo`**, `/explain`, `/compact`, `/clear`, `/help`.

### 3.3 Dos Niveles de Vista, Hilos e Intervención en Vivo
1. **Vista Limpia:** Conversación centrada, bloques de código/diffs limpios y barra de entrada minimalista.
2. **Vista Multi-Agente / Orquestación (Herdr):** Cuadrícula en vivo mostrando Orquestador y sub-agentes/CLIs con estado (`Working`, `Blocked`, `Idle/Done`, `Error`), modelo/CLI, worktree y actividad.
3. **Intervención en vivo por agente:** Pausar/Reanudar, **Corregir en vivo** (abre campo modal cediendo foco a input para escribir o dictar sin disparar atajos de una letra; en CLIs headless cancela el turno activo y reanuda sesión con la corrección) o Cancelar un agente individual sin detener al resto.
4. **Hilos por proyecto:** Múltiples conversaciones independientes (`Mod+N`, cerrar/archivar con `Mod+W`, cambiar con `Ctrl+Tab`), búsqueda FTS5 (`Mod+F`) y archivo limpio.

### 3.4 Jerarquía Estricta de la Barra de Chat (Sin Saturación)

| Nivel de visibilidad | Controles exactos | Regla de diseño |
| :--- | :--- | :--- |
| **Siempre visibles (máx. 4)** | 1) Cuadro de entrada multilínea · 2) Botón de Micrófono con estado directo · 3) Selector compacto de Modelo / Combo / Orquestador (buscador instantáneo, alias y favoritos) · 4) Botón Enviar / Detener | Una sola franja limpia en Modo Limpio y Completo. |
| **Contextuales (solo cuando ocurren)** | • Píldora de estado de voz (`Escuchando` + nivel / `Transcribiendo...` / `Permiso denegado`)<br>• Aviso de relevo automático de combo (*"Relevo automático: Cerebras 429 -> Gemini Flash"*)<br>• Insignia de aprobaciones pendientes (`2 esperando permiso`)<br>• Alerta de edición externa del usuario en disco | Desaparecen automáticamente al resolverse. |
| **En desplegables / Engranaje** | • Popover de **Skills** (`/skill` o `Mod+Shift+K`)<br>• Selector Modo Seguro / Modo Turbo y Sandbox del proyecto<br>• **Botón de Engranaje** reservado a: Ajustes, Apariencias, Micrófono/Voz, Presets de consumo y Editor de Atajos | Cero botones secundarios permanentes junto al texto. |

### 3.5 Multitarea de Proyectos, Avisos Agrupados y Cola de Aprobaciones
- **Multitarea de proyectos:** Barra lateral (o superior) con **Roll-up visual** por prioridad: `Bloqueado/Esperando respuesta` (ámbar) > `Error` (rojo) > `Trabajando` (azul) > `Completado` (verde).
- **Notificaciones agrupadas (`notify-rust 4.19.0`):** Si varios agentes piden permiso en una ventana de 3 s, se envía un único aviso agrupado (*"3 agentes esperan confirmación en 2 proyectos"*). En Windows son informativas / click-to-focus; silenciables por proyecto.
- **Cola de Aprobaciones:** Lista FIFO priorizada por proyecto activo, operable con teclado y ratón, con **guarda anti-error de 250 ms tanto al aprobar como al rechazar** al cambiar de ítem y bloqueo automático de atajos de una tecla mientras haya foco en cualquier filtro o campo de motivo.

### 3.6 Visibilidad de Contexto, Cuotas y Reversión por Agente
- **Barra de contexto y cuota honesta:** Distingue explícitamente **`Exacto`** (`usage`, headers, `/api/v1/key`; en OpenRouter `/api/v1/generation` consolida el dato exacto tras ~500–1500 ms del fin del stream mostrando mientras tanto un estado provisional), **`Estimado`** (`tiktoken-rs 0.12.1` + EMA) y **`Gestionado por CLI`** (CLIs externos opacos). Alerta al 75% (amarillo) y 90% (rojo + `/compact`).
- **Control de cambios por agente:** Panel de Diffs (`Mod+Shift+D`, `gix 0.70.0`) agrupado por agente/worktree (o shadow git externo si no hay `.git`) con acción **"Deshacer solo cambios de este agente"** sin afectar a otros agentes ni al usuario.

### 3.7 Primer Inicio y Portabilidad
- **Primer inicio (< 60 s, saltable):** Detecta `git`, Ollama, CLIs instalados y micrófonos; elige idioma (ES/EN), tema, modo (Limpio/Completo), preset de consumo y perfil de atajos; conecta 1 proveedor Tier 1 o CLI detectado.
- **Portabilidad (`arccode-backup.json`, `schema_version: 1`):** Exporta/importa combos, favoritos, atajos, temas, MCPs y manifiesto de skills **excluyendo siempre secretos/API keys** (muestra checklist de claves a reintroducir en el llavero del SO).

---

## 4. Fase 4: Plan por Fases, Tabla Maestra de Atajos, Diagramas y Gobierno Git

### 4.1 Plan de Desarrollo por Fases (Dependencias, Extensiones y Comprobaciones)

| Fase / Versión | Alcance concreto | Depende de | Espacios listos para crecer | Comprobaciones prácticas de cierre (DoD) |
| :--- | :--- | :--- | :--- | :--- |
| **Fase 0: Cimientos (`v0.0.0-foundation`)** | Workspace Rust (**MSRV `1.91+`** en `rust-toolchain.toml`), esqueletos de los 5 crates, CI multi-SO (Win/macOS/Linux) con check `cargo tree -e normal -p arccode-core`, `AGENTS.md`, `STATUS.md`, `DECISIONS.md`, esquema `schema_version: 1`. | Ninguna | Fronteras estrictas entre crates y traits base (`ProviderAdapter`, `ExternalCliAdapter`, `ThemePack`, `InputTrigger`). | `cargo check` y tests pasan en Win/macOS/Linux; `arccode-core` verifica 0 deps de UI/I/O y MSRV `1.91+`. |
| **Fase 1: MVP Usable (`v0.1`)** | `arccode-core` (`CommandRegistry`, CIR, modos **`Build`/`Plan`** `Mod+Shift+B`, router/combos normales, circuit breaker + **`max_trusted_cooldown`**, guarda **`HTTP 499`**, inspección errores en `HTTP 200`, `effective_tpm_cap`, **`session-profile-freeze`**, parsers/filtros/auto-curación **`ADR-012`**, validador atajos, *Ink Nudge* WCAG AA); `arccode-runtime` (proceso único `mpsc`, **Google AI Studio + OpenRouter + Cerebras + Ollama** con descubrimiento dinámico en vivo + fallback caché SQLite + alias `*-latest`/`openrouter/free`, `reqwest` `rustls-tls` + parser SSE con pings keepalive `<think>` y `session_id` sticky, recorte + compactación precomputada `max(15%, 16k)` con evicción real, **`CREATE_NO_WINDOW`** Windows, **`keyring 4.2.0` + Secret Redactor**, aprobación con guarda 250 ms + cancelación `oneshot` huérfanos, Parada de Emergencia base, visor ANSI); `arccode-storage` (`rusqlite` `bundled`, caché de modelos + overrides `PaidOnly`, memoria FTS5 en 3 capas estilo Engram, rutas externas); `arccode-ui` (`iced 0.14.0` + IME + **`TabState::Unbuilt`**, vista limpia, selector proveedor->modelo filtrado + refresco/sustitución, *OLED Black*/claro/oscuro + *Ink Nudge*, i18n ES/EN, contexto Exacto/Estimado). | Fase 0 | `ProviderAdapter`, `ThemePack`, `CommandRegistry` y contrato `UiEvent`/`CommandInvocation` desacoplado. | • RAM reposo `< 40 MB` (`TabState::Unbuilt`), 1 proyecto `< 120 MB`, 0% GPU minimizada; 0 flashes consola Windows (`CREATE_NO_WINDOW`).<br>• **0 archivos en carpeta del proyecto** y **0 secretos en texto plano**.<br>• Descubrimiento dinámico `/models` + `/api/tags`, filtrado chat/gratis por defecto, auto-curación `PaidOnly` ante `limit: 0`/`402`/`403` y fallback SQLite offline verificados.<br>• Failover `429`/TTFT/falso `200`, guarda `HTTP 499`, `max_trusted_cooldown`, evicción real de payloads y modo `Plan` solo lectura validados.<br>• *Ink Nudge* AA y flujo 100% teclado verificados. |
| **Fase 2a: Terminal PTY, Mediador, Sandbox y 2 CLIs Piloto (`v0.2a`)** | **Terminal PTY interactiva completa** (`portable-pty` + `alacritty_terminal` widget `iced` + IME + escape `Shift+Esc` + guarda **`ARCCODE_ENV=1`**); **Proxy local multi-protocolo (`axum 0.8.9`)**; **Mediador completo de 6 recursos** (Git Worktrees, shadow git externo con **guarda `tooBroad`**, **`/undo`/`/redo` sincronizado CIR + Shadow Git**, cola `index.lock`, mutex lockfiles, `port_leases`, `notify 9.0.0`+FNV-1a cambios externos); **Sandbox multi-SO** (`windows-sys` Job Objects+`CREATE_NO_WINDOW`+Restricted Token / Seatbelt / `bwrap`+Landlock vía `libc`) + Modo Turbo + Checkpoints + Parada Completa; **Diffs lazy en 2 niveles (`numstat` / hunk `gix 0.70.0`)** y reversión por agente; base del **motor híbrido Multi-CLI Herdr** (manifiestos JSON por región + OSC + `SessionStart` únicamente + **`PendingIdleConfirmation`** 3×100 ms/700 ms + **`IdleScreenScanSkipInput`** + **`AgentJobTracker`**) y **2 CLIs piloto (`claude`, `opencode`)**. | Fase 1 | `ExternalCliAdapter` + manifiestos JSON extensibles y capa `src/platform/` aislada por SO. | • 2–3 tareas editando en paralelo sin corrupción, `index.lock` ni `EADDRINUSE`, incluyendo prueba de **mutex en `Cargo.lock`/`package-lock` en paralelo**.<br>• Edición externa `< 1.5 s` jamás pisada; `/undo`/`/redo` y guarda **`tooBroad`** (dotfiles) + reversión 1 agente validados (con y sin `.git`).<br>• CLI externo autenticado vía proxy/OAuth acotado sin acceso a `~/.ssh`/`~/.aws` en 3 SOs; `PendingIdleConfirmation` evita falsos `Done` y `IdleScreenScanSkipInput` da 0% CPU en reposo.<br>• `Mod+Shift+Backspace` mata árbol incluso en PTY. |
| **Fase 2b: Multi-Agente Herdr, Orquestación y Resto de CLIs (`v0.2b`)** | **Vista Multi-Agente estilo Herdr** (tarjetas con `numstat` lazy) + Roll-up jerárquico + intervención en vivo (attach/takeover PTY, guarda **`agent_blocked`**, pausa **100 ms pre-`Enter`**, modal motor propio y cancelación+reanudación CLIs headless); **protocolo abierto *Self-Reporting* (`--seq` monotónico)** + diagnóstico **`agent explain`**; **Cola de Aprobaciones FIFO multi-agente completa** (guarda 250 ms aprobar/rechazar); **Combos de Orquestación** con alertas preventivas de cuotas bajas; **Skills del sistema embebidas** (`/grill-me` y `/swarm`); resto de adaptadores CLI + manifiestos JSON (**`codex`, `agy`, `gemini`, `cline`, `kimi`**). | Fase 2a | Catálogo de roles de orquestación, manifiestos JSON locales y protocolos base extensibles. | • Flujo `/grill-me` -> `/swarm` con Orquestador + 3 trabajadores (mix Motor ARCcode + CLI externo) gestionado desde Cola FIFO sin bloqueos.<br>• `agent prompt` rechaza inyección si `Blocked`; pausa 100 ms evita envíos partidos; `agent explain` audita reglas JSON/OSC.<br>• Honestidad UI (`Gestionado por CLI`, sin relevo mid-turn en CLIs, advertencia Groq 8K TPM / OpenRouter 50 RPD). |
| **Fase 3: MCPs, Skills Estrictas, Voz Lazy y Multitarea (`v0.3`)** | `rmcp 3.15.0` con **Deferred Tool Search** + 3 MCPs por defecto (Workspace, Context7, **`Fetch` local $0 USD**; `Exa` opcional BYOK) + `agent-browser` bajo demanda; **Repositorio de Skills del usuario** (cero contaminación) + **presupuesto techo de 20,000 tokens de personalización**; **Generative UI nativa básica en `iced`** (tablas/checklists/diagramas sin WebView); feature **`voice`** (`cpal` + DSP Rust puro + `nnnoiseless` VAD + WAV `std` + `whisper-cli` SHA-256 `0 MB` residual); multitarea multi-proyecto con hibernación y avisos agrupados (`notify-rust`). | Fase 2b | Catálogo de skills/MCPs extensible; motor STT intercambiable tras `arccode-voice`. | • Tokens base de 3 MCPs **`< 2,000` tokens**; techo total personalización ≤ 20,000 tokens.<br>• Instalar 20 skills sin activarlas añade **0 tokens**.<br>• Descarga SHA-256 de `whisper-cli` + modelo, permiso denegado (`RMS == 0`), *Spanglish técnico* y **0 MB RAM residual**.<br>• 3 proyectos (2 hibernados) `< 220 MB RAM`; 3 permisos simultáneos = 1 aviso agrupado. |
| **Fase 4: Personalización Total, Teclado Avanzado y Portabilidad (`v0.4`)** | 3 perfiles de atajos (`Estándar Editor`, `Directo F1–F12`, `Personalizado`, incluyendo `Mod+Shift+B` y `/undo`/`/redo`) con editor interactivo y detector de conflictos SO/`AltGr`/`Fn`/IME; temas JSON importables, editor visual con validación **WCAG AA *Ink Nudge*** + `OLED Black` y refinamiento de Generative UI nativa `iced`; `pane_grid` personalizable persistido; asistente de primer inicio; exportación/importación portátil sin secretos; limpieza automática de disco y retención. | Fase 3 | `InputTrigger` listo para macros y botones rápidos; `ThemePack` comunitario. | • Validación completa de la Tabla Maestra de Atajos en Win/macOS/Linux (`AltGr`, PTY, `Mod+Shift+B`).<br>• **Cambio completo de tema JSON sin recompilar** con *Ink Nudge* AA y **restauración exacta del layout `pane_grid`**.<br>• Backup portátil verificado con 0 secretos en texto plano y restaurado limpio. |
| **Fase 5: Endurecimiento y Lanzamiento (`v1.0`)** | Presets Eco/Equilibrado/Intensivo calibrados con telemetría local; pruebas de crash recovery (`kill -9`), resistencia OOM en sesiones largas (evicción real compactación), cortes de red (Ollama local) y recuperación de borradores; auditoría formal del Secret Redactor, `CREATE_NO_WINDOW`, `tooBroad` y `HTTP 499`; instaladores nativos firmados (MSIX/EXE, DMG/App notarizada con `Info.plist`, AppImage/DEB/RPM). | Fase 4 | Arquitectura `schema_version` estable lista para **Post-v1.0** (Daemon IPC + *Live Handoff*, SSH multi-máquina, LSP FIFO, web/móvil remoto, bots, macros y paneles declarativos). | • Cierre brusco en mitad de tarea conserva borradores y limpia worktrees/puertos huérfanos al reabrir.<br>• Cumplimiento integral de presupuestos de RAM/CPU y cero regresiones en los 3 SOs. |

---

### 4.2 Tabla Maestra de Atajos por Defecto (Validación de CERO Colisiones)

**Convenciones:**
- `Mod` = `Ctrl` en Windows/Linux, `Cmd` en macOS.
- **Prohibidos globalmente (nunca asignados):** `Alt+F4`, `Ctrl+Shift+Esc`, `Ctrl+Alt+Del`, `Win+*`, `Alt+Shift` (cambio de idioma en Windows), `Cmd+Q`, `Cmd+H`, `Cmd+M`, `Cmd+Tab`, `Cmd+Space`, ``Cmd+` `` (ciclar ventanas macOS), `Ctrl+Space` (macOS Input Source / Linux IME / PTY `NUL`), `Ctrl+Alt+F1..F7`, `Ctrl+Alt+L`, **`Ctrl+Alt+<letra>`** (rompe `AltGr` en ES/LATAM), `Ctrl+Shift+U` / `Ctrl+Shift+E` (IBus en Linux).
- **Advertencias de hardware/SO:** En laptops, `F1–F12` pueden requerir `Fn` o *Fn-Lock*. `F10` queda **sin asignar por defecto** (menú clásico Win/Linux). `F11` se respeta únicamente para Pantalla Completa en Win/Linux (`Ctrl+Cmd+F` en macOS).

#### A. Zona `Global` (Activa en toda la app excepto cuando `EmbeddedTerminal` o un modal capturan el foco)

| `CommandId` | Acción | Perfil 1: Estándar Editor (Default) | Perfil 2: Directo F1–F12 | Diferencias SO / Notas |
| :--- | :--- | :--- | :--- | :--- |
| `help.shortcuts` | Guía rápida de atajos | `F1` / `Mod+Shift+H` | `F1` / `Mod+Shift+H` | Evita `Mod+/` (en ES/LATAM `/` es `Shift+7`) y `Cmd+H` (ocultar macOS). |
| `command.palette` | Abrir Paleta de Comandos | `Mod+Shift+P` | `F2` / `Mod+Shift+P` | **Incluido en allowlist de terminal.** |
| `model.picker` | Selector de Modelo / Combo / Orquestador | `Mod+K` | `F3` / `Mod+K` | No interceptado en PTY (`Ctrl+K` libre en shell). |
| `skills.open` | Abrir gestor / selector de Skills | `Mod+Shift+K` | `F4` / `Mod+Shift+K` | Equivalente a `/skill`. |
| `voice.toggle` | Activar / pausar dictado por micrófono | `Mod+Shift+M` | `F5` / `Mod+Shift+M` | Evita `Cmd+M` (minimizar macOS). |
| `voice.ptt` | Pulsar para hablar (mantener) | `Mod+Shift+Space` | `F6` (mantener) | Evita `Alt+Shift+Space` (cambia idioma en Windows) y `Cmd+Space`. Supresión de auto-repeat en `arccode-ui`; aviso de `Fn` en laptops. |
| `view.toggle_multiagent` | Alternar Vista Limpia <-> Vista Multi-Agente | `Mod+Shift+A` | `F7` / `Mod+Shift+A` | Inspirado en Gentle UI. |
| `approvals.focus` | Abrir / enfocar Cola de Aprobaciones | `Mod+Shift+J` | `F8` / `Mod+Shift+J` | Prioriza aprobaciones pendientes. |
| `diffs.toggle` | Mostrar / ocultar Cambios y Diffs por agente | `Mod+Shift+D` | `F9` / `Mod+Shift+D` | Permite revisión y reversión selectiva. |
| `*(reservada aviso)*` | Tecla `F10` | *(Sin asignar)* | *(Sin asignar)* | Advertencia: menú clásico en Win/Linux; asignable solo en Perfil 3 Personalizado. |
| `window.fullscreen` | Pantalla completa de ventana | `F11` (Win/Lin) / `Ctrl+Cmd+F` (macOS) | `F11` (Win/Lin) / `Ctrl+Cmd+F` (macOS) | Respeta convención nativa de cada SO. |
| `ui.toggle_density_mode` | Alternar Modo Limpio <-> Modo Completo | `Mod+Shift+L` | `F12` / `Mod+Shift+L` | Evita `Ctrl+Alt+L` (bloqueo Linux). |
| `sidebar.toggle` | Mostrar / ocultar panel lateral de Proyectos | `Mod+B` | `Mod+B` | Estándar de editores. |
| `project.switcher` | Buscador rápido de Proyectos | `Mod+P` | `Mod+P` | Sin choque con `Mod+Shift+P`. |
| `project.select_1..9` | Saltar directo a Proyecto 1..9 | `Mod+1` .. `Mod+9` | `Mod+1` .. `Mod+9` | Con indicador de estado en sidebar. |
| `thread.new` | Nuevo hilo / tarea en proyecto actual | `Mod+N` | `Mod+N` | Estándar de escritorio. |
| `thread.close` | Cerrar / archivar hilo actual | `Mod+W` | `Mod+W` | Cierra hilo activo (no cierra la app). |
| `thread.next` / `thread.prev` | Hilo siguiente / anterior | `Ctrl+Tab` / `Ctrl+Shift+Tab` | `Ctrl+Tab` / `Ctrl+Shift+Tab` | Usa siempre `Ctrl` (no `Cmd` en macOS) para no chocar con `Cmd+Tab`. |
| `chat.focus` | Enfocar cuadro de chat directo | `Mod+L` | `Mod+L` | Acceso inmediato sin pasar por ratón ni `Shift+Esc`. |
| `search.history` | Buscar en historial y mensajes (FTS5) | `Mod+F` | `Mod+F` | Estándar de escritorio. |
| `terminal.toggle` | Mostrar / ocultar Terminal integrada | `Mod+J` *(alias US: ``Ctrl+` ``)* | `Mod+J` *(alias US: ``Ctrl+` ``)* | `Mod+J` funciona en ES/LATAM y macOS (``Ctrl+` `` deja libre ``Cmd+` `` en macOS). En macOS `Cmd+J` puede estar en allowlist PTY; en Win/Linux salir con `Shift+Esc` y pulsar `Mod+J`. |
| `pane.next` / `pane.prev` | Ciclar foco entre paneles abiertos | `Mod+Shift+]` / `Mod+Shift+[` | `Mod+Shift+]` / `Mod+Shift+[` | Alternativa cómoda en ES/LATAM: `Alt+Flechas` o `Mod+E + h/j/k/l`. |
| `layout.leader` | Leader Key de paneles (navegación/splits) | `Mod+E` + `h/j/k/l` (foco), `s/v` (split), `z` (zoom), `w` (cerrar panel) | Igual | Libre de choques con macOS Input Source, Linux IME y PTY `NUL`/`Ctrl+E`. |
| `mode.toggle_build_plan` | Alternar Modo `Build` <-> Modo `Plan` (solo lectura) | **`Mod+Shift+B`** | **`Mod+Shift+B`** | 100% libre y sin colisión en Win/macOS/Linux (deja `Mod+B` para `sidebar.toggle`). |
| `agent.toggle_mode` | Alternar Modo Seguro <-> Modo Turbo | `Mod+Shift+T` | `Mod+Shift+T` | Solicita confirmación breve al activar Turbo. |
| `agent.pause_resume` | Pausar / reanudar agente activo | `Mod+Shift+.` | `Mod+Shift+.` | No afecta a otros agentes paralelos. |
| `agent.stop_current` | Detener agente individual activo | `Mod+.` | `Mod+.` | Deja `Ctrl+C` libre para copiar/SIGINT. *Nota Linux:* en distros GNOME/IBus donde `Ctrl+.` abre selector de emojis, el validador lo detecta y ofrece reasignación en 1 clic. |
| `agent.emergency_stop` | **Parada de Emergencia Global** | **`Mod+Shift+Backspace`** | **`Mod+Shift+Backspace`** | **Siempre activa (incluida en allowlist de terminal).** |
| `checkpoint.create` | Crear Checkpoint manual ahora | `Mod+Shift+S` | `Mod+Shift+S` | Snapshot seguro fuera del Git visible. |
| `settings.open` | Abrir Ajustes / Apariencias / Voz / Atajos | `Mod+,` | `Mod+,` | Estándar universal (Zed/VS Code/macOS). |

#### B. Zonas Específicas (Aisladas por foco — Cero disparos accidentales)

| Zona activa | Combinación | Acción | Notas de seguridad / no colisión |
| :--- | :--- | :--- | :--- |
| **`ChatInput`** | `Enter` / `Shift+Enter` | Enviar mensaje / Salto de línea | Invertible en Ajustes (`Mod+Enter` para enviar). |
| **`ChatInput`** | `/` (inicio) · `@` | Autocompletado de comandos (`/swarm`, `/grill-me`, `/skill`, **`/undo`**, **`/redo`**, `/explain`) · Mención archivo/agente | Solo dentro del editor de entrada. **`/undo`** y **`/redo`** revierten/rehacen CIR + Shadow Git sin tocar `Mod+Z`/`Mod+Shift+Z` (edición de texto) ni `Ctrl+Shift+U` (IBus Linux). |
| **`ChatInput`** | `Up` / `Down` · `Esc` | Historial de prompts · Cerrar popover / salir del foco | Sin interferencia global. |
| **`MultiAgentView`** | `Alt+Flechas` (o `Mod+E` + `h/j/k/l`) | Mover foco entre tarjetas de agentes | Sin uso de `Ctrl+Alt+<letra>`. |
| **`MultiAgentView`** | `Enter` · `Space` · `Shift+I` · `Shift+X` · `Shift+D` | Enfocar agente · Pausar/reanudar · Corregir en vivo · Cancelar agente · Ver diffs | **`Shift+I`** abre un campo modal que **cede el foco a `ChatInput`/Modal**, desactivando atajos de una letra mientras se escribe. |
| **`ApprovalQueue`** | `Up` / `Down` · `Space` | Seleccionar permiso · Expandir diff/comando completo | Todos los atajos de una sola tecla (`a`, `r`, `j`, `k`) se **bloquean automáticamente** si el foco entra en un campo de filtro o motivo. |
| **`ApprovalQueue`** | `a` / `Enter` · `r` · `Shift+A` · `Esc` | Aprobar · Rechazar · Aprobar lote solo-lectura · Salir de cola | **Guarda anti-error de 250 ms tanto al aprobar (`a`/`Enter`) como al rechazar (`r`)** al cambiar de ítem. `Shift+A` nunca aprueba acciones destructivas. |
| **`EmbeddedTerminal`** | **Pass-through total** (`Ctrl+C/D/Z/R/K/A/E/J`, `Ctrl+Space`, `Esc`, `Tab`, `F1–F10`, etc.) | Enviadas íntegramente al PTY / CLI externo | Cero secuestro de teclas en bash/zsh/Vim/Lazygit/`tmux`/CLIs. Píldora visible en cabecera: *"Foco en PTY: teclas van al CLI · `Shift+Esc` para salir"* (y *"F1–F12 van al CLI"* en Perfil 2). |
| **`EmbeddedTerminal`** *(Allowlist mínima)* | **`Shift+Esc`** | **Escape único y visible del foco de la terminal** hacia Chat/Workspace | Coherente en Win/macOS/Linux y en los 3 perfiles. |
| **`EmbeddedTerminal`** *(Allowlist mínima)* | **`Mod+Shift+Backspace`** · **`Mod+Shift+P`** · **`Cmd+J`** *(solo macOS)* · **`Mod+Shift+C/V`** (Win/Lin) / **`Cmd+C/V`** (macOS) | Parada de Emergencia · Paleta de Comandos · Ocultar terminal en macOS (en Win/Lin usar `Shift+Esc` -> `Mod+J`) · Copiar/Pegar en terminal | Deja `Ctrl+J` y `Ctrl+Space` 100% libres en shell/Vim/`tmux`. Allowlist editable en `keybindings.json`. |

---

### 4.3 Cinco Diagramas de Arquitectura y Flujo (Mermaid)

#### Diagrama 1: Arquitectura General del Sistema y Bloques Independientes
```mermaid
flowchart TB
    subgraph UI["arccode-ui (iced 0.14.0 + IME + TabState Unbuilt + Fallback tiny-skia)"]
        UI_VIEWS["Vistas Limpia, Multi-Agente Herdr (numstat) y Widget Terminal"]
        UI_PANE["pane_grid, Temas JSON (Ink Nudge AA / OLED), GenUI Nativa e i18n"]
        UI_INPUT["Teclado (F1-F12 / Mod+E / Mod+Shift+B), Raton y Comandos /"]
        UI_QUEUE["Cola de Aprobaciones FIFO y Panel Diffs 2 Niveles"]
    end

    subgraph VOICE["arccode-voice (Feature Opcional Lazy)"]
        V_CAP["cpal 0.18.2 (Mono + 44.1->48kHz + AGC f32)"]
        V_DSP["nnnoiseless 0.5.2 (Denoise + VAD 200ms/300ms)"]
        V_WAV["Decimador 3:1 (48->16kHz) + WAV std"]
        V_STT["whisper-cli en voice_bin (0 MB RAM residual)"]
        V_CAP --> V_DSP --> V_WAV --> V_STT
    end

    subgraph CORE["arccode-core (100% Rust Puro - Sin UI ni I/O)"]
        C_CMD["CommandRegistry (Fuente Unica de Acciones + Build/Plan)"]
        C_KEY["Validador de Atajos (5 Zonas / 3 Perfiles) y list_nav"]
        C_CIR["CIR + Compactacion Precomputada (Eviccion Real)"]
        C_ROUTE["Combos, Circuit Breaker (499 / max_trusted_cooldown / Guard TPM)"]
        C_SM["Motor Hibrido Multi-CLI (Manifiestos JSON + OSC + --seq + PendingIdle)"]
    end

    subgraph RUNTIME["arccode-runtime (Proceso Unico mpsc -> Futuro Daemon IPC)"]
        R_HTTP["Cliente HTTP/SSE (reqwest rustls-tls + Keepalive + Sticky session_id)"]
        R_SEC["Proxy Local Multi-Protocolo (axum 0.8.9) + Secret Redactor"]
        R_MCP["Cliente/Servidor MCP (rmcp 3.15.0 + Deferred Search <= 20K tok)"]
        R_CLI["Adaptadores Multi-CLI + AgentJobTracker + ARCCODE_ENV=1 + 100ms Enter"]
        R_MED["Mediador 6 Recursos (Worktrees, Mutex, Puertos, notify)"]
        R_SBX["Sandbox y OS (windows-sys CREATE_NO_WINDOW / Seatbelt / bwrap + libc)"]
        R_PTY["PTY (portable-pty 0.9.0 + alacritty_terminal 0.26.0 + content_seq)"]
        R_NOTIF["Avisos Agrupados (notify-rust 4.19.0)"]
    end

    subgraph STORAGE["arccode-storage (Fuera del Proyecto)"]
        S_DB["SQLite WAL + FTS5 (rusqlite 0.44.0 bundled)"]
        S_MEM["Memoria 3 Capas Engram (mem_search -> mem_timeline -> mem_get)"]
        S_CHK["Shadow Checkpoints (/undo /redo), Worktrees y Shadow Git (tooBroad + gix)"]
        S_CFG["Configs JSON (schema_version), Catalogo models.dev y Retencion"]
        S_KEY["Llavero Nativo del SO (keyring 4.2.0)"]
    end

    subgraph EXT["Puntos de Extension Sin Tocar el Nucleo"]
        E_PROV["ProviderAdapter"]
        E_CLI["ExternalCliAdapter + Manifiestos JSON"]
        E_THEME["ThemePack (JSON + Ink Nudge)"]
        E_TRIG["InputTrigger / PanelSlot"]
    end

    UI_INPUT --> C_KEY --> C_CMD
    UI_VIEWS --> C_CMD
    UI_QUEUE --> C_CMD
    V_STT --> C_CMD
    C_SM --> UI_VIEWS
    R_PTY --> C_SM
    R_PTY --> UI_VIEWS
    R_NOTIF --> UI_QUEUE
    R_MED --> UI_QUEUE
    C_CMD --> R_HTTP
    C_CMD --> R_CLI
    C_CIR --> R_HTTP
    C_ROUTE --> R_HTTP
    R_SEC --> R_HTTP
    R_SEC --> R_CLI
    R_SEC --> S_KEY
    R_HTTP --> R_MCP
    R_HTTP --> R_MED
    R_CLI --> R_SBX --> R_PTY
    R_MED --> R_SBX
    R_MED --> S_CHK
    S_CHK --> UI_QUEUE
    R_HTTP --> S_DB
    S_DB --> S_MEM
    C_CMD --> S_CFG
    E_PROV -.-> R_HTTP
    E_CLI -.-> R_CLI
    E_THEME -.-> UI_PANE
    E_TRIG -.-> C_CMD
```

#### Diagrama 2: Flujo Completo de Extremo a Extremo (Entrada, Combos vs. CLIs, Aprobaciones, Respuesta y Reversión)
```mermaid
flowchart TD
    IN_TEXT["Entrada Escrita o Comando / (/undo /redo /explain)"] --> REG["CommandRegistry, Enrutador de Zona y Modo Build/Plan"]
    IN_KEY["Atajo Teclado (F1-F12 / Mod+E / Mod+Shift+B)"] --> REG
    IN_MIC["Microfono cpal (44.1->48kHz + AGC + nnnoiseless VAD)"] --> MIC_OK{"Audio valido (RMS > 0)"}
    MIC_OK -->|"Silencio / Bloqueado"| MIC_ERR["Aviso Permiso SO (Win Privacidad / macOS TCC)"]
    MIC_OK -->|"Audio valido"| MIC_STT["Resample 3:1 (16kHz) + WAV std -> whisper-cli (0 MB al cerrar)"] --> BOX_CHK{"Revisar en caja o envio directo"}
    BOX_CHK -->|"Revisar (Default)"| IN_TEXT
    BOX_CHK -->|"Directo"| REG

    REG --> SEL{"Destino: Motor Propio ARCcode o CLI Externo"}

    SEL -->|"Motor Propio ARCcode"| GUARD{"Guard Capacidad, Contexto y effective_tpm_cap"}
    GUARD -->|"Supera 80% o TPM cap"| COMPACT["Recorte Head+Tail y Compactacion Precomputada (Eviccion Real)"] --> SEND_OWN
    GUARD -->|"Compatible"| SEND_OWN["Envio SSE (CIR + Sticky session_id + Keepalive + Proxy axum)"]
    SEND_OWN --> RESP{"Respuesta SSE / TTFT / Idle / Cuerpo HTTP 200"}
    RESP -->|"HTTP 499 (Aborto Cliente)"| ABORT_STOP["Detener turno al instante (0 reintentos fantasma)"]
    RESP -->|"429 / 502 / 503 / 529 / Error en 200 / Timeout"| CB["Circuit Breaker (Open + max_trusted_cooldown por cuenta)"]
    CB --> NEXT{"Siguiente candidato sano en Combo"}
    NEXT -->|"Existe"| NOTIF_SW["Aviso discreto de relevo mid-turn"] --> GUARD
    NEXT -->|"Todos fallaron"| ALL_FAIL["Politica on_all_failed (Pausar / Ollama Local)"]
    RESP -->|"400 Bad Request"| ERR_400["Compactar CIR o corregir esquema (No rotar a ciegas)"]
    RESP -->|"401 / 402 / 403"| ERR_AUTH["Desactivar perfil/clave y avisar (Rotar solo otra cuenta)"]
    RESP -->|"OK + Tool Call"| MODE{"Modo Build/Plan y Terminal del Agente"}

    SEL -->|"CLI Externo (claude/codex/agy/etc.)"| CLI_RUN["Sandbox Multi-SO (CREATE_NO_WINDOW) + ARCCODE_ENV=1 + OAuth RW / Proxy"]
    CLI_RUN --> CLI_STATE{"Motor Hibrido Herdr (JSON + OSC + --seq + PendingIdle 3x100ms)"}
    CLI_STATE -->|"Fallo / Cuota"| CLI_TURN["Relevo entre turnos (Sin cambio mid-turn)"]
    CLI_STATE -->|"Blocked (Guarda agent_blocked)"| APPROVE
    CLI_STATE -->|"Completado"| OUT_CLI["Salida UI (Etiqueta: Gestionado por CLI / numstat lazy)"]

    MODE -->|"Modo Plan (Solo Lectura)"| PLAN_DENY["Denegar edicion y pedir confirmacion shell"] --> APPROVE
    MODE -->|"Modo Seguro"| APPROVE["Cola de Aprobaciones FIFO (Estado Blocked + Aviso Agrupado)"]
    APPROVE -->|"Rechazado (Guarda 250ms)"| FEEDBACK["Devolver rechazo al agente"] --> SEND_OWN
    APPROVE -->|"Aprobado (Guarda 250ms)"| EXEC
    MODE -->|"Modo Turbo"| CHK_PRE["Shadow Checkpoint Automatico (tooBroad) + Guardrails"] --> EXEC

    EXEC["Ejecucion en Worktree / Shadow Git y Sandbox"] --> EMERG{"Parada de Emergencia (Mod+Shift+Backspace)"}
    EMERG -->|"Activada"| KILL["Detener streams, cancelar oneshot, matar arbol OS y liberar locks"] --> KEEP_DRAFT["Conservar borrador escrito/dictado"] --> POST_EMERG{"Decision del usuario"}
    POST_EMERG -->|"Inspeccionar cambios"| DIFF
    POST_EMERG -->|"Revertir ahora"| ROLLBACK
    EMERG -->|"Normal"| OUT_OWN["Respuesta UI (Modelo usado + Contexto Exacto/Estimado)"]

    OUT_OWN --> DIFF["Diffs Lazy 2 Niveles (numstat -> Hunk gix 0.70.0)"]
    OUT_CLI --> DIFF
    DIFF -->|"Aceptar"| MERGE["Integracion serializada al proyecto"]
    DIFF -->|"Deshacer este agente o /undo"| ROLLBACK["Revertir solo worktree/checkpoint o CIR + Shadow Git (/undo /redo)"]
```

#### Diagrama 3: Casos de Uso Agrupados por Actor, Escenario y Sistemas Externos
```mermaid
flowchart LR
    subgraph ACTORES["Actores Humanos"]
        U_DEV["Desarrollador (Uso Diario)"]
        U_ORCH["Desarrollador (Orquestacion Multi-Agente)"]
        U_ACC["Usuario Teclado / Voz / Personalizacion"]
    end

    subgraph UC_DIARIO["Flujo Diario y Productividad"]
        UC1["Chatear y programar en Vista Limpia"]
        UC2["Usar Modelos Sueltos o Combos con Relevo Automatico"]
        UC3["Consultar Contexto Exacto vs Estimado y Cuotas"]
        UC4["Gestionar Multiples Proyectos e Hilos con Busqueda FTS5"]
        UC5["Activar Skills Explicitamente (/skill) sin Contaminar Contexto"]
        UC6["Recuperar Sesion ante Corte de Red (Ollama Offline)"]
    end

    subgraph UC_MULTI["Orquestacion, Seguridad y Control"]
        UC7["Lanzar /grill-me y /swarm con Combos de Orquestacion"]
        UC8["Supervisar Estados (Working/Blocked/Error) en Vista Herdr"]
        UC9["Pausar, Corregir en Vivo o Cancelar un Agente Individual"]
        UC10["Aprobar o Rechazar Acciones en Modo Seguro/Turbo y Parada Emergencia"]
        UC11["Revisar Diffs y Revertir Cambios de un Solo Agente"]
    end

    subgraph UC_UX["Accesibilidad, Voz y Portabilidad"]
        UC12["Dictar por Microfono Offline (Spanglish Tecnico, 0 MB Residual)"]
        UC13["Operar 100% con Teclado (F1-F12, Perfiles y Shift+Esc)"]
        UC14["Cambiar Temas JSON, Idioma ES/EN y Paneles pane_grid"]
        UC15["Exportar e Importar Configuracion Portatil (Sin Secretos)"]
    end

    subgraph SYS_EXT["Sistemas y Actores Externos"]
        EXT_LLM["Proveedores LLM Gratis/BYOK y Ollama Local"]
        EXT_CLI["CLIs Externos (claude, codex, agy, gemini, opencode, cline, kimi)"]
        EXT_OS["Sistema Operativo (Llavero, Sandbox, PTY, Audio, Avisos)"]
    end

    U_DEV --> UC1
    U_DEV --> UC2
    U_DEV --> UC3
    U_DEV --> UC4
    U_DEV --> UC5
    U_DEV --> UC6

    U_ORCH --> UC7
    U_ORCH --> UC8
    U_ORCH --> UC9
    U_ORCH --> UC10
    U_ORCH --> UC11

    U_ACC --> UC12
    U_ACC --> UC13
    U_ACC --> UC14
    U_ACC --> UC15

    UC2 --> EXT_LLM
    UC6 --> EXT_LLM
    UC7 --> EXT_CLI
    UC10 --> EXT_OS
    UC12 --> EXT_OS
    UC15 --> EXT_OS
```

#### Diagrama 4: Mapa de Funcionalidades (MVP v0.1 vs. Fases v0.2–v1.0 vs. Post-v1.0)
```mermaid
flowchart LR
    ROOT["ARCcode (Rust 1.91+ / iced 0.14.0)"]

    subgraph MVP["Fase 1 - MVP v0.1"]
        M0["Hito MVP v0.1"]
        M1["arccode-core, CommandRegistry, Build/Plan (Mod+Shift+B) y proceso mpsc"]
        M2["Combos, CIR Eviccion Real, 499 Guard, max_trusted_cooldown y Keepalive"]
        M3["Tier 1 (AI Studio, OpenRouter, Cerebras, Ollama) + Catalogo models.dev"]
        M4["keyring 4.2.0, Secret Redactor, CREATE_NO_WINDOW y Aprobacion 250ms"]
        M5["Vista Limpia, TabState Unbuilt, Ink Nudge AA / OLED Black e i18n"]
        M6["SQLite bundled, Memoria 3 Capas Engram y session-profile-freeze"]
    end

    subgraph F2A["Fase 2a - v0.2a (Motor Seguro y PTY)"]
        P2A0["Hito v0.2a"]
        P2A1["PTY (alacritty_terminal + IME + Shift+Esc + ARCCODE_ENV=1)"]
        P2A2["Proxy Local Multi-Protocolo (axum 0.8.9)"]
        P2A3["Mediador 6 Recursos + Shadow Git tooBroad + /undo /redo"]
        P2A4["Sandbox Multi-SO + Modo Turbo + Checkpoints + Parada Completa"]
        P2A5["Diffs 2 Niveles (numstat/gix) + Motor Hibrido JSON/OSC + 2 CLIs Piloto"]
    end

    subgraph F2B["Fase 2b - v0.2b (Orquestacion Multi-Agente)"]
        P2B0["Hito v0.2b"]
        P2B1["Vista Herdr (PendingIdle 3x100ms, IdleSkip, AgentJobTracker, Takeover)"]
        P2B2["Cola FIFO (250ms), Guarda agent_blocked y Pausa 100ms pre-Enter"]
        P2B3["Combos Orquestacion, /grill-me, /swarm, Self-Reporting --seq y explain"]
        P2B4["Resto de CLIs + Manifiestos JSON (codex, agy, gemini, cline, kimi)"]
    end

    subgraph F3["Fase 3 - v0.3 (MCPs, Skills y Voz)"]
        P30["Hito v0.3"]
        P31["MCP rmcp 3.15.0 + Deferred Search (<2K tok) + Techo 20K Personalizacion"]
        P32["Repositorio Skills Usuario (0 Contaminacion) + GenUI Nativa iced"]
        P33["Voz Lazy Offline (cpal + nnnoiseless + whisper-cli SHA-256 0 MB)"]
        P34["Multitarea Multi-Proyecto con Hibernacion y Avisos Agrupados"]
    end

    subgraph F45["Fases 4 y 5 - v0.4 a v1.0"]
        P40["Hito v0.4 - v1.0"]
        P41["3 Perfiles Atajos (Mod+Shift+B / F1-F12) y Validador Vivo"]
        P42["Temas JSON (Ink Nudge AA), pane_grid, Primer Inicio y Backup sin Secretos"]
        P43["Presets Calibrados, Crash Recovery, Auditoria OOM/Redactor e Instaladores"]
    end

    subgraph POST["Post-v1.0 (Escala Futura)"]
        PF0["Hito Post-v1.0"]
        PF1["Modo Daemon IPC + Live Handoff FDs/PTYs + Federacion SSH"]
        PF2["LSP Automatico FIFO + Cliente Web/Movil Remoto + Bots Discord/Telegram"]
        PF3["Macros Rapidas (InputTrigger) y Paneles Declarativos JSON/MCP"]
    end

    ROOT --> M0
    M0 --> P2A0
    P2A0 --> P2B0
    P2B0 --> P30
    P30 --> P40
    P40 --> PF0
```

#### Diagrama 5: Mediación en Paralelo (Los 6 Recursos, Sandbox de CLIs Externos y Recuperación)
```mermaid
flowchart TD
    AG1["Agente 1 (Motor ARCcode)"] --> MED["Mediador Central (arccode-runtime - 6 Recursos)"]
    AG2["Agente 2 (CLI Externo)"] --> SBX_CLI["Sandbox Multi-SO (CREATE_NO_WINDOW) + ARCCODE_ENV=1 + AgentJobTracker + Proxy/OAuth"] --> MED
    USER_EXT["Usuario editando fuera de ARCcode"] --> WATCH["6. Watcher notify 9.0.0 (Debounce 500-1000ms + FNV-1a/len/mtime)"]
    WATCH --> MED

    MED -->|"1. Archivos"| WT["Git Worktrees Externos (o Shadow Git Externo con Guarda tooBroad)"]
    MED -->|"2. Git index.lock"| GIT_Q["Cola Serializada de Integracion/Merge a Rama Principal"]
    MED -->|"3. Paquetes y Builds"| PKG_M["Mutex por Lockfile (Cargo.lock / pnpm-lock / package-lock) y Caches"]
    MED -->|"4. Puertos Locales"| PORT_R["Registro SQLite port_leases (PORT=0 o Rangos Dedicados)"]
    MED -->|"5. Comandos y Recursos"| RES_L["Semaforo Preset (Eco/Equilibrado/Intensivo) + Sandbox"]

    PKG_M -->|"Ejecuta aislado dentro del worktree"| WT
    WATCH -->|"Cambio Real Confirmado"| CONF{"Conflicto con ruta activa o merge"}
    CONF -->|"Si"| PAUSE_AG["Pausar agente y bloquear GIT_Q en esa ruta (Aceptar usuario / Diff / Fusionar)"]
    PAUSE_AG --> GIT_Q
    CONF -->|"No"| REFRESH["Actualizar indice/contexto sin interrumpir"]

    WT --> DIFF_OK["Diffs Lazy 2 Niveles (numstat tarjetas -> Hunk gix 0.70.0) + /undo /redo"] --> GIT_Q
    GIT_Q --> MAIN_REPO["Carpeta del Proyecto del Usuario (Limpia y Sin Corrupcion)"]

    EMERG_CR["Parada de Emergencia o Crash Recovery"] --> CLEAN_L["Cancelar oneshot, liberar port_leases, mutex de lockfiles y worktrees huerfanos"]
    CLEAN_L --> PORT_R
    CLEAN_L --> PKG_M
```

---

### 4.4 Estructura de Documentación y Estrategia Git de Diagnóstico Rápido

Cuando inicie la fase de implementación (en sesiones futuras), el repositorio mantendrá un núcleo documental compacto y verificable en CI:

#### 1. Archivos de Gobierno en la Raíz y `docs/`
- **`AGENTS.md`** (reglas obligatorias para humanos y agentes IA):
  - Mapa de los 5 crates y frontera estricta de `arccode-core` (0 dependencias de UI/I/O).
  - Lista cerrada de dependencias aprobadas (prohibido añadir crates nuevos sin ADR previo en `DECISIONS.md`).
  - **Regla de sincronización obligatoria:** Todo commit o PR que cierra un hito o fase **debe actualizar `STATUS.md` en el mismo cambio** (evita desfases entre `git log` y el estado documentado).
  - Reglas de privacidad (0 archivos dentro del proyecto del usuario, 0 secretos en logs/JSON).
  - Checks obligatorios en CI: `cargo test`, `cargo clippy`, `cargo tree -e normal -p arccode-core`, validación de MSRV `1.91+` y validación de lista cerrada de crates contra `DECISIONS.md`.
- **`STATUS.md`** (tablero vivo ≤ 100 líneas):
  - Fase actual, hitos completados, bloqueos abiertos y último tag verde en Windows, macOS y Linux.
  - Tabla de métricas reales medidas vs. presupuesto (RAM reposo, RAM 1 proyecto, RAM 3 proyectos, tokens base MCP `< 2K`, latencia `whisper-cli` y retorno a 0 MB RAM).
- **`DECISIONS.md`** (registro ADR compacto):
  - Decisiones fijadas (`ADR-001` Nombre ARCcode, `ADR-002` 100% Rust `1.91+` + `iced 0.14.0`, `ADR-003` Lista mínima cerrada de crates y versiones estables exactas, `ADR-004` JSON + `schema_version`, `ADR-005` Proceso único `mpsc` en MVP–v1.0 con ruta a daemon IPC Post-v1.0, `ADR-006` Voz lazy `whisper-cli` descargada bajo demanda con SHA-256, `ADR-007` Worktrees/Shadow Git + Sandbox multi-SO + Proxy `axum`, `ADR-008` Regla de cero contaminación de Skills, `ADR-009` Política de atajos sin colisiones, `ADR-010` Única fuente de verdad en `D:\Test-repos\LlmCode`, `ADR-011` Mecánica de Orquestación Multi-CLI inspirada en Herdr y rescate controlado de referencias, **`ADR-012` Descubrimiento Dinámico de Modelos por Proveedor, Caché SQLite y Auto-Curación**).
- **`docs/phases/phase-0.md` .. `phase-5.md`**:
  - Plan ejecutable por fase con tareas, archivos esperados, dependencias y checklist binario de comprobaciones prácticas (DoD).

#### 2. Estrategia Git Orientada a Trazabilidad y Diagnóstico Rápido
- **Ramas:** `main` siempre compilable y verde; ramas cortas por bloque lógico (`feat/f1-cir-router`, `fix/f2a-conpty-ime`, `docs/adr-proxy-axum`).
- **Commits atómicos (Conventional Commits con ámbito de crate):**
  - Formato: `<tipo>(<crate>): <resumen imperativo>` (ej. `feat(runtime): add axum multi-protocol localhost proxy`, `fix(ui): suppress key auto-repeat on F6 push-to-talk`).
  - Trailers opcionales: `Phase: F2a`, `Checks: win+linux+macos`.
- **Etiquetas por cierre de fase:** `v0.0.0-foundation`, `v0.1.0-mvp`, `v0.2a.0-sandbox-pty`, `v0.2b.0-multiagent`, `v0.3.0-mcp-voice`, `v0.4.0-custom`, `v1.0.0`.
- **Protocolo de Diagnóstico Rápido (Paso 0 + 4 Pasos) ante cualquier error o regresión:**
  - **Paso 0 — Correlación de build y logs:** Leer los logs redactados en `cache_dir/logs/` y el hash de commit embebido en el binario (`git rev-parse --short HEAD` visible en *Acerca de* / `arccode --version`) para saber exactamente qué compilación falló.
  1. **Revisar primero el historial Git:** Ejecutar `git log --oneline -n 15`, `git show <commit>` o `git bisect` (viable gracias a commits atómicos compilables) para aislar el cambio exacto que introdujo el fallo.
  2. **Contrastar con `STATUS.md`:** Confirmar si corresponde a un bloqueo conocido, una métrica degradada o una regresión en una fase ya cerrada.
  3. **Contrastar con `DECISIONS.md`:** Verificar que la solución propuesta respeta las restricciones de arquitectura (versiones fijas de crates, fronteras de `arccode-core`, seguridad del sandbox y reglas de atajos).
  4. **Contrastar con `docs/phases/phase-X.md`:** Identificar qué criterio DoD se incumplió y añadir una prueba de regresión antes de cerrar el arreglo.
