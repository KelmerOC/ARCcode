# Investigación Factual: Herdr (`herdrdev`)

> **Fecha de verificación:** Diciembre de 2026  
> **Alcance:** Hallazgos verificados sobre repositorios, licencias, arquitectura interna, APIs, ecosistema comunitario, issues abiertos y comportamiento empírico observado en Windows 11.

---

## 1. Repositorios Reales y Generaciones Activas

La organización `herdrdev` mantiene dos líneas activas en paralelo:

| Línea / Repositorio | Versión verificada | Stack principal | Rol real |
| :--- | :--- | :--- | :--- |
| **Gen 1 — `herdrdev/herdr`** *(antes `ogulcancelik/herdr`)* | `v0.9.5` estable (`2026-10-14`), preview `2026-12-05` (~55.5k ★) | Rust Edition 2021, `ratatui 0.30`, `crossterm 0.29`, `portable-pty` vendored `=0.9.0`, `interprocess 2.4.2`, `bincode 2`, `crates/ghostty-vt` | Multiplexor TUI monolítico + daemon. En Windows su soporte figura como preview / no soportado para funciones clave (`windows-beta.mdx`). Cliente web hermano: `kcosr/herdr-web`. |
| **Gen 2 Core — `herdrdev/herdr-core`** | `v0.1.23` (`2026-12-01`, push `2026-12-14`, binario `hc`, 1,245 ★) | Rust Edition 2024 (CI: Rust `1.95.0` + Zig `0.16.0`), `windows-sys 0.61` + `libc` (cero `portable-pty`), `libghostty-vt` | Daemon de terminal headless agnóstico de agente (*"Core draws nothing"*). |
| **Gen 2 App — `herdrdev/herdr-app`** | `v0.1.21` (`2026-12-08`, push `2026-12-11`, 4,172 ★) | Rust Edition 2024 (CI: Rust `1.95.0` + Zig `0.16.0`), GPUI (`gpui-pre =0.3.14` + 8 forks vendored en `vendor/gpui-pre*`, `vendor/gpui-kit`, `vendor/quickjs-jit-runtime`, `vendor/zed-xim`), `ghostty-sys`, `herdr-shell` `v0.7.1` (`quickjs-jit` + LLRT stdlib) | GUI nativa GPU conectada a `herdr-core`, scriptable mediante mods JS, layouts JSON y temas JSON. |
| **Gen 2 Ejemplos — `herdrdev/herdr-layout-examples`** | Push `2026-11-01` (43 ★) | JSON / JS / `RECIPE.md` | Ejemplos oficiales de layouts y recetas. |

*(Nota: `herdr-nix` figura en GitHub como `NOASSERTION`).*

---

## 2. Licencias, Excepción `win98`, Marcas y Políticas de Contribución

- **Licencia principal:** **Apache License 2.0** en los cuatro repositorios de código (`herdr/LICENSE`, `herdr-core/LICENSE`, `herdr-app/LICENSE`, `herdr-layout-examples/LICENSE` y todos sus `Cargo.toml`).
- **Auditoría de dependencias (`deny.toml`, `THIRD-PARTY-NOTICES`, `licenses/inventory.json`):**
  - `herdr-core/deny.toml`: admite exclusivamente licencias permisivas (`Apache-2.0`, `MIT`, `BSD-2-Clause`, `BSD-3-Clause`, `ISC`, `Unicode-3.0`, `Unlicense`, `Zlib`, `CDLA-Permissive-2.0`). Incluye `libghostty-vt` (MIT) y stdlib/musl de Zig (MIT). Cero dependencias GPL, AGPL, MPL o BSL.
  - `herdr-app/deny.toml` + `THIRD-PARTY-NOTICES` + `licenses/inventory.json`: base permisiva (`gpui-pre` Apache-2.0, `quickjs-jit` MIT, `ghostty` MIT) + **3 crates `MPL-2.0` sin modificar** (`cbindgen 0.28.0` solo en build, `dwrote 0.11.5` DirectWrite en Windows, `option-ext 0.2.0`) + **excepción de fuentes pixel `CC-BY-SA-3.0` ubicadas únicamente dentro del mod opcional `defaults/mods/win98/fonts/`**. Cero dependencias GPL, AGPL o BSL.
- **Marcas (`Apache-2.0 §6`):** No existe `TRADEMARK.md` ni CLA separado. Conforme a Apache-2.0 §6, no se concede derecho de uso sobre la marca "Herdr" para sugerir aval (`assets/logo.svg` es Apache-2.0; los iconos de Simple Icons pertenecen a sus titulares).
- **Políticas `CONTRIBUTING.md`:**
  - `herdr/CONTRIBUTING.md`: cierra automáticamente PRs no solicitados (restringido a `.github/APPROVED_CONTRIBUTORS`).
  - `herdr-core/CONTRIBUTING.md`: rechaza integraciones específicas por agente o *screen-scraping*.
  - `herdr-app/CONTRIBUTING.md`: rechaza PRs de funcionalidades implementables como mods y protege `api/released/` frente a rupturas.

---

## 3. Telemetría y Actualizaciones (`herdr-app`)

- **Telemetría:** Los binarios release oficiales de `herdr-app` activan telemetría de uso por defecto hacia `telemetry.herdr.dev`. Se desactiva con la variable de entorno `DO_NOT_TRACK=1` o con `"telemetry": false` en `settings.json` (al compilar desde fuente viene desactivada por defecto).
- **Actualizaciones:** Auto-updater verificado por SHA-256 (sin firma criptográfica independiente en el manifiesto), desactivable con `"updates": "off"` en `settings.json`.

---

## 4. Arquitectura Interna, Protocolos y Detección de Agentes

### 4.1 Generación 2 (`herdr-core` + `herdr-app`)

1. **Separación en 3 capas Holder / Core / Client (`herdr-core/src/holder.rs`, `src/server.rs`):**
   - El proceso **Holder** posee los descriptores/handles PTY y bombea I/O (hilo de entrada por terminal + buffer circular de ~1 MiB), sin realizar parsing VT ni aplicar políticas.
   - Si el proceso **Core** cae o se actualiza (`hc update`), reinicia el Core automáticamente manteniendo vivos los PTYs y sesiones activas.
2. **Terminal sin `portable-pty` + `libghostty-vt`:**
   - `herdr-core` usa directamente `windows-sys 0.61` en Windows y `libc` en Unix, acoplado a `crates/ghostty-vt` (`libghostty-vt`).
3. **IPC y Protocolo (`schema/README.md`, `hc.openrpc.json`, `schema/released.openrpc.json`):**
   - Transporte: **Named Pipe** con ACL de usuario + `SYSTEM` y etiqueta de integridad en Windows; socket Unix en macOS/Linux; SSH vía `hc connect`; además incluye `iroh 1.5.0` / `noq 1.5.0` (QUIC/P2P), `hyper 1` y `rustls` (`aws-lc-rs`).
   - Protocolo: **JSON-RPC 2.0** (líneas NDJSON o **modo binario enmarcado** con canales, control de flujo por crédito de `256 KiB`, respaldo de repintado `4 MiB`, `SIZE_CONTROL` y `AUTOMATIC_INPUT`), versionado contra `schema/released.openrpc.json` *(estado: preview, protocolo gen 1)*.
4. **Persistencia y Señales en `herdr-core`:**
   - Persiste registros de terminal, pantallas guardadas (`restore_screen`), documentos JSON opacos versionados (`doc.get`/`doc.set`, `<= 1 MiB`, `docs.json` atómico donde `herdr-app` guarda espacios/pestañas/splits) e historiales en disco sin cifrado.
   - **OSC 7501:** único mecanismo nativo de detección de estados en `herdr-core` (`working`, `blocked`, `done`, `idle`, `error` + contador de turnos + sondeo de proceso en primer plano a ~2 Hz).
   - **OSC 7577:** reanudación de programas (soportado por `pi`; el resto recupera shell en el último `cwd`).

### 4.2 Mecánicas Documentadas de Generación 1 (`herdrdev/herdr` `v0.9.5`)

- **Persistencia y *Live Handoff* (`src/server/handoff.rs`, `src/persist/`):** `ctrl+b q` desadjunta sin detener agentes; `session.json` + hasta 48 snapshots (`session-snapshots/`) + `session-history.json` + `resume_agents_on_restore`; `herdr update --handoff` transfiere FDs/PTYs en caliente (lotes de 64 panes en Unix).
- **Motor híbrido de detección de estados (`src/pane/agent_detection.rs`, `src/pane/osc.rs`, `distribution/agent-detection/*.toml`):**
  - Clasifica paneles en `working`, `blocked`, `done` (no visto por `completion_seq`), `idle` o `unknown` con rollup jerárquico `Pane -> Tab -> Workspace`.
  - Combina manifiestos declarativos por regiones de pantalla para 18+ CLIs (`claude`, `codex`, `opencode`, `gemini`, `antigravity`, `cline`, `kimi`, etc.), secuencias OSC (`osc_title`/`osc_progress`) y protocolo abierto *Self-Reporting* (`pane report-agent --seq <N>` monotónico, `pane report-agent-session` con `resume_argv` validado `<= 64` args / `<= 8 KiB`, `pane release-agent`).
  - Mecanismos anti-parpadeo y bajo consumo: confirmación diferida antes de pasar a `Idle`/`Done`, omisión de escaneo cuando `Idle` no cambia de contenido y `AgentJobTracker` `(pid, start_token)` (`src/pane/background_agent.rs`) resistente a `Ctrl+Z` y reciclaje de PID.
  - Diagnóstico: `herdr agent explain <target> --json` explica qué regla del manifiesto determinó el estado.
- **Eliminación de hooks por tool call (`src/integration/claude_settings.rs`):** `HOOK_REMOVALS` eliminó expresamente los hooks shell `PreToolUse`, `PostToolUse`, `PermissionRequest`, `UserPromptSubmit`, `Stop` y `SessionEnd` en Claude Code, manteniendo únicamente `SessionStart` para capturar `session_id` y `transcript_path`.
- **Variables anti-anidamiento y orquestación:** cada panel recibe `HERDR_ENV=1`, `HERDR_PANE_ID`, `HERDR_BIN_PATH`, `HERDR_SOCKET_PATH`; CLI expone `pane split`, `agent start`, `agent prompt ... --wait`, `agent wait --until blocked|done`, `agent read --source recent-unwrapped` (incluye lectura de *Alternate Screen* mediante scroll virtual en `alt_screen_read.rs`).
- **Federación SSH (`src/remote/`):** `herdr machine add` usa `ControlMaster`/`ControlPersist 600` + `-C`, `surface_interest` (transmite solo la pantalla visible), `health_check` y `SSH_AUTH_SOCK`.
- **Plugins y Worktrees:** `herdr-plugin.toml` (acciones, hooks como `worktree.created`, paneles `overlay`/`popup`/`split`/`tab`/`zoomed`, `link_handlers`); `worktree.rs` crea ramas `worktree/<adj>-<noun>-<hex>` con validación estricta de `.git`.

---

## 5. APIs, Mods, Layouts, Temas y Seguridad (`herdr-app` `v0.1.21`)

- **Rutas y *hot-reload*:** lee `~/.config/herdr-app/` o la ruta definida en `HERDR_APP_HOME`.
- **`crates/herdr-shell` (`v0.7.1`):** embebe `quickjs-jit` + LLRT stdlib. Todo el cromo por defecto (`defaults/mods/*`: `agents`, `spaces`, `tabs`, `pane`, `files`, `changes`, `worktree`, `peek`, `picker`, `prompt`, `toast`, `workspace-chrome`, `win98`) es JavaScript que describe **elementos GPUI nativos** (`div()`, flex, `.on_click`) vía bindings `gpui-kit`, sin DOM, HTML ni CSS.
- **CLI de control:** `herdr-app ls`, `herdr-app status`, `herdr-app commands`, `herdr-app shot`, `herdr-app check <dir>`.
- **Esquemas de personalización:**
  - `layouts/<nombre>.json`: árbol de ventanas/paneles y ocultación de cromo (`workspace-chrome`, `spaces`, `tabs`). El nodo raíz va directamente en la raíz del JSON (`{"id":"root","type":"column",...}`), **sin** envoltorio `"root": {...}`.
  - `mods/<nombre>/`: `main.js`, `link.js`, `mod.json` (`place`, `size`, `focusable`, entradas de paleta).
  - `themes/<nombre>.json`: `{ background, foreground, selection, cursor?, ansi: [16], colors? }`.
  - `keys.json`: atajos tipados + escape irrenunciable `ctrl-alt-shift-escape`.
- **Ecosistema comunitario (GitHub Topics verificados en diciembre de 2026):**
  - `herdr-plugin`: `2,370+` repositorios.
  - `herdr-mod`: `1,460+` repositorios.
  - `herdr-layout`: `876+` repositorios.
  - `herdr-theme`: `35+` repositorios.
  - Formato comunitario habitual de distribución: `RECIPE.md` + `preview.png`.
- **Modelo real de seguridad (`docs/security.md`):** los mods JS de `herdr-app` son **código de confianza sin sandbox**: poseen acceso completo a `exec`, red, lectura/escritura de archivos del usuario y control total de `hc`.

---

## 6. Soporte Windows, Issues Abiertos y Comportamientos Observados

### 6.1 Implementación Windows en `herdr-core` / `herdr-app`
- **Plataformas:** Windows 10 (1803+) / 11 **x64 GA**; hospedaje nativo **WSL** añadido en `herdr-app v0.1.19` (`2026-12-03`); sin instalador Windows ARM64 (`herdr-app#115`).
- **ConPTY (`herdr-core/src/platform/windows_pty.rs`):** empaqueta `conpty\conpty.dll` + `OpenConsole.exe` (`LoadLibraryW`, fallback a `kernel32.dll`) porque el ConPTY integrado de Windows descarta secuencias Kitty Keyboard y escapes críticos; usa `Win32_System_JobObjects`, rastrea `CSI ?9001h/l` (`win32-input-mode`) e incluye un parche `HERDR:` en `gpui-pre-windows` para teclas muertas.
- **Entorno (`herdr-core/src/platform/windows_env.rs`):** shell por defecto `pwsh.exe` si existe en `PATH`, si no `powershell.exe` (configurable en `%APPDATA%\herdr-core\config.toml`). Desde `v0.1.23`, llama a Win32 `CreateEnvironmentBlock` + `ExpandEnvironmentStringsForUserW` sobre el token del usuario para reconstruir el entorno sin heredar `CLAUDE_CODE_*`.
- **Requisito documentado en README de `herdr-core`:** las plantillas y comandos con comillas en Windows **requieren `sh` en `PATH`** (por ejemplo, Git for Windows).

### 6.2 Issues Abiertos y Resueltos Verificados (Diciembre 2026)
- **`herdr-core` (abiertos):**
  - `#661` y `#8`: `hc send` / ráfagas de pegado + `Enter` diferido se atascan o dejan prompts de Codex sin enviar en Windows.
  - `#650`: reanudación tras reinicio rota para CLIs instalados con `mise` (como `agy`).
  - `#638`: procesos hijos de Git Bash quedan suspendidos fuera del Job Object al cerrar la terminal.
  - `#633`: trampolín `uv` cambia `cwd` a `%TEMP%`, nombrando el espacio `"Temp"`.
  - `#42`: hooks de agentes sin TTY nunca entregan OSC 7501 al panel.
  - *(Resuelto: `#603` bloqueo inicial en Named Pipe).*
- **`herdr-app` (abiertos):**
  - `#2007`: crash `SIGABRT` en QuickJS al destruir el runtime de un mod.
  - `#2005`: fuente fallback cursiva CJK errónea en Windows.
  - `#1988`: IME coreano divide jamos en diálogos `win98`.
  - `#2000`: sin selector por pestaña de shell/admin en Windows.
  - `#115`: sin ARM64 Windows.
  - `#305`: sin eco local en SSH.
  - *(Resueltos: `#379` lag de estado 500 ms, `#720` env de `exec` sin `APPDATA`/`LOCALAPPDATA`).*
- **`herdr` Gen 1 TUI (no soportado en Windows):** `#6087` (`ERROR_PRIVILEGE_NOT_HELD`/1314), `#6463` (ventanas de consola parpadeantes en SSH), `#6454` (Access Denied al auto-actualizar), `#6391` (texto tecleado cae en medio del output de `pwsh` tras resize).

### 6.3 Comportamientos Empíricos Observados en Windows 11 (`herdr-core v0.1.23` + `herdr-app v0.1.21`)

Pruebas realizadas en Windows 11 Home 25H2 x64 con `herdr-core v0.1.23` (`sha256: 453e31fdb4827b087ae0e8e596e73882fe66be0d6c9e9d27afe4a90f8b31d723`) y `herdr-app v0.1.21` (`sha256: f3aa46d831b820315c5df0a07be39cbe7e88adbc0c5fbd648ab3c357806621f1`):

1. **Dependencia estricta de `PATH` y comportamiento de `HC_SESSION`:** cuando `herdr-core.exe` no estaba en `PATH`, `herdr-app` abría ventana pero `herdr-app status` devolvía `"the window did not answer"`. Al anteponer el directorio de `herdr-core` a `PATH`, `herdr-app status` respondió en ~`1.1 s` y conectó a `\\.\pipe\herdr-core-<user>-default.sock` ignorando `HC_SESSION`.
2. **Regeneración automática de `mods/win98/`:** en cada arranque o reinicio, `herdr-app.exe` extrae y regenera `HERDR_APP_HOME/mods/win98/fonts/*.ttf` (`CC-BY-SA-3.0`).
3. **Overlay inicial `frame-welcome`:** en el primer arranque superpone `"Welcome to Herdr BETA"` (`frame-welcome`), requiriendo `overlay.close` con `{ "id": "frame-welcome" }` o inicialización de `seen.json`.
4. **Estabilidad y latencias observadas:**
   - Arranque en frío de `herdr-core` (`hc server start --json`): `176.0–203.1 ms`.
   - Arranque `herdr-app` GPU (`herdr-app status` `rc=0`): `1,135.2 ms` (reinicios: `1,225.5`, `1,095.8`, `1,046.4 ms`).
   - `10/10` hot-reloads consecutivos (`failures=0`) y `3/3` reinicios limpios (`app.quit`, `exit_code=0`) sin crashes `SIGABRT` (`#2007`).
   - `hc send` multilínea (`1,261` caracteres a `pwsh`): `188.8 ms`, `first_enter_ok=True`.
   - `hc kill` + 2 s tras lanzar `opencode` y Git Bash (`sleep 30`): `0` procesos huérfanos (`opencode.exe`, `bash.exe` x2, `sleep.exe` terminados por Job Object).
   - RAM medida: `150.35 MB` WS / `110.36 MB` Priv en reposo (pila Herdr + `OpenConsole`, `+113.03 MB` WS de `pwsh` = `263.38 MB` WS total); `159.78 MB` WS / `115.85 MB` Priv activo con `pwsh` + `opencode 1.17.18` (`1,146.61 MB` WS total incluyendo `pwsh` x2 y `opencode` `759.61 MB` WS).
