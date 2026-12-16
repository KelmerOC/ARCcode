# Investigación Técnica Fase 1: Herramientas/MCPs, Mediación Paralela y Sandbox Multi-SO (2026)

> **Alcance:** Solo investigación técnica verificada (año 2026) para el diseño de `LlmCode` en Rust. No se modificó código del repositorio.

---

## 1. Herramientas, MCPs y Navegación Ligera (Tema 4)

### 1.1 Estado del SDK oficial de MCP en Rust (`rmcp`)
- **Crate oficial:** [`rmcp`](https://crates.io/crates/rmcp) (organización `modelcontextprotocol`), acompañado de `rmcp-macros` (`#[tool]`, `#[prompt]`, `#[tool_router]`).
- **Versión estable verificada:** **`3.15.0`** (MSRV: Rust `1.88+`, runtime `tokio`).
- **Transportes soportados:** `transport-io` / `transport-child-process` (Stdio local) y `transport-streamable-http-server` (Streamable HTTP / SSE sobre `axum`).
- **Recomendación para `LlmCode`:** Usar `rmcp = "3.15.0"` con features `["server", "client", "macros", "transport-io"]` para actuar tanto de cliente MCP (conectando servidores externos) como de servidor MCP ligero si se exponen herramientas nativas.

### 1.2 Servidores MCP por defecto sin inflar el contexto
El principal cuello de botella en modelos ligeros/gratuitos es el **context bloat**: cargar 10+ servidores MCP tradicionales (GitHub, Notion, Supabase, scrapers completos) inyecta **50,000–150,000 tokens** de esquemas JSON en el prompt del sistema en cada turno.

**Estrategia recomendada para defaults:**
1. **Deferred Tool Search (carga diferida obligatoria):** Mantener en contexto base solo nombres e instrucciones mínimas (~1k–2k tokens) y resolver el esquema completo bajo demanda cuando el modelo busca una herramienta (`ENABLE_TOOL_SEARCH=true` o equivalente nativo en el cliente/orquestador).
2. **Set mínimo preconfigurado (3 piezas de alto valor / bajo footprint):**
   - **Workspace / Coding Tools (`coding-tools-mcp` o tools nativas del host):** Lectura paginada, parches multi-archivo y ejecución acotada a la raíz del proyecto, evitando proliferación de micro-tools.
   - **Documentación de librerías (`Context7`):** Footprint inicial mínimo (<200 tokens de definición) para consultar docs actualizadas bajo demanda.
   - **Búsqueda web limpia (`Exa` o `Fetch` ligero):** ~1.8k tokens totales de esquema; evitar scrapers pesados (ej. Firecrawl) por defecto y activarlos solo por proyecto.
3. **Regla para Git/GitHub:** Si el entorno tiene `gh` CLI autenticado, **omitir el servidor MCP de GitHub**; usar el shell ahorra miles de tokens de esquema.

### 1.3 Navegación web ligera para modelos gratuitos/pequeños
Sustituir Playwright MCP completo o volcados de DOM/árbol de accesibilidad enteros por el patrón **Snapshot Compacto + Referencias Cortas (`@e1`, `@e2`)**:

| Herramienta | Arquitectura / Motor | Consumo de Contexto y Latencia | Cuándo elegirla |
| :--- | :--- | :--- | :--- |
| **`agent-browser`** (Vercel Labs) | Binario nativo en **Rust** + daemon CDP (Chrome/Chromium) | **<50ms** por bucle; devuelve snapshot textual compacto con handles `@e1`, `@e2` (`click @e1`, `fill @e2 "..."`) | **Mejor opción por defecto** para agentes CLI/terminales ligeras y modelos gratuitos. |
| **`@playwright/cli`** (Microsoft) | Integrado en Playwright (`v1.59+`, Node/npm); soporta Chromium, Firefox y WebKit | Mismo patrón snapshot + `@ref`; incluye `playwright-cli install --skills` | Cuando se requiere **multi-navegador** (Firefox/WebKit) o generación de tests/traces Playwright. |
| **`Lightpanda`** | Navegador headless en **Zig** + V8 (sin renderizado gráfico/layout/GPU) | Ultra-bajo en RAM/CPU; **MCP nativo** y CDP; expone **Markdown limpio o árbol de accesibilidad semántico** | Para crawling/extracción en segundo plano o máquinas con poca RAM sin necesidad de píxeles. |
| **`chrome-devtools-mcp`** (Google) | MCP oficial sobre Chrome real (`npx chrome-devtools-mcp@latest`) | Más pesado (Chrome completo); expone consola con source-maps, red, Lighthouse y trazas LCP/CLS | Activación **bajo demanda** para depuración frontend avanzada, no como default permanente. |

---

## 2. Mediación ante Trabajo en Paralelo (Tema 6)

La industria ha abandonado los **advisory file locks** sobre un mismo directorio de trabajo porque un agente que cae o hace timeout deja locks huérfanos (deadlocks) y no resuelve ediciones semánticas adyacentes. El estándar en 2026 es aislar **Filesystem + Runtime + Integración**:

1. **Edición de archivos — Git Worktrees + Shadow Checkpoints:**
   - **Git Worktrees (`git worktree add`):** Cada agente paralelo recibe su propio directorio de trabajo y rama vinculados al mismo almacén `.git` (cero duplicación de historial, soporta `claude --worktree` nativamente). Los conflictos se resuelven de forma visible vía merge/diff secuencial al finalizar, nunca por sobrescritura silenciosa.
   - **Shadow Git / Checkpoints locales:** Antes de refactors riesgosos, el orquestador toma snapshots transitorios (commits ocultos en refs separadas o shadow trees) para rollback instantáneo si falla la suite de tests.
2. **Operaciones Git (`index.lock`):**
   - Cada worktree posee su propio archivo `index` (y su propio `index.lock`). **Regla estricta:** nunca lanzar dos procesos/agentes ejecutando `git add`/`commit`/`rebase` sobre el mismo worktree. Las operaciones sobre refs compartidas (merge final al branch principal) deben serializarse en una cola del orquestador.
3. **Ejecución de comandos e instalación de paquetes (`Cargo.lock`, `pnpm-lock.yaml`, `package-lock.json`):**
   - Aunque existan worktrees separados, los caches/stores compartidos (`cargo`, `pnpm` store) y lockfiles pueden sufrir contención o `SQLITE_BUSY`.
   - **Patrón:** Envolver instalaciones/builds en un **mutex/cola por lockfile** (o `flock` en el orquestador) para que solo un agente modifique el lockfile o compile contra un `target/` compartido a la vez, mientras otros esperan o usan caches de solo lectura.
4. **Reserva y detección de puertos locales (`EADDRINUSE`):**
   - Asignar puertos efímeros (`PORT=0`) o rangos dedicados por agente/worktree (ej. Agente 1 → `3001`, Agente 2 → `3002`), respaldado por un registro/lock ligero en el orquestador (ej. `.ports.lock` o tabla en SQLite) que libera el puerto al terminar el proceso hijo.
5. **Detección de cambios externos del usuario:**
   - Usar el crate `notify` (`v9.0.0`) con **debouncing agresivo (`500ms–1000ms`)** para evitar tormentas de eventos durante escrituras rápidas.
   - **No confiar solo en `mtime`** (colisiona en escrituras dentro del mismo milisegundo): combinar `mtime` + **hashing de contenido** (ej. BLAKE3/SHA-256) para confirmar si el usuario modificó realmente un archivo fuera de la app antes de invalidar contexto o lanzar alertas de conflicto.

---

## 3. Aislamiento (Sandbox) Multi-SO y CLIs Externos

### 3.1 Primitivas ligeras sin Docker obligatorio
| SO | Mecanismo ligero recomendado | Cómo funciona y qué bloquea | Notas clave |
| :--- | :--- | :--- | :--- |
| **Windows** | **Job Objects** + **AppContainer** *(y Restricted Tokens como fallback)* | **Job Objects:** límites de RAM/CPU y terminación en cascada del árbol de procesos (`KILL_ON_JOB_CLOSE`). **AppContainer:** aislamiento de kernel por capacidades (bloquea acceso a `C:\Users\<user>`, registro y red salvo concesión explícita). | **WSL2** es útil como entorno Linux opcional, pero comparte el `$HOME` de WSL salvo que se envuelva en namespace/contenedor dedicado. |
| **macOS** | **Seatbelt (`sandbox-exec`)** *(Apple Silicon macOS Tahoe+: **Apple Containerization Framework**)* | **`sandbox-exec -f profile.sb`:** aplica políticas MAC heredables a todos los subprocesos, devolviendo `EPERM` ante lecturas a `~/.ssh`, `~/.aws` o perfiles de navegador. **`container` CLI:** microVMs ligeras vía `Virtualization.framework` sin Docker Desktop. | `sandbox-exec` está oficialmente deprecado por Apple, pero sigue siendo el estándar de facto para confinamiento instantáneo de CLIs. |
| **Linux** | **Bubblewrap (`bwrap`)** + **Landlock LSM** (+ `seccomp-bpf` / **Sandlock**) | **`bwrap`:** namespaces de montaje/usuario sin root para mostrar solo el worktree. **Landlock:** restringe rutas y puertos TCP/UDP desde el kernel sin privilegios (~5ms de arranque en `Sandlock`). | Rendimiento prácticamente bare-metal; ideal para envolver cada agente. |

### 3.2 Compatibilidad con credenciales de CLIs externos sin exponer secretos (`~/.ssh`, `~/.aws`)
1. **Nunca montar `$HOME` completo** en el sandbox; montar exclusivamente el worktree/workspace del proyecto (lectura-escritura) y binarios/runtimes necesarios (solo lectura).
2. **Inyección selectiva de credenciales:** Pasar únicamente las variables de entorno o archivos de sesión específicos del CLI activo (o usar un **proxy local de credenciales/LLM** en el host que inyecte los headers de API sin que el proceso sandboxed vea las keys reales ni `~/.ssh`/`~/.aws`).
3. **Limpieza de entorno (Env Scrubbing)** antes de `spawn` + **egress allowlist** (solo endpoints de API necesarios y repositorios permitidos) para mitigar exfiltración por prompt injection.

### 3.3 Matriz comparativa de CLIs externos (2026)

| CLI | Binario | Modo No-Interactivo / Headless | Salida JSON / Streaming | Aprobaciones / Bypass | Cambio de modelo | Limitaciones reales observadas |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **Claude Code** | `claude` | `-p` / `--print` (auto-detecta no-TTY) | `--output-format json` o `stream-json`; `--json-schema` | `--allowedTools`, `--permission-mode acceptEdits\|plan`, `--dangerously-skip-permissions` | `--model <alias\|id>` | Sin cambio de modelo mid-turn; acoplado a bloques tool-use de Anthropic; soporta `--worktree`. |
| **Codex CLI** | `codex` | `codex exec "..."` | `codex exec --json` (JSONL); `--output-schema`, `--output-last-message` | `--yolo` / `--dangerously-bypass-approvals-and-sandbox` (default: `workspace-write`) | `-m` / `--model` | Sin cambio mid-turn; formato de parches y herramientas acoplado a OpenAI. |
| **Gemini CLI** | `gemini` | `-p` / `--prompt` (auto si stdin/stdout piped) | `--output-format json` o `stream-json` | `--approval-mode=yolo\|auto_edit\|plan` (`--yolo` deprecado) | `--model` (soporta routing Pro/Flash por config) | Sin cambio mid-turn manual en un mismo round-trip; acoplado al ecosistema Gemini. |
| **Antigravity CLI** | `agy` | `agy -p "..."` | PTY / texto (headless CI con `AGY_ADC_AUTH=true` + `gcloud auth application-default login`) | Según perfil/entorno | Por grupos de cuota | **Cuotas estrictas** en bloques de **5h y semanales** por grupo de modelo (`agy usage`), sin overage billing fluido; cuotas IDE vs CLI no siempre coinciden; distinto consumo headless vs TUI. |
| **OpenCode CLI** | `opencode` | `opencode run "..."` | `--format json` / `-f json` (JSONL) | Políticas de permisos en config | `--model provider/model` (75+ proveedores) | Selección de modelo al inicio de sesión/ejecución; cambio mid-turn requiere proxy externo. |
| **Cline CLI** | `cline` | Auto-headless con pipe/redirect o `--json` | `--json` (JSONL con `ts`, tipo y chunks) | `--auto-approve true` | Agnóstico de modelo (entre turnos) | Plan/Act estructurado; cambiar modelo **a mitad de un turno** aborta o corrompe el contexto activo. |
| **Kimi Code CLI** | `kimi` | `--prompt` / `-p` | `--output-format stream-json` (JSONL) | Flags de automatización / config | Multi-proveedor en inicio de sesión | Igual que los anteriores: sin fallback/switch dinámico mid-turn sin un router/proxy externo (ej. LLMoxy). |

> **Conclusión sobre cambio de modelo mid-turn:** Ninguno de estos CLIs soporta hot-swap confiable **a mitad de un turno** debido a diferencias en tokenizadores, esquemas de `tool_call` e historial. Para fallback automático por cuota/rate-limit, debe hacerse **entre turnos** (reiniciando/reanudando sesión) o mediante un **proxy LLM en el host**.

---

## 4. Versiones Estables Verificadas de Crates Rust Clave (2026)

| Propósito | Crate | Versión estable verificada | Recomendación técnica |
| :--- | :--- | :--- | :--- |
| **MCP SDK** | `rmcp` | **`3.15.0`** | SDK oficial (`modelcontextprotocol`), MSRV 1.88+, macros + Stdio/Streamable HTTP. |
| **Terminal PTY** | `portable-pty` | **`0.9.0`** | Abstracción multiplataforma (ConPTY en Windows, PTY en Unix) probada para envolver CLIs interactivos. |
| **File Watching** | `notify` | **`9.0.0`** *(rama 8.x: `8.2.0`)* | Combinar con debounce (500–1000ms) + hash de contenido (no solo `mtime`). |
| **Git** | `gix` (Gitoxide) vs `git2` vs `git` CLI | `gix` **`0.70.0`** / `git2` **`0.21.0`** | **`gix`** es puro Rust (sin C/FFI, fácil cross-compile) y el más rápido en *rev-walk* (~0.58s vs ~0.98s `git2` en 83k commits) y *tree-diffs*. **`git2`** sigue útil para flujos legacy (`rebase`/`push` complejos). **Evitar `Command::new("git")` en bucles** por el alto costo de spawn/parsing, salvo operaciones puntuales como `git worktree add` o invocaciones aisladas donde `git` aprovecha `fsmonitor`. |
| **SQLite** | `rusqlite` / `sqlx` | `rusqlite` **`0.44.0`** / `sqlx` **`0.9.1`** | Usar **`rusqlite`** (síncrono/embebido, cero overhead async) para estado local rápido (locks de puertos, checkpoints, sesiones) o **`sqlx`** si toda la capa de persistencia ya es `tokio` async con migraciones tipadas. |
