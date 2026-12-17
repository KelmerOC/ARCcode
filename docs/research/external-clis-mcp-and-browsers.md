# Investigación Factual: CLIs Externos, MCP, Navegadores Ligeros y Crates Verificados

> **Fecha de verificación:** Diciembre de 2026  
> **Alcance:** Matriz comparativa de 7 CLIs de coding, hallazgos verificados de Google Antigravity (`agy`) y `claude-squad`, protocolo MCP (`rmcp`), herramientas de navegación web ligera y versiones estables verificadas en `crates.io` / `npm`.

---

## 1. Matriz Comparativa de 7 CLIs Externos de Coding (2026)

| CLI | Binario | Modo headless / no-interactivo | Salida estructurada | Flags de aprobación / permisos | Selección de modelo | Limitaciones verificadas |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **Claude Code** | `claude` | `-p` / `--print` (auto-detecta no-TTY) | `--output-format json` / `stream-json`; `--json-schema` | `--allowedTools`, `--permission-mode acceptEdits\|plan`, `--dangerously-skip-permissions` | `--model <alias\|id>` | Sin cambio de modelo mid-turn; acoplado a `tool_use` de Anthropic; soporta `--worktree`. |
| **Codex CLI** | `codex` | `codex exec "..."` | `codex exec --json` (JSONL); `--output-schema`, `--output-last-message` | `--yolo` / `--dangerously-bypass-approvals-and-sandbox` (default: `workspace-write`) | `-m` / `--model` | Sin cambio mid-turn; formato de parches y tools acoplado a OpenAI (`/v1/responses`). |
| **Gemini CLI** | `gemini` | `-p` / `--prompt` (auto si piped) | `--output-format json` / `stream-json` | `--approval-mode=yolo\|auto_edit\|plan` (`--yolo` deprecado) | `--model` (routing Pro/Flash por config) | Sin cambio manual mid-turn; acoplado al ecosistema Gemini. |
| **Antigravity CLI** | `agy` | `agy -p "..."` | PTY / texto o `--output-format stream-json` (headless CI con `AGY_ADC_AUTH=true` + `gcloud auth application-default login`) | Según perfil/entorno | Por grupos de cuota | Cuotas en bloques de **5 h y semanales** por grupo (`agy usage`); cuotas IDE vs CLI pueden diferir; auth Google/ADC propietaria cerrada. |
| **OpenCode CLI** | `opencode` | `opencode run "..."` (o `opencode serve` + `--attach`) | `--format json` / `-f json` (JSONL) | Políticas de permisos en config | `--model provider/model` (75+ proveedores) | Selección al inicio de sesión/ejecución; sin cambio mid-turn nativo. |
| **Cline CLI** | `cline` | Auto-headless con pipe/redirect o `--json` | `--json` (JSONL con `ts`, tipo y chunks) | `--auto-approve true` | Agnóstico de modelo (entre turnos) | Plan/Act estructurado; cambiar modelo a mitad de turno aborta o corrompe contexto. |
| **Kimi Code CLI** | `kimi` | `--prompt` / `-p` | `--output-format stream-json` (JSONL) | Flags de automatización / config | Multi-proveedor al iniciar | Sin switch dinámico mid-turn sin proxy externo. |

**Hallazgo transversal:** ninguno de los 7 CLIs soporta cambio confiable de modelo a mitad de un turno (*mid-turn*) debido a incompatibilidades entre tokenizadores, formatos de `tool_call` e historiales activos; los cambios ocurren entre turnos o tras un proxy externo.

---

## 2. Hallazgos Específicos: Google Antigravity (`agy`) y `claude-squad`

### 2.1 Google Antigravity (`agy` CLI / IDE / App)
Fuentes verificadas: `antigravity.google/llms.txt`, `docs/cli/reference.md`, `docs/features.md`, `docs/skills.md`, `google-antigravity/antigravity-sdk-python`.
- **`/swarm`:** orquestación multi-agente sobre tablero compartido (`read_board`, `post_message`, `swarm_wait` sin consumo mientras duerme), menciones `@nombre` / `@all` para despertar workers y asignación de modelo por rol.
- **Workspaces aislados (`inherit`, `share`, `branch`):** en `/swarm` y `invoke_subagent`; `kill` elimina el workspace `share`/`branch`, exigiendo integrar cambios antes de terminar el worker.
- **`/grill-me` y `/plan`:** entrevista paso a paso con opciones recomendadas (`/grill-me`) previa a `/plan` o `/swarm`.
- **Skills progresivas (`SKILL.md`):** cargan desde `<workspace>/.agent/skills/` o `~/.gemini/config/skills/`; todas las skills activas, subagentes, workflows y MCPs comparten un **presupuesto techo estricto de 20,000 tokens**.
- **Cuotas y SDK:** `agy usage` / `/usage` muestra consumo por bloques de 5 horas y semanales; configuración en `~/.gemini/antigravity-cli/settings.json`; SDK Python oficial `google-antigravity/antigravity-sdk-python`.

### 2.2 `claude-squad` (`smtg-ai/claude-squad`)
- **`SendPrompt` en PTY:** al inyectar prompts multilínea, escribe el cuerpo completo, espera **`100 ms`** para que el TUI procese el pegado sin confundir `\r` con envío prematuro, y luego envía `Enter`.
- **Diffs en 2 niveles:** estadísticas ligeras tipo `git diff --numstat` para tarjetas/resumen y diff completo únicamente bajo foco.
- **Limitación observada:** depende de `tmux` externo y realiza polling con `tmux capture-pane` + hash SHA-256 de pantalla completa (incompatible con Windows nativo y costoso en asignaciones de memoria).

---

## 3. Protocolo MCP (`rmcp`) y Navegación Web Ligera

- **SDK oficial MCP en Rust:** [`rmcp`](https://crates.io/crates/rmcp) **`3.15.0`** (`modelcontextprotocol`, MSRV Rust `1.88+`, runtime `tokio`), acompañado de `rmcp-macros` (`#[tool]`, `#[prompt]`, `#[tool_router]`). Transportes: `transport-io` / `transport-child-process` (Stdio) y `transport-streamable-http-server` (Streamable HTTP / SSE sobre `axum`).
- ***Context bloat* vs *Deferred Tool Search*:** cargar 10+ servidores MCP tradicionales inyecta **50,000–150,000 tokens** de esquemas JSON por turno. Con carga diferida (`ENABLE_TOOL_SEARCH=true` o equivalente), el footprint inicial baja a ~**1,000–2,000 tokens**; como referencia de footprints mínimos, `Context7` ocupa `< 200` tokens iniciales, `Exa` / `Fetch` ~`1,800` tokens, y usar `gh` CLI autenticado evita cargar esquemas MCP completos de GitHub.

| Herramienta web | Arquitectura / Motor | Latencia y consumo de contexto | Caso de uso observado |
| :--- | :--- | :--- | :--- |
| **`agent-browser`** (Vercel Labs) | Binario nativo en **Rust** + daemon CDP (Chrome/Chromium) | **< 50 ms** por bucle; snapshot textual compacto con referencias `@e1`, `@e2` (`click @e1`, `fill @e2 "..."`). | Agentes CLI y modelos gratuitos con ventana limitada. |
| **`@playwright/cli`** (Microsoft) | Integrado en Playwright (`v1.59+`, Node/npm); Chromium, Firefox y WebKit | Mismo patrón snapshot + `@ref`; incluye `playwright-cli install --skills`. | Escenarios multi-navegador (Firefox/WebKit) o generación de tests/traces Playwright. |
| **`Lightpanda`** | Navegador headless en **Zig** + V8 (sin renderizado gráfico/layout/GPU) | Muy bajo en RAM/CPU; **MCP nativo** y CDP; expone Markdown limpio o árbol de accesibilidad. | Crawling/extracción en segundo plano sin necesitar píxeles. |
| **`chrome-devtools-mcp`** (Google) | MCP oficial sobre Chrome real (`npx chrome-devtools-mcp@latest`) | Mayor peso (Chrome completo); expone consola con source-maps, red, Lighthouse y LCP/CLS. | Depuración frontend avanzada bajo demanda. |

---

## 4. Crates Rust y Paquetes Verificados (`crates.io` / `npm`, Diciembre de 2026)

### 4.1 Frameworks UI Desktop (Comparativa Técnica)

| Framework | Versión verificada | Lenguaje / Motor | RAM aprox. documentada | Notas técnicas verificadas |
| :--- | :--- | :--- | :--- | :--- |
| **`iced`** | `0.14.0` | 100% Rust (`wgpu` DX12/Metal/Vulkan + fallback CPU `tiny-skia`) | ~20–40 MB (`tiny-skia`: `29.82 MB` WS medidos; `wgpu` DX12: `182.52 MB` WS medidos) | `pane_grid` integrado, arquitectura Elm; requiere widget custom para terminal (`alacritty_terminal`). |
| **`gpui`** | `0.3.0` *(Zed standalone)* | 100% Rust GPU | ~40–80+ MB | Tipografía y renderizado GPU 120 fps; madurez en Windows detrás de macOS/Linux. |
| **`eframe` (`egui`)** | `0.38.0` (`egui_dock 0.23.0`) | 100% Rust | ~15–30 MB | Inmediato (IMGUI), docking maduro con `egui_dock`. |
| **`slint`** | `1.19.0` (`1.19.1`) | Rust + DSL `.slint` | ~25–45 MB | Licencia dual GPLv3 / Comercial. |
| **`dioxus`** | `0.7.10` (`0.8.0-alpha` pruebas) | Rust (`rsx!`) + WebView del SO | ~30–70 MB | Usa WebView del SO + CSS completo. |
| **`tauri`** | `2.13.0` (`2.13.1`) | Rust + WebView2/WebKitGTK + TS/JS | ~30–60 MB reposo (60–150 MB activo WebView2) | Paquetes frontend: `@tauri-apps/api 2.13.0`, `solid-js 2.0.0`, `preact 11.3.0`, `svelte 5.61.0`, `@xterm/xterm 6.0.0`. Diferencias WebView2 vs WebKitGTK motivaron la migración de OpenCode a Electron. |

### 4.2 Crates Rust de Núcleo, Red, Terminal, Git y SO

| Crate | Versión estable verificada | Notas técnicas verificadas |
| :--- | :--- | :--- |
| `tokio` | `1.54.2` | Runtime asíncrono, canales, timers y subprocesos. |
| `reqwest` | `0.13.5` | Cliente HTTP/SSE; feature `rustls` (en `0.13.5` reemplaza a `rustls-tls`) + `stream` (`bytes_stream()` sin parser SSE incluido). |
| `axum` | `0.8.9` | Servidor HTTP/1.1 + SSE sobre pila Tokio/Hyper compartida con `rmcp`. |
| `serde` / `serde_json` | `1.0.230` / `1.0.157` | Serialización y parsing JSON. |
| `rusqlite` | `0.44.0` | SQLite síncrono/embebido (`features = ["bundled"]` incluye SQLite + FTS5 sin `libsqlite3-dev`). Alternativa async: `sqlx 0.9.1`. |
| `rmcp` | `3.15.0` | SDK oficial MCP (`MSRV 1.88+`). |
| `portable-pty` | `0.9.0` | Abstracción ConPTY / POSIX PTY (`CommandBuilder::new()` reconstruye env desde Registro en Windows). |
| `alacritty_terminal` / `vte` | `0.26.0` / `0.15.0` | Máquina de estado VT100/ANSI. |
| `notify` | `9.0.0` *(rama `8.x`: `8.2.0`)* | File watching (**exige MSRV Rust `1.91+`**); recomendado combinar con debounce (500–1000 ms) + hash de contenido además de `mtime`. |
| `gix` vs `git2` | `0.70.0` vs `0.21.0` | `gix` es 100% Rust (sin C/FFI); en benchmark de *rev-walk* sobre 83k commits: **~0.58 s (`gix`) vs ~0.98 s (`git2`)**. |
| `tiktoken-rs` | `0.12.1` | Conteo BPE local (`MSRV 1.85.0`). |
| `keyring` | `4.2.0` | Credential Manager / Keychain / Secret Service (`gnome-keyring`, `kwallet`, `keyutils`). |
| `notify-rust` | `4.19.0` | Notificaciones nativas por SO. |
| `directories` | `6.0.0` | Rutas estándar de config, datos y caché por SO. |
| `windows-sys` | `0.101.0` | Bindings Win32 (`JobObjects`, ACLs, Tokens, `SetThreadExecutionState`). |
| `libc` | `0.2.191` | Primitivas POSIX (`setpgid`/`killpg`, Landlock LSM). |
