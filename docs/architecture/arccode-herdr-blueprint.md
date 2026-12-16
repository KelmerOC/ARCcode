# Blueprint Arquitectónico Oficial de ARCcode (Fase 0 — Pivote Híbrido con Herdr y Plan B)

> **Proyecto:** **ARCcode** (binario/daemon `arccode`, espacio de crates `arccode-*`)  
> **Repositorio único (Única Fuente de Verdad):** `D:\Test-repos\LlmCode`  
> **Estado de referencia:** Auditoría de código sobre `HEAD` (`be60f23`) + árbol de trabajo con 15 archivos modificados (`+1653/-270` LOC, `91` tests pasando; `84` en `HEAD`), posterior a Fase 2a (`v0.2a.0-sandbox-pty`)  
> **Fecha:** 2026-12-16  
> **Audiencia:** Coordinador, ingenieros Rust/Windows y sesiones futuras dentro de `D:\Test-repos\LlmCode`

---

## 1. Resumen Ejecutivo y Diagnóstico Real de Causas Raíz en Windows

### 1.1 Resumen del Pivote Estratégico

ARCcode nació bajo una arquitectura monolítica 100% Rust en proceso único (`iced 0.14.0` + `portable-pty 0.9.0` + `alacritty_terminal 0.26.0`) priorizando un presupuesto estricto de memoria en reposo (`< 40 MB` RAM). Al validar esa implementación en Windows real durante el cierre de Fase 2a (`v0.2a.0-sandbox-pty`), las mediciones registradas en [`STATUS.md`](../../STATUS.md) y la auditoría técnica del código revelaron un conflicto estructural directo:

- El backend GPU `wgpu` DX12 de `iced` consume **`182.52 MB` Working Set (`219.53 MB` Private)** en reposo, forzando el uso de **`tiny-skia`** (rasterización por CPU, `29.82 MB` WS / `10.91 MB` Private) para cumplir `< 40 MB`.
- Combinado con un pipeline de terminal sin aceleración GPU, invalidación total de caché por carácter y bloqueo serial en `RuntimeEngine`, esa decisión produjo **lag severo al escribir**, **arranque lento de PowerShell** y **pérdida o secuestro del entorno real del usuario** (por ejemplo, `opencode`).
- Adicionalmente, `crates/arccode-runtime/src/engine.rs:1577-1582` fija actualmente `needs_tools: false` en `chat.send`: ARCcode ya posee un motor robusto de descubrimiento de modelos, failover/CIR y almacenamiento externo (`20,861` LOC entre `core`, `storage`, `runtime` y `voice`), pero **aún no tiene un bucle nativo de herramientas de agente de código** ni una capa de terminal GPU madura para Windows.

El pivote estratégico adopta una **Arquitectura Híbrida Desacoplada (Opción 1)** como vía principal, protegida por un **Plan B en Dos Niveles** validado mediante un *Gate* objetivo en Windows real durante la **Fase 1**:

1. **Separar el motor inteligente de ARCcode (`arccode-daemon`, 100% Rust)** —conservando `arccode-core`, `arccode-storage`, `arccode-runtime` y `arccode-voice`— de la capa de terminal y composición visual GPU.
2. **Adoptar `herdr-core` (`hc`) y `herdr-app` sin fork** (licencia Apache-2.0) en su generación 2 (GPUI GPU + `libghostty-vt` + `conpty.dll` local + arquitectura *Holder/Core/Client*), presentando una **única experiencia unificada "ARCcode AGY"** mediante `layouts/arccode.json` + `mods/arccode-*`, manteniendo compatibilidad con el ecosistema comunitario de Herdr sin duplicar barras ni ventanas.
3. **Aislar estrictamente las credenciales y el entorno:** las API keys en `keyring` viven exclusivamente en `arccode-daemon`; los mods JS comunitarios permanecen deshabilitados por defecto y nunca tienen acceso a secretos ni a la carpeta del proyecto del usuario; y las sesiones de PowerShell / CLIs externos (`opencode`, `claude`, `codex`, `gemini`) conservan íntegro el entorno, perfiles y logins OAuth reales de Windows.

---

### 1.2 Diagnóstico Real de Causas Raíz en Windows (Nivel de Código)

*(Nota de trazabilidad: el árbol de trabajo actual contiene 15 archivos modificados sin commit con parches parciales respecto a `HEAD` `be60f23`; en ambos estados persisten cuellos de botella arquitectónicos profundos).*

#### A. Lag al Escribir (Input de Chat y Terminal en Windows)

1. **Rasterización por CPU (`tiny-skia`) por defecto:**
   - En `crates/arccode-ui/src/main.rs:13-24`, `crates/arccode-core/src/schema.rs:14-17` y `crates/arccode-ui/src/app.rs:387`, el arranque fuerza `ICED_BACKEND=tiny-skia` para sostener `< 40 MB` RAM. Cada pulsación de tecla obliga a rasterizar por CPU la ventana completa de `1180×760`.
2. **Invalidación total del `canvas::Cache` en cada tecla:**
   - Incluso con los parches del árbol de trabajo (`crates/arccode-ui/src/widgets/terminal.rs:338`), cada eco de carácter incrementa `content_seq`, lo cual ejecuta `self.terminal_cache.clear()` (`crates/arccode-ui/src/app.rs:624-643`).
   - Como resultado, `TerminalCanvasProgram::draw()` (`crates/arccode-ui/src/widgets/terminal.rs:330-448`) reconstruye y dibuja por CPU **todas las filas** (`batch_row_backgrounds` + `batch_row_text_runs` -> `fill_rectangle` / `fill_text`) por cada letra tecleada. *(En `HEAD` `be60f23` ni siquiera existía `canvas::Cache` ni agrupación por filas: hasta mover el ratón redibujaba celda por celda en CPU).*
3. **Pipeline de 10+ saltos y clonación completa de la cuadrícula:**
   - `build_snapshot()` (`crates/arccode-runtime/src/pty.rs:946-1050`) bloquea `Mutex<Term>`, recorre todas las celdas `rows × cols`, y asigna nuevos `Vec<String>` (`lines`) y `Vec<TerminalStyledRow>` (`styled_rows`) en cada ciclo sucio (con throttle de `12 ms` en `crates/arccode-runtime/src/pty.rs:708-710`), enviándolos por `watch` -> `runtime_bridge_stream` (`crates/arccode-ui/src/app.rs:1844-1865`) -> `futures::channel::mpsc` de `iced` -> `update()` -> `view()` completo. *(En `HEAD`, los snapshots viajaban por un `mpsc` FIFO acotado de 64 elementos con `sleep` incondicional de `16 ms`, generando colas acumulativas bajo ráfagas).*
4. **Doble procesamiento de eventos y asignaciones por tecla en el chat:**
   - `iced::event::listen_with(handle_raw_event)` (`crates/arccode-ui/src/app.rs:1748, 1880-1923`) emite `Message::RawKeyPress` en **cada** `KeyPressed`, incluso mientras se escribe dentro de `text_editor` (`EditorAction` + `RawKeyPress` = **2 pasadas completas de `update`/`view` por tecla**).
   - Peor aún: `handle_raw_key_press()` (`crates/arccode-ui/src/app.rs:1130`) reconstruye `default_bindings(KeyProfile::StandardEditor, os)` (`Vec<KeyBinding>`) en **cada pulsación**, y `clean_chat::view()` (`crates/arccode-ui/src/views/clean_chat.rs:201-222, 291`) re-ejecuta `markdown_view::view_markdown()` (`parse_markdown_blocks`) sobre **todo el historial de mensajes** en cada frame.
5. **Métricas fijas de fuente en la terminal:**
   - `crates/arccode-ui/src/widgets/terminal.rs:19-21` fija `CELL_WIDTH = 7.2` y `CELL_HEIGHT = 15.0` en lugar de consultar las métricas reales de la fuente monoespaciada, añadiendo costo de renderizado subpíxel y desalineación de rejilla.

#### B. Arranque Muy Lento de PowerShell dentro del PTY de ARCcode

1. **Bloqueo serial Head-of-Line (HoL) en `RuntimeEngine` (AÚN SIN CORREGIR):**
   - En `crates/arccode-ui/src/app.rs:1832-1842`, el arranque encola inmediatamente `models.refresh_stale` en `channels.command_rx`, y un **único bucle serial** (`while let Some(cmd) = channels.command_rx.recv().await { engine.handle_command(cmd, &event_tx).await; }`) procesa todos los comandos uno tras otro.
   - Operaciones HTTP largas como `models.refresh_stale` (`crates/arccode-runtime/src/engine.rs:1331-1353`), `models.refresh` (`crates/arccode-runtime/src/engine.rs:1246-1292`) y `models.verify_free` (`crates/arccode-runtime/src/engine.rs:382-727`, con timeout de `20 s` por sonda) bloquean todo el bucle: abrir la terminal (`terminal.toggle`) o lanzar un CLI (`cli.launch_pilot`) queda congelado hasta que terminen las peticiones de red (incluso `PtyDirectHandles` solo actúa *después* de completar el spawn).
2. **Consultas VT ignoradas en `HEAD` y re-dibujo inicial de ConPTY:**
   - En `HEAD` (`be60f23`), `PtyEventProxy::send_event` (`crates/arccode-runtime/src/pty.rs:64-78`) descartaba `TermEvent::ColorRequest` (`OSC 10/11/12`) y `TermEvent::TextAreaSizeRequest` (`CSI 18t`), provocando bloqueos de `2–5+ s` en `pwsh` + PSReadLine y en TUIs como `opencode` esperando respuesta VT hasta agotar timeout.
   - El árbol de trabajo (`crates/arccode-runtime/src/pty.rs:146-163`) ya responde `PtyWrite`, `ColorRequest` y `TextAreaSizeRequest`, pero `portable-pty 0.9.0` sin parches en Windows sigue careciendo de las correcciones ConPTY de Herdr, y `default_interactive_shell()` (`crates/arccode-runtime/src/pty.rs:396-405`) ejecuta `pwsh.exe -NoLogo` (cargando `$PROFILE` completo + init ConPTY + `WindowsJobObject` + debounce inicial de `80 ms` en `crates/arccode-ui/src/app.rs:996-1006`, que fuerza un segundo re-dibujo ConPTY justo tras el arranque).

#### C. Pérdida / Ocultación del Entorno Real del Usuario y Herramientas como OpenCode

1. **Cuatro causas simultáneas en `HEAD` (`be60f23`):**
   - **Limpieza agresiva de entorno:** `crates/arccode-runtime/src/pty.rs:199-201` (`HEAD`) eliminaba las 10 variables de `SCRUBBED_SECRET_ENV_VARS` (`OPENAI_API_KEY`, `ANTHROPIC_API_KEY`, `OPENROUTER_API_KEY`, `GEMINI_API_KEY`, `GOOGLE_API_KEY`, `CEREBRAS_API_KEY`, `GROQ_API_KEY`, `AWS_*`) de todo shell PTY y CLI.
   - **Secuestro forzado hacia proxy roto (`401`):** `crates/arccode-runtime/src/engine.rs:924-953` (`HEAD`) arrancaba incondicionalmente `LocalProxyServer` e inyectaba `OPENAI_BASE_URL` y `ANTHROPIC_BASE_URL` en `opencode` y `claude` **sin inyectar `proxy_server.session_token`** (`arccode-proxy-...`), secuestrando los proveedores configurados de OpenCode y garantizando `401 Unauthorized` en `crates/arccode-runtime/src/proxy_axum.rs:115-120`.
   - **Shell por defecto incorrecto:** `crates/arccode-runtime/src/pty.rs:141-144` (`HEAD`) usaba `cmd.exe` por defecto en Windows, omitiendo perfiles, funciones y módulos de PowerShell.
   - **Reconstrucción desde el Registro de Windows en `portable-pty 0.9.0`:** `CommandBuilder::new()` construye en Windows el entorno base leyendo el Registro (`HKLM`/`HKCU`) en lugar de heredar `std::env::vars_os()`, borrando `PATH`, `PSModulePath`, `XDG_*` y shims activos de la sesión.
2. **Brechas que aún persisten en el árbol de trabajo actual (tras parches):**
   - `crates/arccode-runtime/src/pty.rs:430-455` re-aplica `std::env::vars_os()` **sin llamar antes a `cmd.env_clear()`**; como el mapa de entorno de `portable-pty` en Windows es sensible a mayúsculas (`Path` vs `PATH`, `PSModulePath` vs `PSMODULEPATH`), pueden sobrevivir claves obsoletas del Registro o variables duplicadas con distinto casing.
   - `crates/arccode-runtime/src/engine.rs:988-1007`: cuando el usuario activa `use_arccode_proxy: true`, **sigue sin inyectarse `proxy_server.session_token`**, por lo que el modo proxy opt-in continúa fallando con `401`.
   - `crates/arccode-runtime/src/cli_adapters/opencode.rs:81-83`: `scoped_oauth_rel_path()` solo declara `".local/share/opencode"`, omitiendo las rutas reales de Windows `%USERPROFILE%\.config\opencode`, `%APPDATA%\opencode`, `%LOCALAPPDATA%\opencode` y `XDG_CONFIG_HOME/opencode`.
   - `crates/arccode-runtime/src/cli_adapters/mod.rs:20-48` (`find_binary_in_path`): solo inspecciona `PATH`, sin rutas de respaldo en Windows (`%USERPROFILE%\.opencode\bin`, `%APPDATA%\npm`, `%LOCALAPPDATA%\Programs`, `%USERPROFILE%\.cargo\bin`, `%USERPROFILE%\scoop\shims`) cuando ARCcode se lanza desde el Menú Inicio o explorador.
   - `crates/arccode-runtime/src/platform/mod.rs:220-243` (`build_sandboxed_command`): continúa eliminando `SCRUBBED_SECRET_ENV_VARS` para comandos no interactivos.
   - Ausencia de selector visual de carpeta de proyecto (`crates/arccode-runtime/src/engine.rs:2091-2109`, donde `detect_initial_project_dir()` retrocede subiendo desde `current_exe()`).

---

## 2. Investigación Verificada de Herdr (`herdrdev`)

### 2.1 Dos Generaciones Activas en Paralelo

La investigación previa de este repositorio solo había inspeccionado la Generación 1 de Herdr. A diciembre de 2026 (`2026-12-16`), la organización `herdrdev` mantiene **dos líneas activas**:

| Línea / Repositorio | Versión verificada | Stack principal | Rol real |
| :--- | :--- | :--- | :--- |
| **Gen 1 — `herdrdev/herdr`** | `v0.9.5` estable (`2026-10-14`), preview `2026-12-05` (55,596 ★) | Rust Edition 2021, `ratatui 0.30`, `crossterm 0.29`, `portable-pty` vendored `=0.9.0`, `interprocess 2.4.2`, `bincode 2`, `crates/ghostty-vt` | Multiplexor TUI monolítico. En Windows su soporte figura como preview/no soportado para funciones clave (`windows-beta.mdx`). |
| **Gen 2 Core — `herdrdev/herdr-core`** | `v0.1.23` (`2026-12-01`, push `2026-12-14`, binario `hc`, 1,245 ★) | Rust Edition 2024 (CI: Rust `1.95.0` + Zig `0.16.0`), `windows-sys 0.61` + `libc` (cero `portable-pty`), `libghostty-vt` | Daemon de terminal headless agnóstico de agente (*"Core draws nothing"*). |
| **Gen 2 App — `herdrdev/herdr-app`** | `v0.1.21` (`2026-12-08`, push `2026-12-11`, 4,172 ★) | Rust Edition 2024 (CI: Rust `1.95.0` + Zig `0.16.0`), **GPUI** (`gpui-pre =0.3.14` + 8 forks vendored), `ghostty-sys`, `herdr-shell` (`quickjs-jit` + LLRT) | GUI nativa GPU conectada a `herdr-core` con interfaz scriptable por mods JS, layouts JSON y temas JSON. |
| **Gen 2 Ejemplos — `herdrdev/herdr-layout-examples`** | Push `2026-11-01` (43 ★) | JSON / JS / `RECIPE.md` | Ejemplos oficiales de layouts y recetas. |

---

### 2.2 Auditoría Exacta de Licencias, Marcas y Políticas de Contribución

- **Licencia principal:** **Apache License 2.0** en los cuatro repositorios de código (`herdr/LICENSE`, `herdr-core/LICENSE`, `herdr-app/LICENSE`, `herdr-layout-examples/LICENSE` y todos sus `Cargo.toml`). *(`herdr-nix` figura como `NOASSERTION`).*
- **Auditoría de dependencias (`deny.toml`, `THIRD-PARTY-NOTICES`, `licenses/inventory.json`):**
  - `herdr-core/deny.toml`: exclusivamente permisivas (`Apache-2.0`, `MIT`, `BSD-2-Clause`, `BSD-3-Clause`, `ISC`, `Unicode-3.0`, `Unlicense`, `Zlib`, `CDLA-Permissive-2.0`). **Cero** dependencias GPL, AGPL, MPL o BSL. Incluye `libghostty-vt` (MIT) y stdlib/musl de Zig (MIT).
  - `herdr-app/deny.toml` + `THIRD-PARTY-NOTICES` + `licenses/inventory.json`: base permisiva (`gpui-pre` Apache-2.0, `quickjs-jit` MIT, `ghostty` MIT) + **3 crates MPL-2.0 sin modificar** (`cbindgen 0.28.0` solo en build, `dwrote 0.11.5` DirectWrite en Windows, `option-ext 0.2.0`) + **fuente pixel `CC-BY-SA-3.0` ubicada únicamente dentro del mod opcional `defaults/mods/win98/fonts/`**. **Cero** dependencias GPL, AGPL o BSL.
- **Marcas (`Apache-2.0 §6`):** No se localizó `TRADEMARK.md` ni CLA separado. Conforme a la **sección 6 de Apache-2.0**, no se concede derecho de uso sobre la marca "Herdr" para sugerir respaldo (*(`assets/logo.svg` es Apache-2.0; los iconos de Simple Icons pertenecen a sus respectivos titulares)*).
- **Políticas de PR (`CONTRIBUTING.md`):**
  - `herdr/CONTRIBUTING.md` **cierra automáticamente todo PR no solicitado** (restringido a `.github/APPROVED_CONTRIBUTORS`).
  - `herdr-core/CONTRIBUTING.md` rechaza integraciones específicas por agente o *screen-scraping*.
  - `herdr-app/CONTRIBUTING.md` rechaza PRs de funcionalidades implementables como mods y protege `api/released/` frente a rupturas.
- **Qué permite y exige Apache-2.0 para ARCcode:**
  - **Permitido:** distribución gratuita, abierta o comercial; embeber o invocar binarios `herdr-core` / `herdr-app`; construir un cliente propio contra `herdr-core`; rebrandear o sustituir la UI completa como ARCcode; concesión de patentes (`§3`); **sin contaminación copyleft** sobre el código Rust de ARCcode.
  - **Obligatorio:** conservar `LICENSE`, avisos de copyright y `THIRD-PARTY-NOTICES` (`§4a/c/d`); añadir avisos visibles si se modifica algún archivo (`§4b`); no usar la marca "Herdr" implicando aval (`§6`); **excluir `defaults/mods/win98/fonts/`** si se redistribuye `herdr-app` para evitar activos `CC-BY-SA-3.0` (los 3 crates MPL-2.0 sin modificar no contaminan el resto del código).

---

### 2.3 Arquitectura Real en Rust de Gen 2 (`herdr-core` + `herdr-app`)

1. **Arquitectura 3 capas Holder / Core / Client (`herdr-core/src/holder.rs`, `src/server.rs`):**
   - Un proceso **Holder** dedicado posee los descriptores/handles PTY y bombea I/O (hilo de entrada por terminal + buffer circular de ~1 MiB), sin realizar parsing VT ni aplicar políticas.
   - Si el proceso **Core** cae o se actualiza (`hc update`), reinicia el Core automáticamente manteniendo vivos los PTYs y sesiones activas.
2. **Sin `portable-pty` + `libghostty-vt`:**
   - `herdr-core` utiliza directamente `windows-sys 0.61` en Windows y `libc` en Unix, acoplado a `crates/ghostty-vt` (`libghostty-vt`, que exige **Zig `0.16.0`** y **Rust `1.95.0`** en CI).
3. **IPC, Protocolo y Contratos (`schema/README.md`, `hc.openrpc.json`, `schema/released.openrpc.json`):**
   - Transporte: **Named Pipe** con ACL de usuario + `SYSTEM` y etiqueta de integridad en Windows; socket Unix en macOS/Linux; SSH vía `hc connect`; además incluye `iroh 1.5.0` / `noq 1.5.0` (QUIC/P2P), `hyper 1` y `rustls` (`aws-lc-rs`).
   - Protocolo: **JSON-RPC 2.0** (líneas NDJSON o **modo binario enmarcado** con canales, control de flujo por crédito de `256 KiB`, respaldo de repintado `4 MiB`, `SIZE_CONTROL` y `AUTOMATIC_INPUT`), versionado contra `schema/released.openrpc.json` *(estado: preview, protocolo gen 1)*.
4. **Persistencia, Reanudación y Señales de Agente:**
   - Persiste registros de terminal, pantallas guardadas (`restore_screen`), **OSC 7577** para reanudación de programas (soportado por `pi`; el resto recupera shell en el último `cwd`) y documentos JSON opacos versionados (`doc.get`/`doc.set`, `<= 1 MiB`, `docs.json` atómico donde `herdr-app` guarda espacios/pestañas/splits).
   - Detección de agentes en `herdr-core`: **estrictamente OSC 7501** (`working`, `blocked`, `done`, `idle`, `error` + contador de turnos + sondeo de proceso en primer plano a ~2 Hz). Rechaza *screen-scraping* y hooks por agente.
5. **GUI GPUI y `herdr-shell` (`herdr-app` `v0.1.21`):**
   - Renderizado nativo GPU mediante **GPUI** (`gpui-pre =0.3.14` + 8 forks vendored en `vendor/gpui-pre*`, `vendor/gpui-kit`, `vendor/quickjs-jit-runtime`, `vendor/zed-xim`) + `crates/ghostty-sys`. **No usa WebView/Electron/Tauri ni Iced.**
   - `crates/herdr-shell` (`v0.7.1`): embebe **`quickjs-jit` + LLRT stdlib**. Todo el cromo por defecto (`defaults/mods/*`: `agents`, `spaces`, `tabs`, `pane`, `files`, `changes`, `worktree`, `peek`, `picker`, `prompt`, `toast`, `workspace-chrome`, `win98`) es JavaScript que describe **elementos GPUI nativos** (`div()`, flex, `.on_click`) vía bindings `gpui-kit`, sin DOM, HTML ni CSS. Expone socket local de control (`herdr-app ls/status/commands/shot/check`).
6. **Telemetría y Actualizaciones por defecto (`docs/security.md`):**
   - Los binarios release oficiales de `herdr-app` activan **telemetría de uso por defecto** hacia `telemetry.herdr.dev` (desactivable mediante `DO_NOT_TRACK=1` o `settings.json`; desactivada al compilar desde fuente) y auto-updater verificado por SHA-256 (sin firma criptográfica independiente en el manifiesto).

---

### 2.4 Soporte Real de Windows y PowerShell

- **Disponibilidad verificada:** Windows 10 (1803+) / 11 **x64 GA** (instalador Windows ARM64 abierto en `herdr-app#115`). `herdr-app v0.1.19` (`2026-12-03`) añadió hospedaje nativo **WSL** (GUI en Windows gobernando `herdr-core` Linux en WSL).
- **ConPTY (`herdr-core/src/platform/windows_pty.rs`):**
  - Empaqueta `conpty\conpty.dll` junto al ejecutable (`LoadLibraryW`, fallback a `kernel32.dll`) porque el ConPTY integrado de Windows descarta secuencias Kitty Keyboard y escapes críticos para agentes; usa `Win32_System_JobObjects`, rastrea `CSI ?9001h/l` (`win32-input-mode`) e incluye un parche `HERDR:` en `gpui-pre-windows` para teclas muertas en Windows.
- **PowerShell y preservación de `PATH`/entorno (`herdr-core/src/platform/windows_env.rs`):**
  - Shell por defecto: `pwsh.exe` si existe en `PATH`, si no `powershell.exe`; configurable en `%APPDATA%\herdr-core\config.toml`.
  - Desde **`v0.1.23`**, llama a Win32 **`CreateEnvironmentBlock` + `ExpandEnvironmentStringsForUserW`** sobre el token del usuario para reconstruir el entorno fresco del usuario y del sistema (preservando `opencode`, `claude`, `codex`, `gemini`, `agy` y perfiles PowerShell) sin heredar variables de agente padre (`CLAUDE_CODE_*`). Asimismo, `herdr-app#720` (cerrado `2026-12-11`) corrigió la ausencia de `APPDATA`/`LOCALAPPDATA` en `exec()` de mods.
  - **Advertencia crítica documentada en el README de `herdr-core`:** las plantillas y comandos con comillas en Windows **requieren `sh` en `PATH`** (por ejemplo, Git for Windows).
- **Issues abiertos relevantes en Windows (verificados a 2026-12-16):**
  - **`herdr-core`:** **`#661`** y **`#8`** (`hc send` / ráfagas de pegado + `Enter` diferido se atascan o dejan prompts de Codex sin enviar en Windows); **`#650`** (reanudación tras reinicio rota para CLIs instalados con `mise`, como `agy`); **`#638`** (procesos hijos de Git Bash quedan suspendidos fuera del Job Object al cerrar la terminal); **`#633`** (trampolín `uv` cambia `cwd` a `%TEMP%`, nombrando el espacio `"Temp"`); **`#42`** (hooks de agentes sin TTY nunca entregan OSC 7501 al panel). *(Resuelto: `#603` bloqueo inicial en Named Pipe).*
  - **`herdr-app`:** **`#2007`** (crash `SIGABRT` en QuickJS al destruir el runtime de un mod); **`#2005`** (fuente fallback cursiva CJK errónea en Windows); **`#1988`** (IME coreano divide jamos en diálogos `win98`); **`#2000`** (sin selector por pestaña de shell/admin en Windows); **`#115`** (sin ARM64 Windows). *(Resueltos: `#379` lag de estado 500 ms, `#720` env de `exec`; abierto `#305` sin eco local en SSH).*
  - **`herdr` Gen 1 TUI (no soportado en Windows):** `#6087` (`ERROR_PRIVILEGE_NOT_HELD`/1314), `#6463` (ventanas de consola parpadeantes en SSH), `#6454` (Access Denied al auto-actualizar), `#6391` (texto tecleado cae en medio del output de `pwsh` tras resize).

---

### 2.5 Ecosistema Comunitario y Modelo Real de Seguridad

- **Conteo verificado en GitHub Topics (2026-12-16):**
  - `herdr-plugin`: **2,370+ repos** (ej. `zenbu-labs/terminal-browser`, `strukto-ai/mirage`, `ovis-sh/ovis`, `AltanS/collie`, `persiyanov/herdr-reviewr`, `ZingerLittleBee/Heeler`).
  - `herdr-mod`: **1,460+ repos** (ej. `sodiumsun/agenttrail`, `ChmaraX/herdr-nvim`, `kryptamine/herdr-auto-title`, `stefanoginella/herdr-powertools`).
  - `herdr-layout`: **876+ repos** (ej. `yigitkonur/awesome-herdr`, `JinJieBeWater/herdr-t3`, `bnhan2710/pixel-hq`, `quaresc/cockpit`, `minchenlee/flockbook`, `senna-lang/herdr-agent-usage`).
  - `herdr-theme`: **35+ repos** (la mayoría de los temas se distribuyen dentro de layouts).
- **Mecanismos Gen 2 (`~/.config/herdr-app/` o ruta aislada `HERDR_APP_HOME`, con *hot-reload*):**
  - `layouts/<nombre>.json` (árbol de ventanas/paneles, aspecto en cascada y opciones de layout).
  - `mods/<nombre>/` (`main.js`, `link.js`, `mod.json` con `place`, `size`, `focusable`, entradas de paleta; validable con `herdr-app check <dir>`).
  - `themes/<nombre>.json` (`background`, `foreground`, `selection`, `cursor?`, `ansi: [16]`, `colors?`, cambio claro/oscuro).
  - `keys.json` (atajos tipados + escape irrenunciable `ctrl-alt-shift-escape`).
  - Publicación e instalación comunitaria mediante `RECIPE.md` + `preview.png` y verificación con `herdr-app check`.
- **Realidad de seguridad (`docs/security.md`):**
  - Los mods JS de `herdr-app` son **código de confianza sin sandbox**: poseen acceso completo a `exec`, red, lectura/escritura de archivos del usuario y control total de `hc`. Además, `herdr-core` guarda historiales/pantallas en disco sin cifrado. Por ello, ARCcode **jamás** puede ejecutar mods comunitarios automáticamente ni compartir sus secretos con el proceso `herdr-app`.

---

## 3. Investigación Verificada del Ecosistema (OpenCode, DeepSeek Harness, Engram, Gentle)

### 3.1 OpenCode (`anomalyco/opencode`, MIT, `v2.5.1`)

- **Modos y límites de seguridad:** `build` (acceso completo) vs `plan` (solo lectura: bloquea ediciones y pide confirmación antes de comandos de shell), conmutables en caliente. `maxSteps` configurable fuerza un resumen de progreso en lugar de bucles infinitos. Subagentes aislados (`subagent.ts` / `subagent-job.ts`) imponen límite de profundidad y guía anti-polling (`wait-guidance.ts`).
- **Cadena progresiva de edición (`packages/opencode/src/tool/edit.ts`):** cuando la coincidencia exacta falla, desciende en cascada: `SimpleReplacer` -> `LineTrimmedReplacer` -> `BlockAnchorReplacer` (anclas de primera y última línea + similitud de Levenshtein en el interior) -> respaldos tolerantes a espacios, indentación, escapes y contexto. *(Cuidado con discrepancias CRLF vs LF en Windows).*
- **Shadow Git y `/undo`/`/redo`:** repositorio Git sombra dirigido por contenido almacenado fuera del proyecto del usuario (`global.data/snapshot/<project_id>/<hash(worktree)>`) con **guarda `tooBroad`** que bloquea `/`, `$HOME` y `data_dir`, sincronizado por turno para `/undo` y `/redo` atómicos.
- **Permisos y compactación:** reglas ordenadas `(action, resource) -> allow | ask | deny` con aprobaciones asíncronas `Deferred` (lección crítica: cancelar/descartar explícitamente canales `oneshot` huérfanos al cerrar o cancelar sesión). Compactación con reserva `max(15%, 16k tokens)`, precomputación en segundo plano y **evicción real de payloads en RAM** *(OpenCode sufrió OOMs de 20–70 GB cuando solo marcaba una bandera `time.compacted`)*.
- **Modos de ejecución en Windows:** o bien interactivo dentro de PTY preservando entorno/configuración reales, o bien **headless** mediante `opencode serve` + `opencode run --attach http://localhost:4096 --format json "..."` (cero arranque en frío + stream NDJSON), evitando console flashes en procesos auxiliares con `CREATE_NO_WINDOW` (`0x08000000`).

### 3.2 DeepSeek Harness (`deepseek-ai/deepseek-harness`, `@deepseek-ai/dsh`, MIT)

- **Principio `"Agent = Model + Harness"` y composabilidad:** sin núcleo privilegiado; bucle mínimo (*llamar modelo -> ejecutar herramientas -> devolver diagnósticos -> repetir*), registro de herramientas, log de sesión, compactación y sandboxes son piezas acopladas por contrato con limpieza determinista. En ARCcode se traduce en traits limpios sobre `arccode-runtime` y `arccode-core`.
- **Log de sesión *append-only* basado en eventos (`SessionEvent`):** todo lo mostrado o producido por el modelo se registra como eventos tipados (`turn/start`, tool calls, compactación) sin mutación silenciosa, habilitando replay exacto, fork de trayectorias y rollback.
- **Compactación en dos etapas + *spill storage*:** (1) verificación previa al paso que poda salidas verbosas de herramientas, vuelca resultados extensos a almacenamiento externo (*spill*) o resume turnos antiguos antes de construir la petición; (2) recuperación de emergencia ante error de contexto entre pasos.
- **Preservación de razonamiento y caché de prompts (Issue `#7588`):** la compactación **no debe descartar `reasoningEffort`** ni alterar prefijos de petición que invaliden la *prompt cache* del proveedor.
- **Bucle `edit -> verify -> rollback` con sandbox Windows ACL:** fallos de build/test alimentan `stdout`/`stderr` directamente al siguiente paso; en Windows usa tokens `WRITE_RESTRICTED` + SIDs de capacidad de escritura (`@deepseek-ai/dsh-sandbox-windows-acl`) para `workspace-write` / `read-only`, revirtiendo al checkpoint del log de eventos si falla la verificación.

### 3.3 Engram (`Gentleman-Programming/engram`, MIT)

- **Esquema SQLite + FTS5 (`internal/store/store.go`):** tablas `observations` (`project`, `scope` [`project` | `personal` | `global`], `type` [`decision` | `bugfix` | `architecture` | `preference`], `title`, `content`, `topic_key` para *upsert* atómico + conteo de revisiones), `observations_fts` (FTS5), `sessions`, `prompts`, `memory_relations`, `sync_mutations`, `session_finalizations`.
- **Recuperación progresiva en 3 capas (bajo consumo de tokens):**
  1. `mem_search` (~100 tokens/elemento: índice compacto + IDs)
  2. `mem_timeline` (contexto cronológico alrededor de un ID)
  3. `mem_get_observation` (registro completo solo bajo demanda)
- **Protocolo y regla estricta en Windows:** expone MCP stdio (`engram mcp`) y HTTP+MCP (`engram serve`); en Windows pre-crea `<data-dir>/tmp/sqlite` y acota `TEMP`/`TMP` solo al proceso para evitar errores SQLite. **Regla inviolable:** `engram mcp`/`serve` escriben solo en `~/.engram/engram.db` (o `ENGRAM_DATA_DIR`), pero **`engram sync` crea `.engram/` dentro del repo**; ARCcode **NUNCA** debe auto-ejecutar `engram sync` en proyectos del usuario. En su lugar, expondrá `arccode-storage` mediante servidor MCP compatible con Engram (`rmcp`) + *passthrough* opcional hacia el binario/BD `engram` del usuario.

### 3.4 Gentle (`gentle-ai`, `gentle-shell`, `gentle-shell-gpui`, `Gentleman-Skills`, MIT)

*(Nota de licencia: código MIT; marcas *Gentle AI™*, *Gentle Shell™*, *gentle-pi™* y *Engram™* reservadas).*

- **Escalamiento ODD -> SDD:** aplica **Organic-Driven Development** (arreglos claros y acotados se ejecutan directamente sin burocracia) y escala bajo demanda hacia las fases discretas **SDD** de `gentle-ai` en tareas complejas: `sdd-init` -> `sdd-explore` -> `sdd-propose`/`sdd-spec` -> `sdd-design` -> `sdd-tasks` -> `sdd-apply` -> `sdd-verify` (verificación con evidencia de tests) -> `sdd-archive`.
- **Clarificación previa y congelación de perfil:** `ask_user_question` (emparejado con `/grill-me`, una pregunta a la vez con opciones recomendadas) y **`session-profile-freeze`** (congelar modelo, flujo y permisos al iniciar sesión para que cambios globales no corrompan ejecuciones en curso).
- **Skills *Zero-Bloat*:** carga de `SKILL.md` estrictamente bajo demanda y acotada por presupuesto de tokens (cero inyección automática en proyectos ajenos).
- **UX accesible vs ingeniería:** niveles claros de autonomía, jerarquía visual ***Zero-Chrome*** (`panel -> surface -> well`, bordes de 1 px, auto-contraste WCAG AA 4.5:1 ***Ink Nudge***), densidad *Comfort* vs *Compact* e inspector en vivo ***Agents in Plain Sight*** (modelo, tokens, estado, permisos).

---

## 4. Comparativa de Alternativas, Recomendación Principal y Plan B

### 4.1 Comparativa de las 4 Opciones Arquitectónicas

| Criterio | **Opción 1 (Recomendada): Híbrida Desacoplada** (`herdr-core` + `herdr-app` sin fork + `arccode-daemon` 100% Rust + Suite `ARCcode AGY`) | **Opción 2: `arccode` (`iced`) como cliente de `herdr-core`** (sin `herdr-app`) | **Opción 3: Soft Fork de `herdr-app`** + `herdr-core` sin fork | **Opción 4: Standalone 100% Rust propio** (sin Herdr) |
| :--- | :--- | :--- | :--- | :--- |
| **Actualización upstream** | **Alta:** binarios sin fork (`HERDR_APP_HOME` aislado, `DO_NOT_TRACK=1`, sin `win98`); validada contra `schema/released.openrpc.json` y `api/released/`. | **Muy Alta:** solo depende del contrato `hc.openrpc.json` de `herdr-core`. | **Baja–Media:** rebase frecuente sobre `v0.1.x` y 8 crates vendored de GPUI/QuickJS. | **N/A:** control al 100%, cero dependencia externa. |
| **Compatibilidad ecosistema Herdr** | **Total:** `1,460+` mods (`herdr-mod`), `876+` layouts (`herdr-layout`), `35+` temas JSON y `2,370+` plugins `hc`. | **Parcial:** plugins CLI `hc` + importador `themes/*.json`; **cero** mods/layouts GPUI-JS. | **Total** *(con riesgo de divergencia en API JS si el fork se retrasa)*. | **Selectiva:** solo interop (OSC 7501/7577, importador `themes/*.json`, puente opcional `herdr-plugin.toml`). |
| **UI única estilo AGY sin duplicación** | **Sí:** `layouts/arccode.json` sustituye el cromo base (`workspace-chrome`, `spaces`, `tabs`) y controla los slots. | **Sí:** 100% interfaz nativa `iced` de ARCcode. | **Sí:** binario único rebrandeado. | **Sí:** 100% interfaz nativa de ARCcode. |
| **Latencia de terminal y escritura GPU** | **Muy Baja:** GPUI + `libghostty-vt` + `conpty.dll` local (Windows). | **Media–Alta salvo refactor fuerte:** exige reescribir `widgets/terminal.rs` y asumir `182+ MB` de `wgpu` o mantener lag CPU en `tiny-skia`. | **Muy Baja** (igual que Opción 1). | **Media–Alta salvo reescritura completa** de terminal GPU y pipeline de eventos en Rust. |
| **Impacto en `DECISIONS.md`** | **Medio (enmienda planificada):** exige enmendar `ADR-002/003/004/005/007/011` al introducir `herdr-core`/`herdr-app` (GPUI/QuickJS/Zig) junto a `arccode-daemon` 100% Rust. | **Bajo–Medio:** mantiene `iced`, pero exige Zig/Rust 1.95 si se compila `hc` o empaquetado de binario externo + IPC (`ADR-003/005/011`). | **Alto:** además de enmendar ADRs, obliga a mantener fork de 8 crates GPUI/QuickJS y toolchain Zig `0.16.0` + Rust `1.95.0`. | **Mínimo:** 100% compatible con `ADR-002/003` y MSRV `1.91+` tras corregir las 5 causas raíz de la Sección 1.2. |
| **Frontera de seguridad / secretos** | **Sólida si está desacoplada:** `keyring` y llaves API viven solo en `arccode-daemon` (token efímero de sesión); mods comunitarios desactivados por defecto. | **Muy Sólida:** cero QuickJS en el stack GUI. | **Media–Alta** si mods JS corren en el mismo proceso sin aislamiento estricto. | **Máxima:** 100% bajo el control del proceso Rust y `SecretRedactor`. |

### 4.2 Por qué Gana la Opción 1

La **Opción 1 (Arquitectura Híbrida Desacoplada)** gana porque resuelve simultáneamente los tres problemas bloqueantes en Windows sin desperdiciar las `20,861` LOC ya construidas entre `core`, `storage`, `runtime` y `voice` ni aislar a ARCcode del ecosistema activo más grande de orquestación en terminal:

1. **Actualización limpia sin deuda de fork:** `herdr-core` y `herdr-app` permanecen intactos como binarios Apache-2.0 aislados en `HERDR_APP_HOME` (con `DO_NOT_TRACK=1` y sin el directorio opcional `defaults/mods/win98/fonts/` que contiene la fuente `CC-BY-SA-3.0`). Toda la lógica de ARCcode vive en Rust (`arccode-daemon`) y en la suite declarativa `layouts/arccode.json` + `mods/arccode-*`.
2. **Compatibilidad total con el ecosistema:** los usuarios conservan acceso opcional a `herdr-mod`, `herdr-layout`, `themes/*.json` y plugins `hc`, algo imposible en las Opciones 2 y 4.
3. **Una sola UI GPU estilo AGY:** `layouts/arccode.json` suprime el cromo por defecto de Herdr para que el usuario vea exclusivamente **ARCcode AGY**, aprovechando GPUI + `libghostty-vt` + `conpty.dll` + `CreateEnvironmentBlock` para eliminar el lag CPU de `tiny-skia` y el secuestro de `PATH`/PowerShell.
4. **Núcleo Rust íntegro:** `arccode-core`, `arccode-storage`, `arccode-runtime` y `arccode-voice` siguen 100% en Rust, protegidos detrás de una API local autenticada por token efímero en `127.0.0.1` (y/o Named Pipe).

### 4.3 Plan B en Dos Niveles (Con Disparadores Objetivos en el Gate de Fase 1)

La adopción de la Opción 1 **no es un cheque en blanco**: se somete a verificación empírica en la **Fase 1 sobre Windows real**. Si un componente de Herdr falla el *Gate*, se activa automáticamente el nivel correspondiente del Plan B:

- **Plan B-1 — Fallback de Interfaz sobre `herdr-core`:**
  - *Qué cambia:* se retira únicamente `herdr-app` y su runtime JS (`QuickJS-JIT`), sustituyéndolo por un cliente GPU 100% Rust conectado directamente al protocolo `hc.openrpc.json` / binario enmarcado de `herdr-core` (conservando el *Holder*, `conpty.dll` y `CreateEnvironmentBlock`).
  - *Disparadores objetivos:* crash `SIGABRT` reproducible en `QuickJS-JIT` (`herdr-app#2007`), fallos bloqueantes de IME/teclado en Windows (`#1988` / `#2005`), consumo de RAM o GPU inaceptable de `herdr-app` en hardware objetivo, o vulnerabilidad grave en la superficie `herdr-shell`.
- **Plan B-2 — ARCcode 100% Rust Independiente (sin Herdr):**
  - *Qué cambia:* se retiran `herdr-app` y `herdr-core`, manteniendo 100% Rust nativo (`arccode-core`, `arccode-storage`, `arccode-runtime`, `arccode-voice`, más UI GPU en Rust corrigiendo las 5 causas raíz de la Sección 1.2: desacoplar HoL de `RuntimeEngine`, eliminar doble evento `RawKeyPress`/`EditorAction` y reconstrucción de bindings/Markdown, cache por fila/GPU, `cmd.env_clear()` + `std::env::vars_os()`, `session_token` opt-in y métricas reales de fuente) con **interoperabilidad selectiva Herdr**: soporte nativo de **OSC 7501 + OSC 7577**, importador directo de `themes/*.json` y puente CLI opcional `herdr-plugin.toml`.
  - *Disparadores objetivos:* fallo de `herdr-core` en Windows real (`#661`/`#8` en envío confiable a `opencode`/`codex` sin workaround estable, `#638` procesos huérfanos en Git Bash, bloqueo práctico por el requisito de `sh` en `PATH`, latencia > umbral en `pwsh`), o cambio hostil del proyecto upstream *(recordando que las versiones Apache-2.0 ya publicadas son irrevocables por licencia, pero quedarse sin parches Windows obligaría a mantener el runtime)*.

### 4.4 Diagramas de Arquitectura y Decisión (Mermaid)

```mermaid
flowchart TD
    User["Usuario Windows / macOS / Linux"] --> HerdrApp["herdr-app sin fork (GPUI + herdr-shell)"]
    HerdrApp -->|"Usa layout y mods propios"| ArcUI["Suite ARCcode AGY (layouts/arccode.json + mods/arccode-*)"]
    HerdrApp -->|"Opcional bajo aprobacion"| CommMods["Mods Comunitarios (Desactivados por defecto, sin secretos)"]
    HerdrApp -->|"JSON-RPC 2.0 / Binario Enmarcado"| HerdrCore["herdr-core sin fork (hc + libghostty-vt)"]
    HerdrCore --> Holder["Holder PTY (conpty.dll + CreateEnvironmentBlock + Job Objects)"]
    Holder --> Shells["PowerShell 7 / 5.1 + CLIs Externos (opencode, claude, codex, gemini)"]

    ArcUI -->|"HTTP/SSE Local + Token Efimero de Sesion"| Daemon["arccode-daemon (100% Rust)"]
    Daemon --> CoreCrate["arccode-core (CIR, Router, Discovery, Keymap, Agent DSL)"]
    Daemon --> RuntimeCrate["arccode-runtime (Agente Nativo, Mediator 6-Res, Proxy Opt-in axum, MCP rmcp)"]
    Daemon --> StorageCrate["arccode-storage (SQLite WAL+FTS5, Shadow Git, OS Keyring)"]
    Daemon --> VoiceCrate["arccode-voice (Feature lazy cpal + nnnoiseless + whisper-cli)"]
    RuntimeCrate -->|"hc CLI / IPC + OSC 7501 + DSL VT"| HerdrCore
    Shells -->|"MCP Compartido rmcp (Sin tocar repo usuario)"| RuntimeCrate
```

```mermaid
flowchart LR
    Start["Inicio Fase 1: Spike en Windows Real"] --> TestWin["Pruebas Gate: pwsh 7/5.1 + Lag 0 + CLIs reales + hc send (#661)"]
    TestWin -->|"Pasa todo el Gate"| Opt1["GO: Opcion 1 (herdr-core + herdr-app + arccode-daemon)"]
    TestWin -->|"Falla herdr-app (#2007 / IME / RAM) pero herdr-core estable"| PlanB1["PLAN B-1: Cliente GPU 100% Rust sobre herdr-core"]
    TestWin -->|"Falla herdr-core (#661 / #638 / sh PATH) o cambio hostil"| PlanB2["PLAN B-2: ARCcode 100% Rust + Interop OSC 7501/7577 y Temas JSON"]
```

---

## 5. Actualización Limpia de Herdr y Convivencia UI AGY + Comunidad Herdr

### 5.1 Actualización Limpia con Binarios Sin Fork y Contratos Versionados

- **Aislamiento de configuración y telemetría:** ARCcode lanza y gestiona `herdr-app` apuntando `HERDR_APP_HOME` a un subdirectorio propio dentro de `data_local_dir` / `config_dir` de ARCcode, exportando `DO_NOT_TRACK=1` (y escribiendo el ajuste equivalente en `settings.json`) y excluyendo `defaults/mods/win98/fonts/` en cualquier empaquetado.
- **Validación automática previa al upgrade:** antes de aceptar una nueva versión de `herdr-core` o `herdr-app`, el flujo de actualización ejecuta tres comprobaciones automáticas:
  1. Verificación del esquema **`schema/released.openrpc.json`** y de los endpoints usados en **`api/released/`** para asegurar cero rupturas con `arccode-daemon` y `mods/arccode-*`.
  2. Validación de la suite propia ejecutando **`herdr-app check`** sobre `layouts/arccode.json` y `mods/arccode-*`.
  3. Smoke test de arranque y handshake IPC en segundo plano antes de promover la versión.

### 5.2 Convivencia UI: `layouts/arccode.json` + Slots Fijos vs Cromo Duplicado

Para evitar la fragmentación clásica de "dos interfaces superpuestas" (la barra de Herdr arriba y la de ARCcode dentro), `layouts/arccode.json` **suprime explícitamente los mods de cromo por defecto** (`workspace-chrome`, `spaces`, `tabs`) y declara una jerarquía de slots fijos gobernada por los mods nativos de ARCcode (`mods/arccode-*`):

- **`sidebar-footer`**: selector rápido de proyecto, estado de rama/Shadow Git y acceso a ajustes/accesibilidad.
- **`status-bar`**: modelo/orquestador activo, nivel de autonomía (`Seguro` / `Auto`), uso de contexto/tokens, tareas en segundo plano y estado de micrófono.
- **`right-drawer`**: inspector *Agents in Plain Sight*, revisión de diffs/archivos, navegador de plugins/personalizaciones y consola amigable de control de agentes.
- **`command-palette`**: paleta unificada que fusiona los comandos registrados en `CommandRegistry` de ARCcode con los atajos activos de `keys.json`.
- **`tab-panel`**: área central donde conviven limpiamente las conversaciones del agente nativo, las terminales interactivas (`libghostty-vt`) y los mods comunitarios aprobados que se montan exclusivamente dentro del slot asignado.

### 5.3 Temas Nativos, *Ink Nudge* WCAG AA y Frontera de Seguridad para Mods

- **Temas (`themes/*.json`):** ARCcode usa directamente el esquema JSON nativo de `herdr-app` (`{ background, foreground, selection, cursor?, ansi: [16], colors? }`), aplicando el algoritmo **`Ink Nudge`** (`arccode-core/src/ui_utils.rs`) para garantizar contraste mínimo **WCAG AA 4.5:1** automático sobre texto, además de presets de **Alto Contraste** y **OLED Black**.
- **Frontera estricta de seguridad (Cero confianza ciega en JS):**
  1. Todos los mods comunitarios de `herdr-mod` / `herdr-layout` nacen **deshabilitados por defecto**.
  2. Habilitar un mod de terceros exige flujo explícito de **revisión y aprobación humana** (inspección de `RECIPE.md` + código JS + validación `herdr-app check`).
  3. **Aislamiento total de credenciales:** `arccode-daemon` nunca expone `keyring`, API keys ni rutas de secretos a `herdr-app` ni a `HERDR_APP_HOME`. La comunicación entre `mods/arccode-*` y `arccode-daemon` ocurre únicamente por HTTP/IPC local autenticado con un **token efímero de sesión** cuyo alcance excluye la lectura de secretos en claro.

---

## 6. Diseño de Interfaz y Accesibilidad "ARCcode AGY"

El diseño de **ARCcode AGY** cubre exclusivamente capacidades reales verificables sobre `arccode-daemon` + `herdr-app` / `herdr-core` (o Plan B), organizadas bajo estética *Zero-Chrome* (`panel -> surface -> well`):

1. **Flujo natural de proyecto y conversación:**
   - Cabecera y barra de estado limpias mostrando en todo momento: **carpeta de proyecto activa** (con selector visual real, cerrando la brecha actual de `detect_initial_project_dir()`), **rama Git activa** (o estado *Shadow Git* si no hay `.git`), **modelo u orquestador activo**, **nivel de autonomía (`Seguro` / `Auto`)**, **uso real de ventana de contexto y tokens** (vía `tiktoken-rs` calibrado por EMA + `usage`), **entrada de voz** (botón de dictado lazy cuando `feature voice` esté lista en Fase 3) y **tareas en segundo plano**.
2. **Dos niveles de experiencia conmutables sin perder estado:**
   - **Modo Simplificado (uso diario / principiantes):** conversación limpia, tarjeta resumen de acciones, confirmaciones claras en español/inglés (`Seguro` por defecto), visor sencillo de cambios y cero jerga técnica innecesaria.
   - **Modo Ingeniería:** diffs por hunks (`numstat` -> `gix`), explorador de archivos, terminales interactivas GPU múltiples, grafo/cola de aprobación FIFO, vista multi-agente estilo Herdr e inspector detallado de llamadas/herramientas.
3. **Accesibilidad visual y control cognitivo:**
   - Selector de tema (**Sistema / Claro / Oscuro**), **Alto Contraste** (y *OLED Black*), selección de **tipografía**, **tamaño de fuente**, **paleta de color**, **ancho de lectura** cómodo para conversación/código, **control de verbosidad de pasos del agente** (compacto vs traza detallada) y **atajos de teclado buscables y editables** (`keys.json` + validador de cero colisiones en `arccode-core`).
4. **Confort diario y continuidad de sesión:**
   - Selector de **tecla de envío** (`Enter` vs `Ctrl+Enter`).
   - Modo de envío en ejecución: **encolar mensaje** para el siguiente turno vs **envío/redirección inmediata**.
   - **Evitar suspensión del equipo mientras haya agentes activos** (en Windows mediante Win32 `SetThreadExecutionState` con `ES_CONTINUOUS | ES_SYSTEM_REQUIRED`, liberado automáticamente al quedar en reposo o detenerse).
   - **Persistencia opcional en bandeja / segundo plano** al cerrar la ventana (configurable).
   - **Notificaciones nativas del SO** agrupadas vía `notify-rust 4.19.0` cuando un agente termina o solicita aprobación.
   - **Ajustes de voz/micrófono** (selección de dispositivo, prueba de nivel RMS, modelo `whisper-cli` y preset *Eco* / *Equilibrado* en Fase 3).
5. **Espacios útiles de trabajo integrados:**
   - **Automaciones locales conversacionales:** creación y gestión en lenguaje natural de **cron**, **timers** y **triggers** ejecutados dentro de `arccode-daemon`.
   - **Navegador de plugins y personalizaciones Herdr:** dos vistas claras (**Instalados** vs **Disponibles / Curados**) con estado, permisos requeridos y advertencia de seguridad antes de habilitar cualquier mod comunitario.
   - **Revisión clara de archivos y diffs:** árbol de cambios en 2 niveles (`numstat` rápido -> hunks `gix`), con reversión granular por archivo o turno.
   - **Terminal amigable y control de agentes:** vista para **observar**, **pausar**, **redirigir** o activar la **Parada de Emergencia** (`Mod+Shift+Backspace`) sobre cualquier agente nativo o CLI externo en vivo.

---

## 7. Agente Nativo, Orquestación Multi-Agente y Regla Estricta de Entorno/Seguridad en Windows

### 7.1 Diseño del Agente Nativo de ARCcode

El agente nativo dentro de `arccode-runtime` (`arccode-daemon`) unifica lo mejor de los tres referentes auditados:

- **De DeepSeek Harness (`deepseek-ai/deepseek-harness`):**
  - Bucle delgado y componible (*llamar modelo -> ejecutar herramientas -> devolver diagnósticos -> repetir*), sustituyendo el actual `needs_tools: false` de `engine.rs:1577-1582` por un motor real de *tool calling* conectado a traits desacoplados (`Redactor`, `PermissionGate`, `Compactor`, `Verifier`).
  - **Log de sesión *append-only* (`SessionEvent`):** todo turno, llamada de herramienta, salida truncada (*Head+Tail*) y compactación queda registrado sin mutación silenciosa para permitir *replay* y *rollback* exacto.
  - **Compactación en 2 etapas + *spill storage*:** poda previa de salidas extensas enviando el detalle completo a almacenamiento externo en `data_local_dir`, preservando estrictamente **`reasoningEffort` y prefijos de *prompt cache*** (evitando la regresión documentada en `deepseek-harness#7588`), además de recuperación ante error de límite de contexto.
  - **Bucle `edit -> verify -> rollback` sandboxed:** ejecución de tests/compilación bajo `WindowsJobObject` / `WRITE_RESTRICTED` ACLs (o `bwrap`+Landlock / Seatbelt en Unix), revirtiendo al checkpoint del turno si el usuario o la verificación lo ordenan.
- **De OpenCode (`anomalyco/opencode`):**
  - Modos **`build`** y **`plan`** conmutables con `Mod+Shift+B` (`WorkMode`).
  - Límite de seguridad `maxSteps` con resumen automático de progreso.
  - **Cadena progresiva de `edit`:** `SimpleReplacer` -> `LineTrimmedReplacer` -> `BlockAnchorReplacer` (con normalización consciente de CRLF/LF en Windows).
  - **Shadow Git externo + `/undo` y `/redo` atómicos** con guarda **`tooBroad`** (`arccode-storage/src/shadow_git.rs` + `arccode-core/src/sandbox.rs`).
  - **Permisos ordenados `(action, resource) -> allow | ask | deny`** con limpieza obligatoria de canales `oneshot` huérfanos en `ApprovalCoordinator` (`arccode-runtime/src/approval.rs`).
  - **Compactación en segundo plano (`max(15%, 16k)`) con evicción real en RAM** + catálogo offline `models.dev` como referencia complementaria al descubrimiento dinámico de `ADR-012`.
- **De Gentle (`gentle-ai` / `gentle-shell`):**
  - Escalamiento **ODD -> SDD** (`sdd-init` hasta `sdd-archive`) únicamente cuando la complejidad lo justifica.
  - **`ask_user_question` / `/grill-me`** para desambiguar requisitos antes de escribir código.
  - **`session-profile-freeze`** al iniciar cada sesión y carga **zero-bloat** de `SKILL.md` bajo demanda.

### 7.2 Orquestación Multi-Agente y Mitigación de Riesgos en `herdr-core`

- **Puente híbrido de detección (3 fuentes):**
  1. **OSC 7501** nativo desde `herdr-core` (cuando el CLI o wrapper lo soporte).
  2. **DSL declarativo sin regex de ARCcode (`arccode-core/src/agent_detect.rs`)** evaluado sobre capturas/deltas de pantalla para CLIs que no emiten OSC 7501 (`opencode`, `codex`, etc., cubriendo el punto ciego de `herdr-core#42`), junto con `PendingIdleConfirmation` (`3×100 ms`, tope `700 ms`), `IdleScreenScanSkipInput` y `AgentJobTracker`.
  3. **Protocolo `--seq` monotónico** para agentes y subprocesos instrumentados por ARCcode.
- **Mitigación explícita de `herdr-core#661` / `#8` (entrega de prompts en Windows):**
  - Para enviar prompts a CLIs interactivos dentro de paneles `herdr-core` en Windows, `arccode-runtime` no asume éxito tras escribir en el pipe: fragmenta el pegado cuando supere umbral, aplica la **pausa `100 ms` previa al `Enter`** (o segundo `Enter` controlado si el TUI sigue en modo multilínea) y confirma la transición de estado (`Idle` -> `Working` o cambio de prompt en pantalla). Cuando el CLI soporte modo headless estructurado (como **`opencode serve` + `opencode run --attach ... --format json`**), ARCcode lo preferirá para orquestación silenciosa sin fricción ConPTY.
- **Coordinación del Mediador de 6 Recursos:**
  - `arccode-runtime/src/mediator/` conserva la autoridad sobre **worktrees**, **`GIT_Q`** (cola serial para `index.lock`), **mutex por lockfile**, **`port_leases`** en SQLite, **semáforo por preset de consumo** y **watcher `notify 9.0.0` + FNV-1a (`< 1.5 s`)**. Cuando el usuario cree un worktree desde la UI de Herdr, ARCcode sincroniza su registro para no duplicar worktrees ni pelear por `index.lock`.
- **Reversión y Parada de Emergencia:** rollback granular por agente/ruta/turno (`shadow_git.rs`) y parada global inmediata (`Mod+Shift+Backspace`) terminando el árbol entero vía `WindowsJobObject` (`KILL_ON_JOB_CLOSE`).

### 7.3 Memoria Compartida Compatible con Engram (Cero Contaminación)

- `arccode-storage` (`db.rs` + `memory.rs`, SQLite WAL + FTS5 en `data_local_dir`) se expone en Fase 3 como un **servidor MCP compatible con Engram** vía `rmcp 3.15.0` (stdio y Streamable HTTP en `127.0.0.1`), implementando las 3 capas progresivas (`mem_search` -> `mem_timeline` -> `mem_get_observation`, presupuesto `<= 800` tokens) y `mem_save` / `mem_context`.
- Además, admite **passthrough opcional** si el usuario ya utiliza su propia instalación de `engram` (`ENGRAM_DATA_DIR`), de modo que el agente nativo y los CLIs externos (`opencode`, `claude`, `codex`, `gemini`) compartan memoria de proyecto sin duplicarla.
- **Regla estricta:** ARCcode **jamás** ejecuta `engram sync` automáticamente ni escribe archivos `.engram/` dentro de la carpeta del proyecto del usuario.

### 7.4 Tabla de Entorno Windows y Reglas Obligatorias de Spawning (CLIs Externos)

| CLI externo | Rutas reales de configuración y autenticación en Windows | Variables override de ruta | Variable de API Key *(¡Trampa de Auth Override!)* |
| :--- | :--- | :--- | :--- |
| **OpenCode** | `%USERPROFILE%\.config\opencode\opencode.json[c]` (respeta `%XDG_CONFIG_HOME%`, fallback `%APPDATA%\opencode\`), `%USERPROFILE%\.local\share\opencode\auth.json` (`%XDG_DATA_HOME%`), `%ProgramData%\opencode\` | `OPENCODE_CONFIG`, `OPENCODE_CONFIG_DIR`, `XDG_CONFIG_HOME`, `XDG_DATA_HOME` | Variables de proveedor (`ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, etc.) o `{env:...}` en JSON |
| **Claude Code** | `%USERPROFILE%\.claude\` (`settings.json`, `settings.local.json`, `.credentials.json`, `.claude.json`); Desktop: `%APPDATA%\Claude\` | `CLAUDE_CONFIG_DIR` | **`ANTHROPIC_API_KEY`** *(si se inyecta, **anula la suscripción OAuth `/login`** y factura por API)* |
| **Codex CLI** | `%USERPROFILE%\.codex\` (`config.toml`, `auth.json`) | `CODEX_HOME` (o `CODEX_DIR`) | **`OPENAI_API_KEY`** *(si se inyecta, **anula el login OAuth de ChatGPT**)* |
| **Gemini CLI** | `%USERPROFILE%\.gemini\` (`settings.json`, `.env`); Sistema: `%ProgramData%\gemini-cli\` | `GEMINI_CLI_SYSTEM_DEFAULTS_PATH` | **`GEMINI_API_KEY` / `GOOGLE_API_KEY`** *(si se inyectan, **anulan el login OAuth de Google**)* |

**Reglas obligatorias al lanzar shells y CLIs externos en Windows:**

1. **Prohibido `env_clear()` en shells de usuario y CLIs externos:** preservar íntegramente `USERPROFILE`, `HOMEDRIVE`, `HOMEPATH`, `HOME` (si existe), `APPDATA`, `LOCALAPPDATA`, `PROGRAMDATA`, `SYSTEMROOT`, `WINDIR`, `COMSPEC`, `TEMP`, `TMP`, `PATH`, `PATHEXT`, `PSModulePath`, `XDG_*` y las variables override de cada CLI (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`, `OPENCODE_CONFIG*`, `GEMINI_*`). En `herdr-core`, esto queda respaldado por `CreateEnvironmentBlock` + `ExpandEnvironmentStringsForUserW`; en el fallback PTY propio de ARCcode, debe hacerse `cmd.env_clear()` seguido de copia limpia desde `std::env::vars_os()` (evitando duplicados case-sensitive del Registro en `portable-pty`).
2. **Preservar Sesión Logon, DPAPI y ACLs NTFS:** los CLIs autenticados leen archivos con ACLs bajo `%USERPROFILE%` o credenciales en Credential Manager/DPAPI; aislarlos en `AppContainer` sin concesiones explícitas rompe sus sesiones y catálogos de modelos.
3. **Aislar secretos de `keyring` (Cero secuestro silencioso):** `arccode-daemon` **nunca** exporta sus API keys (`ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, `GEMINI_API_KEY`, etc.) hacia procesos hijos de CLIs externos. Solo si el usuario activa explícitamente el enrutamiento por proxy, se inyecta el **`ARCCODE_PROXY_TOKEN` efímero** (`session_token`) + `*_BASE_URL` en `127.0.0.1`.
4. **Higiene de procesos en Windows:** exportar `ARCCODE_ENV=1` + `ARCCODE_PANE_ID` (anti-anidamiento), usar `CREATE_NO_WINDOW` (`0x08000000`) en subprocesos auxiliares sin consola y vincular siempre los árboles de hijos a **`WindowsJobObject` (`KILL_ON_JOB_CLOSE`)**.
5. **Resolución de binarios GUI en Windows:** complementar `PATH` con comprobación en `%USERPROFILE%\.opencode\bin`, `%APPDATA%\npm`, `%LOCALAPPDATA%\Programs`, `%USERPROFILE%\.cargo\bin` y `%USERPROFILE%\scoop\shims` cuando ARCcode se inicie fuera de una consola interactiva.

---

## 8. Inventario de Activos, Requisitos para Windows e Impacto en `DECISIONS.md`

### 8.1 Inventario Completo de Activos (`26,848` LOC / `91` Tests en árbol actual)

| Crate / Módulo | Ruta(s) exacta(s) | LOC / Tests | Capacidad verificada actual | Veredicto del Pivote |
| :--- | :--- | :---: | :--- | :--- |
| **`arccode-core` (13 archivos, Rust puro)** | `crates/arccode-core/src/` | **6,944 / 36** | Dominio puro sin I/O ni SO | **Conservar núcleo** |
| Descubrimiento + reglas sonda 20 s | `crates/arccode-core/src/model_discovery.rs` | 1,815 / 8 | Parsers OpenRouter/AI Studio/Cerebras/Ollama, filtros modalidad/legacy, `VerifiedFree`/`PaidOnly`/`Degraded` (`✕`), saneamiento, auto-sustitución | **Conservar** |
| Combo Router y Circuit Breaker | `crates/arccode-core/src/router.rs` | 768 / 4 | Failover por tiers/pesos, `HTTP 499` zero-retry, errores en `HTTP 200`, `429` vs OAuth, `max_trusted_cooldown` | **Conservar** |
| CIR, Recorte y Guardas | `crates/arccode-core/src/{cir.rs, context_trim.rs, guard.rs}` | 910 / 6 | CIR agnóstico, atomicidad streaming, `call_id`, `session_id` sticky, `session-profile-freeze`, Head+Tail, compactación 80% c/evicción RAM, `effective_tpm_cap` + EMA | **Conservar** |
| Sandbox, `tooBroad` y Undo/Redo | `crates/arccode-core/src/sandbox.rs` | 434 / 3 | `SandboxPolicy`, `tooBroad`, `TurboGuardrails`, `UndoRedoStack`, contratos Diff/PTY | **Conservar** *(adaptar contratos PTY si Herdr posee la terminal)* |
| Esquemas y Traits | `crates/arccode-core/src/{schema.rs, traits.rs}` | 501 / 5 | `VersionedDocument<T>` (`schema_version: 1`), `extra_fields`, migrador encadenado, 5 traits base | **Conservar** |
| Comandos y Atajos | `crates/arccode-core/src/{commands.rs, keymap.rs}` | 1,102 / 4 | `CommandRegistry`, `Build`/`Plan`, `ExecutionMode`, validador 5 zonas / 3 perfiles (`keymap_no_collisions`) | **Adaptar** *(alinear zonas/atajos con `keys.json` de Herdr)* |
| DSL Híbrido de Agentes | `crates/arccode-core/src/agent_detect.rs` | 685 / 4 | DSL por región JSON sin regex, OSC, `PendingIdleConfirmation`, `IdleScreenScanSkipInput`, `AgentJobTracker` | **Adaptar** *(combinar con OSC 7501 de `herdr-core` para CLIs sin OSC)* |
| Utilidades UI (`Ink Nudge`, `TabState`) | `crates/arccode-core/src/ui_utils.rs` | 533 / 2 | `Ink Nudge` WCAG AA, `OLED Black`, `TabState::Unbuilt`, `ListNav`, `ApprovalGuard` 250 ms | **Adaptar** *(exportar tokens/reglas a `mods/arccode-*` o UI Plan B)* |
| **`arccode-storage` (8 archivos)** | `crates/arccode-storage/src/` | **2,923 / 10** | Persistencia externa en `directories` | **Conservar** |
| SQLite WAL+FTS5 y Memoria Engram | `crates/arccode-storage/src/{db.rs, memory.rs, drafts.rs, lib.rs}` | 1,747 / 5 | SQLite WAL+FTS5, memoria 3 capas (`mem_search`->`mem_timeline`->`mem_get_observation`), migrador `.bak`, drafts, `AppSettings` | **Conservar** *(exponer vía MCP `rmcp` en F3)* |
| Caché de Modelos y Verificación | `crates/arccode-storage/src/model_cache.rs` | 515 / 2 | Caché TTL v2, `model_paid_overrides`, estado por `(provider_id, key_fingerprint)` | **Conservar** |
| Llavero OS (`keyring`) | `crates/arccode-storage/src/secrets.rs` | 89 / *(en `lib.rs`)* | `OsKeyringStore` + `InMemorySecretStore`, 0 secretos en texto plano | **Conservar** |
| Shadow Git, Checkpoints y `gix` | `crates/arccode-storage/src/{shadow_git.rs, checkpoints.rs}` | 572 / 3 | Bare Shadow Git externo con `tooBroad`, `CREATE_NO_WINDOW`, `numstat` + hunks `gix`, reversión por agente, `port_leases` | **Conservar** |
| **`arccode-runtime` (28 archivos)** | `crates/arccode-runtime/src/` | **10,949 / 29** | Motor de ejecución y orquestación | **Conservar / Adaptar / Reemplazar PTY** |
| Discovery, Sonda 20 s y Proveedores | `crates/arccode-runtime/src/{discovery.rs, catalog.rs, executor.rs, sse_parser.rs, tokens.rs, providers/*.rs}` | 2,275 / 14 | Fetch `/models` y `/api/tags`, sonda 20 s (concurrencia 3), adaptadores OpenRouter/AI Studio/Cerebras/Ollama, parser SSE puro, `tiktoken-rs` + EMA | **Conservar** |
| Redactor, Safe Exec y Aprobaciones | `crates/arccode-runtime/src/{secret_redactor.rs, safe_exec.rs, approval.rs}` | 312 / 3 | Logger redactado, `CREATE_NO_WINDOW` Head+Tail, `ApprovalCoordinator` (guarda 250 ms + limpieza `oneshot`) | **Conservar** |
| Mediador de 6 Recursos | `crates/arccode-runtime/src/mediator/{mod.rs, worktrees.rs, lockfiles.rs, ports.rs, watcher.rs}` | 741 / 1 | Worktrees + `GIT_Q`, mutex lockfiles, `port_leases`, semáforo, `notify 9.0.0` + FNV-1a (`< 1.5 s`) | **Conservar / Adaptar** *(coordinar worktrees con Herdr)* |
| Proxy Local (`axum`) | `crates/arccode-runtime/src/proxy_axum.rs` | 442 / 1 | `127.0.0.1:0` multi-protocolo respaldado por `ComboExecutor` | **Adaptar** *(inyectar `session_token` solo en modo opt-in)* |
| Primitivas SO (`platform/`) | `crates/arccode-runtime/src/platform/*.rs` | 545 / 2 | `WindowsJobObject`, `CREATE_NO_WINDOW`, Seatbelt/bwrap/Landlock, validador de rutas | **Adaptar** *(separar sandbox estricto vs CLIs interactivos de usuario)* |
| `RuntimeEngine` y Adaptadores CLI | `crates/arccode-runtime/src/{engine.rs, cli_adapters/*.rs}` | 2,620 / 4 | Orquestación, `/undo`/`/redo`, Turbo checkpoints, pilotos `claude`/`opencode` | **Adaptar** *(quitar HoL blocking HTTP, añadir loop nativo de tools, conectar IPC `herdr-core`, completar rutas OpenCode en Windows)* |
| Motor PTY (`pty.rs`) | `crates/arccode-runtime/src/pty.rs` | 1,050 / 4 | `portable-pty 0.9.0` + `alacritty_terminal 0.26.0`, `PtyDirectHandles`, `watch`, respuestas OSC/ANSI | **Reemplazar** *(por `herdr-core` si pasa Gate F1; conservar como respaldo de Plan B-2)* |
| **`arccode-voice` (Feature `voice`)** | `crates/arccode-voice/src/lib.rs` | **45 / 1** | Stub base (`48 kHz`/`16 kHz`); pipeline `cpal`/`nnnoiseless`/`whisper-cli` pendiente F3 | **Conservar (construir en F3)** |
| **`arccode-ui` (`iced 0.14.0`, 14 archivos)** | `crates/arccode-ui/src/` | **5,987 / 15** | Vista chat, ajustes/sonda, paleta, diffs, Markdown, `i18n.rs`, temas AA, widget terminal CPU | **Reemplazar** *(sustituir UI/canvas CPU por `herdr-app` + suite AGY, o UI GPU Plan B; rescatar `i18n.rs`, tokens de `themes.rs` y flujos de configuración)* |

### 8.2 Requisitos Honestos de Instalación y Recursos en Windows para Principiantes

1. **Sistema operativo y arquitectura:** Windows 10 (1803+) o Windows 11 **x64 únicamente** por ahora *(el instalador Windows ARM64 de `herdr-app#115` sigue abierto)*.
2. **Aceleración gráfica:** GPU compatible con DX12 o Vulkan para renderizado fluido de `herdr-app` (GPUI) y `libghostty-vt`.
3. **Componentes incluidos / prerrequisitos:**
   - `conpty\conpty.dll` distribuida junto a `herdr-core` (sin requerir instalación manual del usuario).
   - **Advertencia explícita sobre `sh` en `PATH`:** la documentación de `herdr-core` indica que las plantillas y comandos con comillas en Windows requieren `sh` disponible en `PATH` (habitualmente provisto por **Git for Windows**, cuya presencia debe comprobar el asistente de primer inicio).
4. **Expectativa honesta de memoria RAM:**
   - El presupuesto histórico `< 40 MB` en reposo únicamente se alcanzó con `iced` en modo software `tiny-skia` (`29.82 MB` WS), a costa de lag CPU al escribir. Un entorno GPU nativo (`wgpu` DX12 midió `182.52 MB` WS) o la tríada desacoplada **`arccode-daemon` (~15–30 MB estimados) + `herdr-core` + `herdr-app` (GPUI)** consume más RAM que `tiny-skia` a cambio de fluidez real en escritura y terminal GPU, manteniendo aún un ahorro sustancial frente a entornos Electron/Chromium multi-ventana.

### 8.3 Impacto Exacto en `DECISIONS.md` y `scripts/check_policy.py`

Antes de escribir código de la Opción 1 (o de Plan B-1), deben enmendarse explícitamente en [`DECISIONS.md`](../../DECISIONS.md) los siguientes ADRs, y actualizar [`scripts/check_policy.py`](../../scripts/check_policy.py):

- **ADRs a enmendar:**
  - **`ADR-002`:** pasa de "`iced 0.14.0` con `tiny-skia` por defecto como única GUI" a **"Arquitectura desacoplada: `arccode-daemon` 100% Rust + cliente GUI `herdr-app` (GPUI) / `herdr-core` en Opción 1, con fallback a cliente Rust GPU en Plan B-1/B-2"**.
  - **`ADR-003`:** ampliar la lista cerrada o añadir sección de **componentes binarios/IPC externos permitidos (`herdr-core`, `herdr-app`)** y eventuales crates de transporte IPC si `arccode-daemon` se comunica vía Named Pipe / Unix Socket / HTTP autenticado, actualizando paralelamente `INTERNAL_CRATES` y `ALLOWED_EXTERNAL_CRATES` en [`scripts/check_policy.py`](../../scripts/check_policy.py) *(preservando intacto que `arccode-core` dependa exclusivamente de `serde` y `serde_json` sin I/O)*.
  - **`ADR-004`:** mantener JSON con `schema_version: 1` para toda configuración propia de ARCcode (`arccode-daemon`), documentando la coexistencia con los archivos propios de Herdr (`config.toml` de `herdr-core` y `themes/*.json` / `layouts/*.json` / `keys.json` de `herdr-app`) dentro de `HERDR_APP_HOME`, sin introducir parsers TOML dentro de `arccode-core`.
  - **`ADR-005`:** adelantar la transición de proceso único `mpsc` hacia **`arccode-daemon` local con API/IPC autenticada** desde Fase 1–2 en lugar de diferirlo a Post-v1.0.
  - **`ADR-007`:** diferenciar explícitamente las reglas de entorno entre **subprocesos sandboxed no interactivos** (scrubbing estricto) y **shells/CLIs interactivos del usuario** (cero `env_clear()`, preservación DPAPI/ACLs/OAuth, proxy `axum` estrictamente opt-in con inyección obligatoria de `session_token` / `ARCCODE_PROXY_TOKEN`).
  - **`ADR-011`:** actualizar de *"adopción conceptual sin embeber Herdr"* a **"integración desacoplada con `herdr-core` + `herdr-app` (Opción 1) conservando el detector híbrido VT/DSL + `--seq` para CLIs sin OSC 7501"**.
- **ADRs que permanecen intactos:** `ADR-001` (identidad `ARCcode`), `ADR-006` (dictado lazy `cpal` + `nnnoiseless` + `whisper-cli`), `ADR-008` (MCP Deferred Search y cero contaminación de skills), `ADR-009` (política de atajos de 5 zonas / `Shift+Esc` / `Mod+Shift+B` / `Mod+Shift+Backspace`, sincronizada con `keys.json`), `ADR-010` (única fuente de verdad en `D:\Test-repos\LlmCode`) y `ADR-012` (descubrimiento dinámico real, caché SQLite, sonda universal `20 s` y cero modelos fantasma).

---

## 9. Estrategia Segura de Transición Git y Plan por Fases (Fase 1 en Windows Real)

### 9.1 Estrategia Segura de Transición Git

El árbol de trabajo actual contiene **15 archivos modificados sin commit (`+1653/-270` LOC)** que elevan la suite a `91` tests y aportan correcciones valiosas independientes de la UI (como `AppSettings` en `schema.rs` y `arccode-storage/src/lib.rs`, la separación `ARCCODE_INTERNAL_SECRET_ENV_VARS` vs `PRESERVED_USER_ENV_VARS` en `platform/mod.rs`, `use_arccode_proxy: false` + `detect_initial_project_dir()` en `engine.rs`, y las 4 pruebas de regresión en `crates/arccode-runtime/src/lib.rs`), mezcladas con hotfixes experimentales de `iced`/`pty.rs` (`+593` LOC en `pty.rs` y cambios en `arccode-ui`).

Secuencia obligatoria antes de tocar código:

1. **Snapshot de rescate inmutable:** crear una rama y etiqueta de respaldo (por ejemplo `archive/pre-herdr-iced-pty-fixes` + tag `checkpoint/pre-pivot-91tests`) registrando exclusivamente los 15 archivos modificados actualmente rastreados, **sin añadir** archivos no rastreados externos al cambio.
2. **Protección estricta de `gemini-code-1797374567333.md`:** mantener ese archivo completamente intacto y sin seguimiento (`git status` limpio respecto a cambios propios, sin tocarlo ni añadirlo al índice).
3. **Extracción selectiva a `main` / rama de pivote:** conservar intactos los commits/parches valiosos de `arccode-core`, `arccode-storage` y `arccode-runtime` (`platform/`, `cli_adapters/`, `engine.rs`, tests de regresión), aislando los cambios descartables de `arccode-ui` / `pty.rs` en el snapshot de respaldo.

---

### 9.2 Plan por Fases (Con Gate Empírico en Windows Real en Fase 1)

#### Fase 1 — Spike Técnico y Gate Go/No-Go en Windows Real *(Obligatoria antes de construir nuevas funciones)*

1. **Instalación y aislamiento limpio:** validar en Windows 10/11 x64 la ejecución conjunta de `herdr-core` (`hc`), `herdr-app` (`HERDR_APP_HOME` aislado, `DO_NOT_TRACK=1`, sin `win98`) y el binario `arccode-daemon` conectado a `arccode-runtime` (corrigiendo el bloqueo HoL de `RuntimeEngine` moviendo `models.refresh*` y `verify_free` fuera del hilo de despacho de comandos).
2. **Pruebas empíricas obligatorias en hardware Windows real:**
   - **Prueba 1 (PowerShell):** arranque en frío y caliente de `pwsh.exe` (PowerShell 7) y `powershell.exe` (5.1) preservando el `$PROFILE` real del usuario, módulos y `PATH`.
   - **Prueba 2 (Cero lag de escritura):** tecleo sostenido y ráfagas de salida (`dir /s`, logs largos, edición TUI) midiendo fluidez visual en terminal GPU (`herdr-app`) y en el compositor de entrada.
   - **Prueba 3 (CLIs reales preinstalados):** lanzamiento de `opencode`, `claude`, `codex` y `gemini` conservando configuraciones, tokens OAuth y modelos del usuario (validando cero secuestro de env vars y modo proxy opt-in con `session_token` correcto).
   - **Prueba 4 (Confiabilidad `hc send` y procesos Windows):** verificar entrega de prompts multi-línea + `Enter` (`herdr-core#661`/`#8`), cierre limpio de sesiones Git Bash (`#638`) e impacto real del requisito `sh` en `PATH`.
3. **Criterios explícitos Go / No-Go:**
   - **GO Opción 1:** `pwsh` funcional y ágil con perfil real, cero lag percibido al teclear, los 4 CLIs conservan auth/modelos y el workaround de `hc send` (o `opencode serve` headless) es determinista sin crashes `herdr-app#2007`.
   - **Activar Plan B-1:** si `herdr-core` pasa todas las pruebas PTY/CLI pero `herdr-app` falla por `QuickJS SIGABRT` (`#2007`), IME o RAM/GPU excesiva.
   - **Activar Plan B-2:** si `herdr-core` falla el Gate de Windows (`#661`, `#638`, dependencia `sh` o latencia en `pwsh`).

#### Fase 2 — Agente Nativo Real, `ARCcode AGY` y Orquestación Multi-Agente

- Implementar el bucle nativo de herramientas en `arccode-runtime` (`needs_tools` real): `build`/`plan` (`Mod+Shift+B`), cadena progresiva `edit` (`Simple` -> `LineTrimmed` -> `BlockAnchor`), log *append-only* `SessionEvent`, compactación en 2 etapas preservando `reasoningEffort`/caché y evicción RAM real, Shadow Git + `/undo`/`/redo` atómicos y `ApprovalCoordinator` con permisos `(action, resource)`.
- Construir la suite `layouts/arccode.json` + `mods/arccode-*` (Modo Simplificado y Modo Ingeniería, selector de carpeta de proyecto, barra única sin cromo duplicado) o su equivalente en cliente GPU si aplica Plan B-1/B-2.
- Integrar el puente multi-agente híbrido (OSC 7501 + DSL VT de `agent_detect.rs` + `--seq`), coordinación de worktrees con el mediador de 6 recursos, y Parada de Emergencia (`Mod+Shift+Backspace` + `WindowsJobObject`).

#### Fase 3 — Memoria Compartida Engram MCP, Skills *Zero-Bloat*, Automaciones y Voz

- Exponer `arccode-storage` SQLite WAL+FTS5 como servidor MCP compatible con Engram (`rmcp 3.15.0`, 3 capas progresivas + passthrough opcional `ENGRAM_DATA_DIR`, cero `engram sync` en repos del usuario).
- Activar `rmcp` con *Deferred Tool Search* (`< 2,000` tokens base), carga bajo demanda de `SKILL.md` (ODD -> SDD + `/grill-me` + `session-profile-freeze`), motor de automaciones conversacionales locales (cron/timers/triggers en `arccode-daemon`) y pipeline lazy de voz en `arccode-voice` (`cpal` + `nnnoiseless` + `whisper-cli`, `0 MB` residual).

#### Fase 4 — Accesibilidad, Confort Diario y Ecosistema Comunitario Seguro

- Completar catálogo de temas `themes/*.json` + *Ink Nudge* WCAG AA + Alto Contraste / OLED, editor visual buscable de `keys.json` sin colisiones, preferencias de envío (`Enter`/`Ctrl+Enter`, cola/inmediato), `SetThreadExecutionState`, bandeja/segundo plano opcional, avisos `notify-rust` y navegador curado de `herdr-mod`/`herdr-layout` con compuerta obligatoria de revisión y aprobación humana.

#### Fase 5 — Endurecimiento, Auditoría Legal/Seguridad y Lanzamiento (`v1.0.0`)

- Auditoría integral anti-OOM y de `SecretRedactor` (verificando cero fuga de secretos hacia logs, `HERDR_APP_HOME`, mods o CLIs externos), recuperación ante caídas (*crash recovery*), verificación documental de avisos Apache-2.0 / MPL-2.0 (confirmando ausencia de fuentes `CC-BY-SA-3.0`), actualización sincronizada de `STATUS.md` y CI completo (`check_policy.py`, tests en Windows x64, macOS y Linux) hasta etiquetar `v1.0.0`.
