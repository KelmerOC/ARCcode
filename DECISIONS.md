# DECISIONS.md — Registro de Decisiones Arquitectónicas (ADR)

> **Proyecto:** **ARCcode**  
> **Estado:** Decisiones base aprobadas y auditadas en Fase 5 (`High` + `Neon`) — **2026-12-15**; enmendadas para el pivote **Opción 1 (Arquitectura Híbrida Desacoplada con Herdr)** sujeto al **Gate Go/No-Go de Fase 1 en Windows real** — **2026-12-16** (ver [`docs/architecture/arccode-herdr-blueprint.md`](docs/architecture/arccode-herdr-blueprint.md))  
> **Regla:** Ninguna dependencia externa nueva ni cambio de frontera entre crates puede introducirse sin añadir o enmendar un ADR en este archivo.

---

## ADR-001: Identidad y Nombre del Proyecto (`ARCcode`)
- **Estado:** Aceptada.
- **Contexto:** Se evaluaron cuatro nombres candidatos (`freecode`, `llmcode`, `freellmcode`, `ARCcode`).
- **Decisión:** Adoptar **`ARCcode`** como nombre provisional y definitivo a largo plazo (binario `arccode`, espacio de crates `arccode-*`).
- **Alternativas descartadas:** `freecode` colisiona en marca y búsqueda con *freeCodeCamp* y encasilla la app como exclusivamente gratuita; `llmcode` y `freellmcode` atan el producto a la jerga temporal "LLM" y pierden coherencia cuando se combinan modelos locales, CLIs externos o cuentas BYOK.
- **Consecuencias:** Nombre breve, neutro respecto al modelo de negocio (gratuito, local o BYOK), evocador de *Agentic Routing & Control*.

---

## ADR-002: Lenguaje Único Rust en el Núcleo (`MSRV 1.91+`) y Arquitectura Híbrida Desacoplada (Opción 1 + Plan B)
- **Estado:** Enmendada (2026-12-16, pivote Fase 0/1; ver `docs/architecture/arccode-herdr-blueprint.md`).
- **Contexto:** La implementación previa con `iced = "0.14.0"` mostró conflicto estructural en Windows real: `wgpu` DX12 consume `182.52 MB` WS (`219.53 MB` Private), forzando `tiny-skia` en CPU (`29.82 MB` WS) que generó retraso severo al teclear, arranque lento de PowerShell y pérdida de entorno/herramientas preinstaladas (`opencode`).
- **Decisión:**
  - **Núcleo 100% Rust (`MSRV 1.91+`, fijado en `rust-toolchain.toml`):** Todo el motor inteligente (`arccode-core`, `arccode-storage`, `arccode-runtime`, `arccode-voice` y el futuro servicio local `arccode-daemon`) permanece en Rust puro sin runtimes Node/Python/Electron embebidos.
  - **Capa visual y de terminales — Opción 1 (sujeta a Gate Go/No-Go en Fase 1 sobre Windows real):** Adoptar los binarios oficiales sin fork de **`herdr-core`** (`hc`, ConPTY + `libghostty-vt`, Apache-2.0) y **`herdr-app`** (GUI GPU nativo **GPUI** + `herdr-shell`, Apache-2.0) en entorno aislado (`HERDR_APP_HOME`, `DO_NOT_TRACK=1`, excluyendo `defaults/mods/win98/fonts/` `CC-BY-SA-3.0`), presentando una única interfaz **ARCcode AGY** mediante `layouts/arccode.json` + `mods/arccode-*`.
  - **Plan B en Dos Niveles:**
    - *Plan B-1:* Si `herdr-core` pasa el Gate pero `herdr-app` falla (`#2007` QuickJS `SIGABRT`, IME o RAM/GPU), reemplazar únicamente `herdr-app` por un cliente GPU 100% Rust conectado a `herdr-core`.
    - *Plan B-2:* Si `herdr-core` falla el Gate en Windows (`#661`, `#638`, dependencia `sh` o latencia en `pwsh`), mantener ARCcode 100% Rust independiente (con `conpty.dll` + cliente GPU nativo corrigiendo las 5 causas raíz auditadas) e interoperabilidad selectiva Herdr (`OSC 7501/7577`, `themes/*.json`).
- **Consecuencias:** Se resuelve la latencia de terminal/escritura mediante GPU nativa y `conpty.dll` sin reescribir desde cero el motor de terminales, manteniendo el núcleo de ARCcode 100% Rust y desacoplado.

---

## ADR-003: Lista Mínima Cerrada de Crates y Binarios Externos Aprobados
- **Estado:** Enmendada (2026-12-16, mantiene lista cerrada de crates Rust y añade binarios oficiales Herdr Apache-2.0).
- **Contexto:** Evitar saturación de librerías, versiones pre-release o dependencias C/OpenSSL problemáticas en cross-compile, incorporando de forma controlada los binarios release oficiales de Herdr sin obligar a compilar GPUI/`libghostty-vt` (Zig `0.16.0` + Rust `1.95.0`) dentro del workspace de ARCcode.
- **Decisión:**
  1. Fijar exclusivamente los siguientes 19 crates/componentes Rust con versión estable verificada en `crates.io` en `Cargo.toml` (permitiendo los 5 crates internos actuales más el futuro crate interno `arccode-daemon`; `arccode-core` permanece estrictamente limitado a `serde` y `serde_json` sin I/O):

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

  2. **Componentes binarios externos oficiales aprobados (sin fork de fuente en el workspace Rust):**

| Componente externo | Licencia verificada | Uso aprobado y restricciones obligatorias |
| :--- | :--- | :--- |
| **`herdr-core` (`hc`)** | **Apache-2.0** (incluye `conpty\conpty.dll` y `libghostty-vt` MIT) | Daemon/Holder de terminales y sesiones ejecutado en carpeta/sesión aislada. Verificar `schema/released.openrpc.json` antes de actualizar. |
| **`herdr-app`** | **Apache-2.0** (+ 3 crates `MPL-2.0` sin modificar) | Cliente GUI GPU nativo (**GPUI** + `herdr-shell`) ejecutado con `HERDR_APP_HOME` aislado, `DO_NOT_TRACK=1`, `"telemetry": false` y **excluyendo obligatoriamente `defaults/mods/win98/fonts/` (`CC-BY-SA-3.0`)**. |

- **Consecuencias:** Cero dependencias pre-release (como `ort 2.0.0-rc.x`), compilación predecible de los crates Rust de ARCcode con `+stable-x86_64-pc-windows-gnu` (MSRV `1.91+`) y ausencia total de activos `CC-BY-SA-3.0` o GPL en distribución.

---

## ADR-004: Formato Único JSON con `schema_version` y Migradores (Coexistencia Herdr)
- **Estado:** Enmendada (2026-12-16).
- **Contexto:** Se requiere compatibilidad hacia delante/atrás al actualizar versiones de ARCcode sin perder ajustes, combos, temas ni atajos, manteniendo el mínimo de librerías en `arccode-core`/`arccode-storage`, mientras `herdr-core` y `herdr-app` utilizan sus propios archivos de configuración aislados en `HERDR_APP_HOME`.
- **Decisión:** Usar JSON exclusivamente (`serde_json 1.0.157`) con campo obligatorio `"schema_version": 1` en todos los archivos persistidos propios de ARCcode (`settings.json`, `combos.json`, `keybindings.json`, `themes/*.json`, `mcps.json`, `skills-manifest.json`, `arccode-backup.json`). Antes de migrar, `arccode-storage` crea copia `.bak`, ejecuta migradores puros encadenados (`v1 -> v2 -> ...`) y preserva `extra_fields` desconocidos. Los archivos nativos de Herdr (`config.toml` de `herdr-core`, `layouts/*.json`, `keys.json`, `themes/*.json` en `HERDR_APP_HOME`) permanecen encapsulados en su directorio aislado sin introducir crates TOML/YAML dentro de `arccode-core`.
- **Consecuencias:** Se evita añadir parsers extra en el núcleo de ARCcode y se garantizan migraciones deterministas y reversibles sin conflictos con Herdr.

---

## ADR-005: Servicio Local Desacoplado (`arccode-daemon`) Autenticado por Sesión
- **Estado:** Enmendada (2026-12-16).
- **Contexto:** La arquitectura monolítica con bucle de comandos serial en un solo proceso acopló el renderizado UI con llamadas HTTP/sonda (`20 s`) y bloqueó la apertura de terminales. Al integrar `herdr-app`/`herdr-core` (Opción 1) o un cliente GPU desacoplado (Plan B-1), el motor inteligente de ARCcode debe operar como servicio local independiente.
- **Decisión:** Evolucionar desde la comunicación `tokio::sync::mpsc` hacia un servicio local **`arccode-daemon`** (100% Rust) que expone una API local en `127.0.0.1` / Named Pipe autenticada con un **token efímero de sesión**, ejecutando tareas largas (descubrimiento, sondas, LLM, MCP, mediador) fuera del hilo de despacho de eventos UI. Los secretos en `keyring` permanecen aislados exclusivamente dentro de `arccode-daemon` y nunca se exponen a `herdr-app` ni a mods JS.
- **Consecuencias:** UI y terminales fluidas sin bloqueos Head-of-Line, compatibilidad directa con `mods/arccode-*` o clientes GPU nativos, y frontera de seguridad estricta para secretos.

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

## ADR-007: Mediación Paralela de 6 Recursos, Sandbox Multi-SO, Preservación de Entorno CLI y Proxy `axum`
- **Estado:** Enmendada (2026-12-16).
- **Contexto:** Evitar colisiones entre agentes paralelos, evitar deadlocks de *advisory file locks*, proteger `~/.ssh`/`~/.aws` sin romper configuraciones, modelos, MCPs ni sesiones OAuth reales de CLIs externos (`opencode`, `claude`, `codex`, `gemini`) en Windows, y permitir rollback granular por agente.
- **Decisión:**
  - **Mediador de 6 recursos:** Git Worktrees externos (o *shadow git* externo en `data_local_dir/checkpoints/<project_hash>/` si no hay `.git`), cola serializada para `index.lock`, mutex por lockfile dentro del worktree, tabla SQLite `port_leases`, semáforo por preset de consumo y watcher `notify 9.0.0` + `FNV-1a 64-bit/len/mtime` que pausa al agente y bloquea `GIT_Q` ante ediciones externas del usuario (coordinado con los worktrees de Herdr sin duplicar locks).
  - **Separación estricta de entorno (Sandbox no interactivo vs Shells/CLIs de usuario):**
    - Subprocesos sandboxed no interactivos de herramientas nativas pueden aplicar scrubbing estricto, Job Objects / Restricted Token en Windows, Seatbelt en macOS y `bwrap` + Landlock LSM en Linux.
    - Shells interactivos (`pwsh`/`powershell`) y CLIs preinstalados del usuario (`opencode`, `claude`, `codex`, `gemini`) **prohíben `env_clear()`**, conservan íntegro su entorno Windows (`USERPROFILE`, `APPDATA`, `LOCALAPPDATA`, `XDG_*`, `PATH`, `PSModulePath`, DPAPI/ACLs y variables override de configuración) y **nunca** reciben las API keys del `keyring` de ARCcode (evitando tanto fuga de secretos como anulación silenciosa de suscripciones OAuth).
  - **OAuth y Proxy opt-in:** Proxy local multi-protocolo (`axum 0.8.9`: `/v1/chat/completions`, `/v1/responses`, `/v1/messages`) estrictamente **opt-in**; solo cuando el usuario lo solicita explícitamente se inyecta un `ARCCODE_PROXY_TOKEN` efímero (`session_token`) + `*_BASE_URL` en `127.0.0.1`.
- **Consecuencias:** Compatibilidad real con los CLIs externos y PowerShell del usuario en Windows sin exponer secretos del `keyring` ni corromper repositorios con o sin `.git`.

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

## ADR-011: Integración Desacoplada con Herdr y Orquestación Híbrida Multi-CLI
- **Estado:** Enmendada (2026-12-16, pivote Opción 1 sujeto a Gate Go/No-Go de Fase 1).
- **Contexto:** La auditoría inicial (`docs/research/research-github-top10-and-multicli.md`) solo inspeccionó Herdr Gen 1 (`herdrdev/herdr` TUI) y descartó embeber `libghostty-vt` por requerir Zig en el workspace Rust. La auditoría actualizada (2026-12-16, [`docs/architecture/arccode-herdr-blueprint.md`](docs/architecture/arccode-herdr-blueprint.md)) verificó Herdr Gen 2 (`herdr-core` v0.1.23 + `herdr-app` v0.1.21, Apache-2.0), su soporte nativo con `conpty.dll` + `CreateEnvironmentBlock` + GPUI, y su ecosistema activo de mods/layouts/temas.
- **Decisión:**
  1. **Integración desacoplada por binarios oficiales sin fork (Opción 1, validada en Fase 1):** Delegar sesiones, PTY/ConPTY, `libghostty-vt`, composición GPU y compatibilidad de mods/layouts/temas a `herdr-core` + `herdr-app` mediante `layouts/arccode.json` + `mods/arccode-*` comunicándose con `arccode-daemon` (100% Rust).
  2. **Puente Híbrido de Detección Multi-CLI:** Combinar **OSC 7501** nativo de `herdr-core` con el **DSL declarativo sin regex en JSON** (`arccode-core/src/agent_detect.rs`) + protocolo abierto **`--seq` monotónico** para CLIs sin soporte OSC 7501 (cubriendo `herdr-core#42`), más `PendingIdleConfirmation` (3×100 ms, tope 700 ms), `IdleScreenScanSkipInput`, `AgentJobTracker`, guarda `ARCCODE_ENV=1`, pausa `100 ms` pre-`Enter` / verificación post-envío (mitigación `herdr-core#661`/`#8`), diffs lazy en 2 niveles (`numstat` -> `gix`) y preferencia por `opencode serve` headless cuando esté disponible.
  3. **Prohibición de hooks shell por cada tool call:** Se mantiene la prohibición de hooks shell en `PreToolUse`/`PostToolUse`/`Stop`; los hooks nativos se limitan a `SessionStart` cuando aplique.
  4. **Seguridad de mods JS y rescate de activos ARCcode:** Los mods comunitarios `herdr-mod` son código JS sin sandbox (`docs/security.md`), por lo que permanecen **desactivados por defecto** y requieren revisión/aprobación humana sin acceso al `keyring` de `arccode-daemon`. Se mantienen todos los rescates de estabilidad de `arccode-core`/`arccode-storage`/`arccode-runtime` (`Build`/`Plan`, `Ink Nudge` WCAG AA, `CREATE_NO_WINDOW`, evicción real de compactación, `HTTP 499`, `max_trusted_cooldown`, `session_id` sticky, `session-profile-freeze`, memoria FTS5 Engram, `/undo`/`/redo` + `tooBroad`). Se mantienen descartados Electron/WebView2/WebKitGTK y plugins binarios `.dll`/`.so`.
- **Consecuencias:** ARCcode obtiene terminal GPU rápida, PowerShell y ecosistema Herdr sin mantener un fork ni introducir Zig en la compilación Rust de ARCcode, conservando ruta inmediata hacia Plan B-1 o Plan B-2 si el Gate de Fase 1 lo exige.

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
