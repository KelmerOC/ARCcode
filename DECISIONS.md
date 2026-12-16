# DECISIONS.md — Registro de Decisiones Arquitectónicas (ADR)

> **Proyecto:** **ARCcode**  
> **Estado:** Decisiones base aprobadas y auditadas en Fase 5 (`High` + `Neon`) — **2026-12-15**  
> **Regla:** Ninguna dependencia externa nueva ni cambio de frontera entre crates puede introducirse sin añadir o enmendar un ADR en este archivo.

---

## ADR-001: Identidad y Nombre del Proyecto (`ARCcode`)
- **Estado:** Aceptada.
- **Contexto:** Se evaluaron cuatro nombres candidatos (`freecode`, `llmcode`, `freellmcode`, `ARCcode`).
- **Decisión:** Adoptar **`ARCcode`** como nombre provisional y definitivo a largo plazo (binario `arccode`, espacio de crates `arccode-*`).
- **Alternativas descartadas:** `freecode` colisiona en marca y búsqueda con *freeCodeCamp* y encasilla la app como exclusivamente gratuita; `llmcode` y `freellmcode` atan el producto a la jerga temporal "LLM" y pierden coherencia cuando se combinan modelos locales, CLIs externos o cuentas BYOK.
- **Consecuencias:** Nombre breve, neutro respecto al modelo de negocio (gratuito, local o BYOK), evocador de *Agentic Routing & Control*.

---

## ADR-002: Lenguaje Único Rust (`MSRV 1.91+`) e Interfaz `iced 0.14.0`
- **Estado:** Aceptada.
- **Contexto:** Se requiere bajo consumo de RAM/CPU/disco, mínima cantidad de lenguajes y librerías, paridad real en Windows 10 (1809+)/11, macOS 13+ y Linux (X11/Wayland), paneles reacomodables y temas intercambiables.
- **Decisión:** Construir el **100% de la aplicación en Rust (`MSRV 1.91+`, fijado en `rust-toolchain.toml`)** con **`iced = "0.14.0"`** como framework GUI (`tiny-skia` software renderer por defecto en arranque para cumplir `< 40 MB` RAM en reposo en Windows/VMs, con override explícito vía variable de entorno `ICED_BACKEND=wgpu` para aceleración GPU DX12/Metal/Vulkan + soporte IME `Preedit`/`Commit`).
- **Alternativas descartadas:**
  - *Electron / Tauri `2.13.0` + JS/TS:* Introduce toolchain Node/npm, GC JavaScript, mayor consumo de RAM (`60–150+ MB` activos en WebView2) y divergencias entre WebView2 (Windows) y WebKitGTK (Linux) que obligaron a OpenCode a migrar a Electron.
  - *`gpui 0.3.0`:* Molde conceptual excelente (Gentle UI Desktop), pero con madurez desigual en Windows frente a macOS/Linux.
  - *`egui/eframe 0.38.0` / `slint 1.19.0` / `dioxus 0.7.10`:* Menor flexibilidad estética para *Zero-Chrome* (`egui`), licencia dual GPLv3/Comercial (`slint`) o dependencia de WebView (`dioxus`).
- **Consecuencias:** Un único lenguaje, binario único (~10–20 MB), `< 40 MB` RAM en reposo y `arccode-ui` intercambiable detrás del contrato `CommandInvocation` / `UiEvent`.

---

## ADR-003: Lista Mínima Cerrada de Crates y Versiones Estables Verificadas
- **Estado:** Aceptada (lista cerrada — prohibido agregar crates sin nuevo ADR).
- **Contexto:** Evitar saturación de librerías, versiones pre-release o dependencias C/OpenSSL problemáticas en cross-compile.
- **Decisión:** Fijar exclusivamente los siguientes 19 crates/componentes con versión estable verificada en `crates.io`:

| Categoría | Crate / Componente | Versión exacta | Features / Target y Justificación |
| :--- | :--- | :--- | :--- |
| **Interfaz GPU** | `iced` | **`0.14.0`** | `features = ["canvas", "wgpu", "tiny-skia", "tokio"]`; GUI 100% Rust (`wgpu` + fallback `tiny-skia`), `pane_grid` nativo, GenUI en `iced::widget::canvas` (sin `svg`/`resvg`), temas dinámicos, runtime Tokio único e IME. |
| **Runtime Async** | `tokio` | **`1.54.2`** | Concurrencia multi-agente, canales `mpsc` en memoria, timers TTFT/idle y subprocesos. |
| **Cliente HTTP/SSE** | `reqwest` | **`0.13.5`** | `features = ["stream", "rustls"]` *(sin OpenSSL; en `reqwest 0.13.5` la antigua feature `rustls-tls` se denomina `rustls`)* + parser SSE puro en `arccode-runtime`. |
| **Proxy HTTP Local** | `axum` | **`0.8.9`** | Proxy multi-protocolo en `127.0.0.1`; comparte pila Tokio/Hyper con `rmcp`. |
| **Serialización** | `serde` | **`1.0.230`** | Derivación de modelos de dominio, CIR y configuraciones. |
| **JSON Versionado** | `serde_json` | **`1.0.157`** | Única sintaxis de serialización (`schema_version`), sin crates extra de TOML/YAML. |
| **Base de datos** | `rusqlite` | **`0.44.0`** | `features = ["bundled"]` (SQLite WAL + FTS5 sin requerir `libsqlite3-dev`). |
| **Protocolo MCP** | `rmcp` | **`3.15.0`** | SDK oficial MCP (`client`, `server`, `macros`, `transport-io`). |
| **PTY** | `portable-pty` | **`0.9.0`** | Abstracción multiplataforma ConPTY (Windows) y POSIX PTY (macOS/Linux). |
| **Emulación VT100** | `alacritty_terminal` | **`0.26.0`** | Máquina VT100/ANSI para widget de terminal interactiva en Fase 2a. |
| **File Watching** | `notify` | **`9.0.0`** | Detección de cambios externos del usuario (exige MSRV `1.91+`), + debounce y FNV-1a `std`. |
| **Git lectura/diffs** | `gix` | **`0.70.0`** | `default-features = false`; diffs y rev-walk en Rust puro (`git` CLI para escrituras). |
| **Estimación tokens** | `tiktoken-rs` | **`0.12.1`** | Conteo BPE local cuando el proveedor omite `usage`, calibrado por EMA. |
| **Secretos SO** | `keyring` | **`4.2.0`** | Credential Manager (Win), Keychain (macOS), Secret Service / `keyutils` (Linux). |
| **Avisos nativos** | `notify-rust` | **`4.19.0`** | Notificaciones agrupadas nativas por SO. |
| **Rutas estándar** | `directories` | **`6.0.0`** | Aislamiento total de datos fuera del proyecto del usuario. |
| **OS Windows** | `windows-sys` | **`0.101.0`** | `[target.'cfg(windows)'.dependencies]` en `platform/`: Job Objects, Restricted Token, ACLs, AppContainer. |
| **OS Unix** | `libc` | **`0.2.191`** | `[target.'cfg(unix)'.dependencies]` en `platform/`: `setpgid`/`killpg` y Landlock LSM. |
| **Voz (feature `voice`)** | `cpal` + `nnnoiseless` | **`0.18.2`** / **`0.5.2`** | Captura + denoise/VAD RNNoise; DSP y WAV RIFF en `std` + subproceso `whisper-cli`. |

- **Consecuencias:** Cero dependencias pre-release (como `ort 2.0.0-rc.x`), compilación predecible y huella mínima de memoria y disco.

---

## ADR-004: Formato Único JSON con `schema_version` y Migradores
- **Estado:** Aceptada.
- **Contexto:** Se requiere compatibilidad hacia delante/atrás al actualizar versiones de ARCcode sin perder ajustes, combos, temas ni atajos, manteniendo el mínimo de librerías.
- **Decisión:** Usar JSON exclusivamente (`serde_json 1.0.157`) con campo obligatorio `"schema_version": 1` en todos los archivos persistidos (`settings.json`, `combos.json`, `keybindings.json`, `themes/*.json`, `mcps.json`, `skills-manifest.json`, `arccode-backup.json`). Antes de migrar, `arccode-storage` crea copia `.bak`, ejecuta migradores puros encadenados (`v1 -> v2 -> ...`) y preserva `extra_fields` desconocidos.
- **Consecuencias:** Se evita añadir parsers extra (TOML/YAML) y se garantizan migraciones deterministas y reversibles.

---

## ADR-005: Proceso Único (`mpsc`) en MVP–v1.0 con Ruta a Daemon IPC Post-v1.0
- **Estado:** Aceptada.
- **Contexto:** Herdr y Gentle Shell separan daemon y cliente, pero un servidor IPC/socket desde el MVP añade complejidad y latencia innecesarias para el objetivo `< 40 MB` RAM.
- **Decisión:** En MVP–v1.0, `arccode-ui` y `arccode-runtime` ejecutan en **un único proceso** comunicándose por canales **`tokio::sync::mpsc` en memoria** mediante contratos estrictos (`CommandInvocation` / `UiEvent`). La separación en daemon IPC (Unix socket / named pipe) queda reservada para **Post-v1.0** sin reescribir la UI ni `arccode-core`.
- **Consecuencias:** Arranque instantáneo, mínima RAM y código simple en `v0.1–v1.0` sin cerrar la puerta a sesiones remotas futuras.

---

## ADR-006: Dictado por Micrófono Lazy (`cpal` + `nnnoiseless` + `whisper-cli`)
- **Estado:** Aceptada.
- **Contexto:** El dictado debe ser 100% gratuito, privado, preciso en *Spanglish técnico*, funcional con voces suaves/ruido ambiente y con `0 MB` de consumo cuando no se usa.
- **Decisión:**
  - Feature opcional `voice` sin escucha pasiva (*no wake-word*).
  - Pipeline DSP en Rust puro (`0` crates adicionales): `cpal 0.18.2` -> mezcla mono + adaptación `44.1→48 kHz` -> AGC `f32` (`-16 dBFS`) -> `nnnoiseless 0.5.2` (denoise + probabilidad VAD con pre-roll 200 ms y hangover 300 ms) -> decimador FIR 3:1 (`48→16 kHz`) + cabecera WAV RIFF 44 bytes en `std`.
  - Ejecución de `whisper-cli` (`whisper.cpp`) en subproceso efímero descargado bajo demanda hacia `data_local_dir/voice_bin/` (verificación **SHA-256 implementada en ~80 líneas de Rust `std` según RFC 6234** y descarga directa de binario o extracción con herramienta estándar `tar` del SO, sin añadir crates `sha2`/`zip`/`flate2`), junto a `ggml-small-q5_0.bin` (~190 MB) por defecto u opcional `ggml-large-v3-turbo-q8_0.bin` (~880 MB).
  - Cierre inmediato en preset **Eco** (`0 MB` residuales) y TTL opcional de 30 s en **Equilibrado/Intensivo**.
  - Detección automática de silencio plano (`RMS == 0`) para enlazar a Privacidad Windows / TCC macOS.
- **Consecuencias:** Mantiene el instalador base en ~10–20 MB, cuesta `$0 USD` y supera ampliamente al dictado nativo del SO en *Spanglish técnico* y en Linux.

---

## ADR-007: Mediación Paralela de 6 Recursos, Sandbox Multi-SO y Proxy `axum`
- **Estado:** Aceptada.
- **Contexto:** Evitar colisiones entre agentes paralelos, evitar deadlocks de *advisory file locks*, proteger `~/.ssh`/`~/.aws` sin romper OAuth refresh de CLIs externos y permitir rollback granular por agente.
- **Decisión:**
  - **Mediador de 6 recursos:** Git Worktrees externos (o *shadow git* externo en `data_local_dir/checkpoints/<project_hash>/` si no hay `.git`), cola serializada para `index.lock`, mutex por lockfile dentro del worktree, tabla SQLite `port_leases`, semáforo por preset de consumo y watcher `notify 9.0.0` + `FNV-1a 64-bit/len/mtime` que pausa al agente y bloquea `GIT_Q` ante ediciones externas del usuario.
  - **Sandbox Multi-SO:** En Windows, default compatible = Job Objects + Restricted Token + ACL de worktree + Env Scrubbing + Proxy (`AppContainer` como perfil estricto opcional); en macOS, Seatbelt `sandbox-exec` (opcional Apple Containerization en Tahoe+); en Linux, `bwrap` + Landlock LSM.
  - **OAuth y Proxy:** Sesiones OAuth de CLIs externos montadas en **RW acotado exclusivamente** a su ruta específica (nunca `$HOME`); proxy local multi-protocolo (`axum 0.8.9`: `/v1/chat/completions`, `/v1/responses`, `/v1/messages`) para inyectar credenciales en el host.
- **Consecuencias:** Compatibilidad real con los 7 CLIs externos sin exponer secretos del host ni corromper repositorios con o sin `.git`.

---

## ADR-008: Cero Contaminación de Skills y MCPs con Deferred Tool Search
- **Estado:** Aceptada.
- **Contexto:** Los modelos gratuitos/ligeros sufren degradación y `429` cuando se inyectan 50K–150K tokens de definiciones MCP o skills no solicitadas.
- **Decisión:**
  - `rmcp 3.15.0` opera con **Deferred Tool Search** obligatorio manteniendo `< 2,000` tokens base en 3 MCPs por defecto: Workspace nativo, Context7 y **`Fetch` local (`$0 USD`, sin API key)** (`Exa` queda como opcional BYOK; navegación web ligera bajo demanda con `agent-browser`).
  - **Regla estricta de Skills del usuario:** Cero tokens inyectados por defecto; una skill instalada en `data_local_dir/skills/` solo entra al contexto si el usuario la activa explícitamente para el proyecto, la invoca (`/skill <nombre>`) o la instala dentro del perfil del proyecto.
- **Consecuencias:** Ventana de contexto preservada para el código y funcionamiento viable en free tiers con límites estrictos.

---

## ADR-009: Política de Atajos sin Colisiones (`5 Zonas`, `3 Perfiles`, `Shift+Esc`)
- **Estado:** Aceptada.
- **Contexto:** Evitar secuestro de teclas en PTY/CLIs (`Ctrl+C/D/Z/R/K/A/E/J`, `NUL`, `F1–F4`), choques con OS/IME (`Ctrl+Space`, `Alt+Shift`, `AltGr`, `Cmd+Q/H/M/Space`) y errores en teclados ES/LATAM (`Mod+/`, `` ` ``).
- **Decisión:**
  - 5 zonas activas con precedencia (`ApprovalQueue/Modales` > `EmbeddedTerminal` > `ChatInput` > `MultiAgentView` > `Global`).
  - 3 perfiles (`Estándar Editor`, `Directo F1–F12`, `Personalizado`).
  - `Ctrl+Space` y `Alt+Shift+Space` prohibidos; Leader Key fijado en **`Mod+E`**; alternancia **`Build`/`Plan`** (`mode.toggle_build_plan`) fijada en **`Mod+Shift+B`** (100% libre en los 3 perfiles, dejando `Mod+B` para `sidebar.toggle`); **`/undo`** y **`/redo`** en `ChatInput` para reversión sincronizada CIR + Shadow Git sin tocar `Mod+Z`/`Mod+Shift+Z` ni `Ctrl+Shift+U`; escape único de terminal en **`Shift+Esc`**; Parada de Emergencia global (incluida en allowlist de PTY) en **`Mod+Shift+Backspace`**; guarda anti-error de `250 ms` tanto al aprobar como al rechazar en `ApprovalQueue`.
- **Consecuencias:** Cero colisiones validadas en Windows, macOS y Linux (incluyendo teclados ES/LATAM y sesiones Vim/Lazygit/`tmux`/CLIs en PTY).

---

## ADR-010: Única Fuente de Verdad dentro del Repositorio (`D:\Test-repos\LlmCode`)
- **Estado:** Aceptada.
- **Contexto:** Evitar la dispersión de planes, informes de investigación de sub-agentes, diagramas, auditorías o entregables en rutas locales externas, carpetas temporales o directorios internos del entorno de IA.
- **Decisión:** Mantener el **100% de la fuente de verdad** (código, documentación, planes, diagramas, auditorías, pruebas y resultados de sub-agentes) exclusivamente dentro de **`D:\Test-repos\LlmCode`**, referenciado siempre mediante rutas relativas al repositorio (`docs/...`, `crates/...`), sin dependencias de rutas locales externas.
- **Consecuencias:** Portabilidad total del repositorio, trazabilidad íntegra en Git y consistencia garantizada para humanos, sub-agentes y sesiones futuras.

---

## ADR-011: Mecánica de Orquestación Multi-CLI Inspirada en Herdr y Rescate Controlado de Referencias
- **Estado:** Aceptada.
- **Contexto:** La auditoría verificada en GitHub de `anomalyco/opencode` (`v2.5.1`), `Gentleman-Programming/{gentle-shell,gentle-shell-gpui,engram}`, `herdrdev/herdr` (`v0.9.5`) + `claude-squad`, enrutadores gratuitos (`OmniRoute`, `free-claude-code`, `CLIProxyAPI`, `Free-LLM`, `freellmapi`) y `agy` (ver [`docs/research/research-github-top10-and-multicli.md`](docs/research/research-github-top10-and-multicli.md)) reveló trucos probados en producción y anti-patrones críticos de RAM/latencia/seguridad.
- **Decisión:**
  1. **Motor Híbrido Multi-CLI en JSON (`schema_version: 1`, 0 crate TOML y 0 crate `regex`):** Adoptar el modelo de detección de 3 fuentes de Herdr usando **manifiestos declarativos por región en JSON** vía `serde_json 1.0.157` evaluados en `arccode-core` mediante un **DSL declarativo en Rust puro (`std`, inmune a ReDoS)** con primitivos `prefix`, `contains`, `contains_all`, `char_range`, `min_repeat`, `column_zero` y `not` (sin añadir crates `toml` ni `regex`, respetando `ADR-003` y `ADR-004`) + secuencias **OSC** (`osc_title`/`osc_progress` en `alacritty_terminal 0.26.0`) + protocolo abierto *Self-Reporting* con **`--seq` monotónico**, más **`PendingIdleConfirmation`** (3×100 ms, tope 700 ms), **`IdleScreenScanSkipInput`** (`content_seq`), **`AgentJobTracker (pid, start_token)`**, guarda **`ARCCODE_ENV=1`**, guarda **`agent_blocked`**, pausa **`100 ms` pre-`Enter`**, diffs lazy en 2 niveles (**`numstat`** -> hunk `gix`) y diagnóstico **`agent explain`**.
  2. **Prohibición de hooks shell por cada tool call:** Siguiendo `herdr/src/integration/claude_settings.rs`, se prohíbe instalar hooks shell en `PreToolUse`/`PostToolUse`/`Stop`; los hooks nativos se limitan a **`SessionStart`** cuando aplique.
  3. **Rescate controlado de estabilidad/RAM en F1–F4 con los 19 crates existentes:** Incorporar `Build`/`Plan` (`Mod+Shift+B`), `TabState::Unbuilt`, *Ink Nudge* WCAG AA + `OLED Black`, `CREATE_NO_WINDOW` en Windows, evicción real de payloads compactados + buffer `max(15%, 16k)` + precomputación background, cancelación de `oneshot` huérfanos, guarda `HTTP 499`, inspección de errores en `HTTP 200`, `max_trusted_cooldown`, `session_id` sticky, keepalive SSE en `<think>`, `session-profile-freeze`, catálogo embebido `models.dev`, memoria FTS5 en 3 capas estilo Engram, `/undo`/`/redo` sincronizado con guarda `tooBroad`, techo de `20,000` tokens de personalización y Generative UI nativa básica con **widgets nativos de `iced` + `iced::widget::canvas`** (`features = ["canvas", "wgpu", "tiny-skia"]`, sin `svg`/`resvg` ni WebView).
  4. **Descartes explícitos para proteger `< 40 MB` RAM y `ADR-003`:** Se descartan **`wry`/WebView2/WebKitGTK**, **`rquickjs`**, lanzar **Node.js por pestaña**, dependencia obligatoria de **`tmux` externo** y polling por `capture-pane` + SHA-256, **`libghostty-vt`** en Zig (añade segundo toolchain en CI), fondos de video / reproductor Python (150 MB) y plugins dinámicos `.dll`/`.so`.
- **Consecuencias:** ARCcode adopta el estado del arte real de orquestación Multi-CLI y resiliencia de proxies/sesiones manteniendo intactos los 19 crates cerrados de `ADR-003`, el objetivo `< 40 MB` RAM en reposo y un único toolchain 100% Rust (`MSRV 1.91+`).

---

## ADR-012: Descubrimiento Dinámico de Modelos por Proveedor, Caché SQLite y Auto-Curación
- **Estado:** Aceptada (estándar obligatorio para todos los proveedores presentes y futuros).
- **Contexto:** Los proveedores gratuitos agregan, renombran y retiran modelos cada semana o mes (por ejemplo, fijar `gemini-2.5-flash` queda obsoleto frente a `gemini-3.8-flash`, `gemini-3.5-flash-lite`, `gemini-4-*` y los alias auto-actualizables `gemini-flash-latest` / `gemini-flash-lite-latest`). Además, varios endpoints listan modelos no aptos para chat/código (`nano-banana-*`, `*-image`, `*-transcribe*`, `*-tts`, embeddings, `robotics-*`) o modelos exclusivos de pago sin declararlo en `/models`.
- **Decisión:**
  1. **Prohibición de listas fijas obsoletas:** Ningún proveedor (presente o futuro) puede depender de listas fijas de versiones históricas. Al elegir un proveedor, guardar su API key, pulsar refresco manual o iniciar la app en segundo plano (si la caché SQLite supera `6–12` horas), `arccode-runtime` consulta su endpoint oficial vía `reqwest 0.13.5` (`rustls`):
     - **OpenRouter:** `GET https://openrouter.ai/api/v1/models` (incluso sin clave), detectando gratuitos (`pricing.prompt == "0"` y `pricing.completion == "0"`, o sufijo `:free`), `context_length` real y soporte de `tools`.
     - **Google AI Studio:** `GET https://generativelanguage.googleapis.com/v1beta/models`, filtrando modelos con `generateContent` y leyendo `inputTokenLimit` / `outputTokenLimit`.
     - **Cerebras:** `GET https://api.cerebras.ai/v1/models` con clave guardada.
     - **Ollama:** `GET <base_url>/api/tags` para listar los modelos instalados localmente.
  2. **Cero modelos fantasma — Prioridad Live -> Caché SQLite real -> Vacío (`0` modelos):** Si hay conectividad y credenciales válidas (o Ollama local activo), manda el catálogo real descubierto en vivo; si no hay conexión, se sirve únicamente la última caché devuelta por esa API real en `arccode.db` (`provider_models_cache`); si nunca se consultó con éxito, el proveedor no tiene clave o Ollama no está instalado, la lista queda en **`0` modelos** con un aviso humano claro (jamás se inyectan modelos inventados ni se agregan proveedores sin configurar al `Combo Auto`).
  3. **Filtro inteligente por modalidad, generación y orden real:** Por defecto el selector excluye modelos no aptos para chat/código (`*-image`, `nano-banana-*`, `*-transcribe*`, TTS, embeddings, `robotics-*`, `deep-research-*`, `*-customtools`, `gemini-omni-*`), snapshots fechados y generaciones antiguas (`gemini-2.5-*`, `gemini-3-flash-preview`, `gemini-3.1-*-preview`) cuando existen versiones recientes, ordenando primero los alias recomendados (`gemini-flash-latest`, `gemini-flash-lite-latest`, `gemini-pro-latest`, `openrouter/free`) y luego por generación descendente (`gemini-4-*` -> `gemini-3.8-*` -> `gemini-3.5-*` -> `gemma-4-*`). El filtro **"Solo gratuitos disponibles"** permanece activo por defecto.
  4. **Validación universal de `20 s`, degradación con `✕` y auto-curación en combos:** Al configurar una clave o refrescar catálogos, `arccode-runtime` ejecuta una sonda ligera universal (`max_tokens: 1` / `maxOutputTokens: 1`, concurrencia `3`, timeout estricto de **`20 s`**) sobre **todos** los modelos filtrados de cualquier proveedor (`OpenRouter`, `Google AI Studio`, `Cerebras`, `Ollama` y futuros adaptadores):
     - Si responde `200 OK`, se persiste como `✓ Gratis` (`VerifiedFree`) para esa huella FNV-1a de clave.
     - Si responde `402`, `403` de facturación o cuota gratuita `0` (`limit: 0`, `billing required`), se persiste en `model_paid_overrides` (`Solo pago`), se oculta del filtro gratuito sin desactivar la cuenta y no vuelve a elegirse hasta que cambie la clave o el usuario fuerce refresco.
     - Si excede `20 s` (`Timeout 20s`), falla con `429`, `400 Solo tools` (modelos que exigen `tools` no vacíos) o `5xx`, o falla en un turno real, se marca con **`✕ <motivo>`** rojo, se mueve al fondo de los selectores y se excluye de `Combo Auto` hasta un refresco manual. Todos los mensajes de error se sanean antes de mostrarse (`sanitize_provider_error_text` + `SecretRedactor`). Si un combo apunta a un modelo retirado o movido a pago, la UI avisa en español y ofrece sustituirlo automáticamente.
- **Consecuencias:** Cero modelos obsoletos embebidos, adaptación automática a lanzamientos semanales de proveedores sin recompilar ni añadir crates fuera de `ADR-003`, y resiliencia real en cuentas gratuitas.
