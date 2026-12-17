# Investigación Factual: OpenCode (`anomalyco/opencode`)

> **Fecha de verificación:** Diciembre de 2026  
> **Repositorio verificado:** [`anomalyco/opencode`](https://github.com/anomalyco/opencode) *(antes `sst/opencode`)* — `v2.5.1` (>233k ★, licencia **MIT**)

---

## 1. Arquitectura y Clientes

- **Estructura del monorepo:** Bun + Turborepo:
  - `packages/core`: lógica principal en **TypeScript + Effect**.
  - `packages/server`: servidor HTTP/SSE persistente (`opencode service` / `opencode serve`, autenticado con `OPENCODE_PASSWORD`, más `pairing.ts` y `remote-access.ts`), sincronizado por SSE hacia TUI, CLI headless (`opencode run --attach <url> --format json`), Web y escritorio.
  - `packages/tui`: interfaz TUI sobre `@opentui/solid`.
  - `packages/cli-rs`: componentes CLI nativos en Rust.
  - `packages/desktop`: cliente desktop principal migró de **Tauri v2** (`src-tauri/` + SolidJS) a **Electron** debido a inconsistencias de renderizado y rendimiento entre WebKitGTK/WebKit y WebView2 frente a Chromium. También existe implementación en Rust/WebGPU (*OpenCode Rune*) estructurada en capas `Schema -> Core & Protocol -> Server`.
- **Soporte de proveedores:** agnóstico a proveedor (>70 proveedores cloud y locales). Incluye catálogo remoto `models.dev` (`packages/core/src/models-dev.ts`, precios `USDPerMillionTokens`, cache read/write, límites y capacidades `MediaInput`, `MaxTokensField`) con snapshot tipado embebido offline (`models-dev/bundled.ts`).

---

## 2. Modos, Herramientas y Subagentes

- **Modos operativos (`packages/core/src/agent.ts`):**
  - `build` (`defaultID = "build"`): acceso completo.
  - `plan`: modo solo lectura (deniega ediciones por defecto y exige confirmación para `bash`), conmutable con `Tab`.
  - Control de iteraciones: `maxSteps` configurable fuerza un resumen de progreso en lugar de bucles infinitos.
- **Catálogo unificado de herramientas (`packages/core/src/tool.ts`, `packages/core/src/tool/plugin/`):**
  - `read`, `edit`, `write`, `patch`, `glob`, `grep`, `shell`, `webfetch`, `websearch`, `file-diff`, `todo`, `question`, `skill`, `subagent`, `wait`, `mcp-resource`, `codemode-worker`.
  - Todas comparten contrato `input`/`output` y pasan por `Permission.Service`.
- **Cadena progresiva de edición (`packages/opencode/src/tool/edit.ts`):**
  - Si la coincidencia exacta falla, desciende en cascada: `SimpleReplacer` -> `LineTrimmedReplacer` -> `BlockAnchorReplacer` (anclas de primera y última línea + similitud de Levenshtein interior) -> respaldos tolerantes a espacios, indentación, escapes y contexto.
  - **Limitación conocida en Windows:** sensible a discrepancias `CRLF` vs `LF` al aplicar reemplazos.
- **Integración LSP automática (`packages/schema/src/config/lsp.ts`, `lsp-event.ts`):** autoinstala y conecta servidores LSP (`astro`, `bash`, `clangd`, `deno`, `eslint`, etc.) para devolver diagnósticos de compilación y tipos tras editar archivos.
- **Subagentes asíncronos (`subagent.ts`, `session/subagent-job.ts`, `session/subagent-depth.ts`, `wait-guidance.ts`):** ejecutan subtareas en sesiones hijas aisladas con control de profundidad, guía anti-polling y resultado `<background-result kind="subagent">` al pasar a `idle`.

---

## 3. Sesiones, Compactación, Shadow Git y Permisos

- **Persistencia:** SQLite (`packages/effect-drizzle-sqlite`).
- **Compactación (`session/compaction.ts`, `compaction-background.ts`):**
  - Reserva un buffer libre de `max(15%, 16k tokens)`, conserva mensajes recientes verbatim (`metadata.keepID`) y precomputa resúmenes en segundo plano al acercarse al umbral o en ventanas `idle`.
  - **Bug histórico documentado (PRs `#14650` / `#16697`):** marcó inicialmente `time.compacted` sin liberar `state.output`/adjuntos en memoria ni desuscribir listeners UI o limitar buffers de salida, provocando fugas OOM reportadas de **20–70 GB** de RAM.
- **Shadow Git y `/undo` / `/redo` (`packages/core/src/snapshot.ts`, `session/revert.ts`):**
  - Repositorio Git sombra dirigido por contenido almacenado fuera del proyecto (`global.data/snapshot/<project_id>/<hash(worktree)>`).
  - Incluye **guarda `tooBroad`** que bloquea rutas como `/`, `$HOME` y `data_dir` (por ejemplo en repositorios de *dotfiles*).
  - Expone `files()`, `diff()` y `restore()` sincronizados con los mensajes de la sesión.
- **Permisos y atajos (`permission.ts`, `keybind.ts`, `command.ts`):**
  - Reglas ordenadas `(action, resource) -> allow | ask | deny` con aprobaciones asíncronas `Deferred` y decisiones persistidas.
  - **Bug histórico documentado (Issue `#64073`):** solicitudes de permiso con canales pendientes huérfanos sin cancelar al cerrar sesión dejaban tareas colgadas y pérdida de visibilidad de subagentes.
  - Teclado: `LeaderDefault = "ctrl+x"`, soporte multi-tecla, desactivación `"none"`/`false`, desacoplado en `Command.Definition` / `Invocation`.

---

## 4. Entorno, MCP y Comportamientos Medidos en Windows

- **Rutas reales de configuración y credenciales en Windows:**
  - Configuración: `%USERPROFILE%\.config\opencode\opencode.json[c]` (respeta `%XDG_CONFIG_HOME%`, fallback `%APPDATA%\opencode\`) y `%ProgramData%\opencode\`.
  - Autenticación: `%USERPROFILE%\.local\share\opencode\auth.json` (respeta `%XDG_DATA_HOME%`).
  - Binario observado en Windows: `%USERPROFILE%\.opencode\bin\opencode.exe`.
  - Variables override: `OPENCODE_CONFIG`, `OPENCODE_CONFIG_DIR`, `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, además de variables de proveedor (`ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, etc.) o `{env:...}` en JSON.
- **Modos de ejecución CLI:**
  - Interactivo TUI (`opencode`).
  - No interactivo / headless (`opencode run "..." --format json` / `-f json`, o adjunto a servidor persistente con `opencode serve` + `opencode run --attach http://localhost:4096 --format json`).
  - No soporta cambio dinámico de modelo a mitad de un turno (*mid-turn*) de forma nativa.
- **Issues Windows documentados (`#52266`, `#22414`, `#31629`):** ejecutar `git.exe` periódico sin el flag Win32 `CREATE_NO_WINDOW` (`0x08000000`) provocaba parpadeos constantes de ventanas negras de consola en Windows.
- **Prueba empírica real en Windows 11 (`opencode 1.17.18` dentro de `herdr-core v0.1.23`):**
  - TUI lista en **`6,390.6 ms`**.
  - Conservó **`1 MCP` (`pencil connected`)** y más de 10 proveedores configurados (`OpenCode Free`, `Cerebras`, `DeepSeek`, `Google`, `OpenRouter`, `ZenMux`, `Nvidia`, `Groq`, etc.) con **`0` errores `401`**.
  - Envío del comando `'/models'` vía `hc send`: **`616.0 ms`** (`ok=True`).
  - Consumo de memoria medido en ejecución activa: **`759.61 MB` Working Set**.
