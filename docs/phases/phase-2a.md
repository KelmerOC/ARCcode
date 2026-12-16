# Fase 2a: Terminal PTY Interactiva, Mediador, Sandbox y 2 CLIs Piloto (`v0.2a.0-sandbox-pty`)

> **Dependencias previas:** [Fase 1 (`v0.1.0-mvp`)](phase-1.md)  
> **Documento rector:** [`../plan_maestro_arccode.md`](../plan_maestro_arccode.md)  
> **Etiqueta Git de cierre:** `v0.2a.0-sandbox-pty`

---

## 1. Objetivo
Construir y endurecer el entorno de ejecución seguro multiplataforma: terminal PTY interactiva completa, proxy local multi-protocolo, mediador de concurrencia de 6 recursos, sandbox por sistema operativo, Modo Turbo con Shadow Checkpoints, diffs/reversión granular por agente y 2 adaptadores CLI piloto.

---

## 2. Alcance Completo
- **Terminal PTY interactiva completa:**
  - `portable-pty 0.9.0` + `alacritty_terminal 0.26.0` sobre widget custom `Canvas`/`Shader` en `iced 0.14.0`, soporte IME completo (`Preedit`/`Commit`), pass-through estricto de teclas de shell/TUI, **escape único y visible `Shift+Esc`** con píldora en cabecera, contador `content_seq` del búfer VT y exportación de **guarda anti-anidamiento `ARCCODE_ENV=1`** + `ARCCODE_PANE_ID` (bloquea auto-lanzamiento recursivo de `tmux` en dotfiles).
- **Proxy local multi-protocolo (`axum 0.8.9` en `127.0.0.1`):**
  - Rutas entrantes diferenciadas (`/v1/chat/completions`, `/v1/responses`, `/v1/messages`) que traducen peticiones hacia los combos de ARCcode e inyectan credenciales en el host para CLIs compatibles con `BASE_URL` sin exponer claves al sandbox (conservando `session_id` sticky y keepalive SSE en `<think>`).
- **Mediador completo de 6 recursos (`arccode-runtime::mediator`):**
  1. **Archivos:** Git Worktrees externos (`git worktree add` con ramas slugificadas y verificación estricta de `.git` al limpiar) en `data_local_dir/worktrees/` y **repositorio shadow git externo** en `data_local_dir/checkpoints/<project_hash>/` para carpetas sin `.git`, protegido por la **guarda `tooBroad`** (bloquea `/`, `$HOME` y `data_local_dir` para proteger repositorios de *dotfiles*).
  2. **Git `index.lock`:** 1 index por worktree + cola serializada (`GIT_Q`) para integraciones hacia la rama principal.
  3. **Paquetes y builds:** Mutex por lockfile (`Cargo.lock`, `package-lock.json`, `pnpm-lock.yaml`, `uv.lock`) ejecutado dentro de cada worktree coordinando caches compartidos (`target/`, `pnpm` store).
  4. **Puertos locales (`EADDRINUSE`):** Tabla SQLite `port_leases` (`PORT=0` o rangos dedicados) con liberación garantizada al morir el proceso o en crash/emergencia.
  5. **Límites globales de comandos:** Semáforo del preset de consumo.
  6. **Cambios externos del usuario:** `notify 9.0.0` (debounce 500–1000 ms + firma `FNV-1a 64-bit std + len + mtime`), pausando la escritura del agente y bloqueando `GIT_Q` sobre la ruta editada externamente.
- **Sandbox multi-SO (`arccode-runtime/src/platform/`):**
  - **Windows (`windows-sys 0.101.0`):** Default compatible = Job Objects (`KILL_ON_JOB_CLOSE` + cuotas RAM/CPU) + **`CREATE_NO_WINDOW` obligatorio en todos los subprocesos** (`git.exe`, CLIs) + Restricted Token + ACL dedicada al worktree + Env Scrubbing + Proxy localhost; **AppContainer** como perfil estricto opcional.
  - **macOS:** Seatbelt (`sandbox-exec -f profile.sb`) con `EPERM` en `~/.ssh`, `~/.aws` y perfiles de navegador (y soporte opcional Apple Containerization en Tahoe+).
  - **Linux (`libc 0.2.191`):** `bwrap` + Landlock LSM (+ `seccomp-bpf` opcional).
  - **Sesiones OAuth de CLIs:** Montaje **RW acotado exclusivamente** al archivo/directorio de sesión del CLI seleccionado para permitir OAuth refresh sin `EROFS`/`EPERM`, bloqueando el resto de `$HOME`, `~/.ssh` y `~/.aws`.
- **Modo Turbo, Checkpoints, `/undo`/`/redo` sincronizado, Parada Completa y Diffs Lazy 2 Niveles:**
  - Guardrails no desactivables en Modo Turbo + Shadow Checkpoints automáticos previos.
  - **`Undo`/`Redo` sincronizado (`/undo`, `/redo`):** Reversión/reaplicación atómica de **conversación CIR + Shadow Git** respetando la guarda `tooBroad`.
  - Parada de Emergencia completa (`Mod+Shift+Backspace`) desde cualquier zona (incluida `EmbeddedTerminal`), cancelando `oneshot` pendientes, matando árbol de procesos (`Job Object` / `killpg` vía `libc`), cerrando WAL, liberando leases/mutex, conservando borradores y ofreciendo *"Inspeccionar cambios"* o *"Revertir al último checkpoint"*.
  - **Diffs lazy en 2 niveles:** Estadísticas ligeras `numstat` para tarjetas de agentes y panel hunk-por-hunk (`gix 0.70.0` `default-features = false` + `git` CLI para merge/apply) cargado solo al enfocar, más reversión de cambios de un solo agente.
- **Base del Motor Híbrido Multi-CLI (Herdr) y 2 Adaptadores CLI piloto (`claude`, `opencode`):**
  - Módulos aislados (`src/cli_adapters/claude.rs`, `src/cli_adapters/opencode.rs`) con **manifiestos declarativos por región en JSON (`schema_version: 1`, 0 crate `toml`/`regex`)** evaluados en `arccode-core` mediante un **DSL declarativo en Rust puro (`std`, inmune a ReDoS)** con primitivos `prefix`, `contains`, `contains_all`, `char_range`, `min_repeat`, `column_zero` y `not` + secuencias **OSC (`osc_title`/`osc_progress`)** + hook mínimo **`SessionStart` únicamente** (cero hooks pesados por tool call).
  - **`PendingIdleConfirmation`** (3 re-chequeos cada 100 ms, tope 700 ms anti-parpadeo), **`IdleScreenScanSkipInput`** (`content_seq` -> 0% CPU en reposo) y **`AgentJobTracker (pid, start_token)`** contra `Ctrl+Z` y reciclaje de PID.

---

## 3. Módulos Esperados (referencia)
- `arccode-runtime/src/{proxy_axum.rs, mediator/{mod.rs, worktrees.rs, lockfiles.rs, ports.rs, watcher.rs}, platform/{windows.rs, macos.rs, linux.rs}, cli_adapters/{mod.rs, claude.rs, opencode.rs}}`
- `arccode-storage/src/{checkpoints.rs, shadow_git.rs}`
- `arccode-ui/src/widgets/{terminal.rs, diff_viewer.rs}`

---

## 4. Espacios Listos para Crecer
- Interfaz `ExternalCliAdapter` validada en producción para añadir los 5 CLIs restantes en Fase 2b sin tocar mediador ni sandbox.
- Capa `platform/` aislada por SO lista para futuras políticas de aislamiento.

---

## 5. Comprobaciones Prácticas de Cierre (DoD)
- [x] **Paralelismo sin choques:** 2–3 tareas editando en paralelo sin corrupción de archivos, `index.lock` ni `EADDRINUSE`, incluyendo prueba explícita de **mutex en `Cargo.lock`/`package-lock` en paralelo**.
- [x] **Cambios externos, `/undo`/`/redo` y guarda `tooBroad`:** Edición externa del usuario detectada en `< 1.5 s` y jamás pisada; `/undo` y `/redo` revierten/rehacen CIR + archivos atómicamente; **guarda `tooBroad` rechaza `/`, `$HOME` y `data_dir` en un repo de *dotfiles* de prueba**; reversión de 1 agente deja intactos a los demás (con y sin `.git`).
- [x] **Seguridad real y motor híbrido en 3 SOs:** CLI externo (`claude`/`opencode`) autenticado vía proxy `axum` u OAuth acotado dentro del sandbox **sin acceso a `~/.ssh` ni `~/.aws`** en Windows (`CREATE_NO_WINDOW` verificado, 0 flashes), macOS y Linux; **`PendingIdleConfirmation`** evita falsos `Done` entre tool calls, **`IdleScreenScanSkipInput`** mantiene 0% CPU en reposo y **`AgentJobTracker`** tolera `Ctrl+Z` sin romper la sesión.
- [x] **PTY, `ARCCODE_ENV=1` y Parada de Emergencia:** Vim/Lazygit dentro de `EmbeddedTerminal` recibe `Ctrl+C`, `Esc`, `Tab` y `F1–F4` sin secuestro; `ARCCODE_ENV=1` evita anidamiento de `tmux`; `Shift+Esc` devuelve el foco; `Mod+Shift+Backspace` mata árbol de procesos incluso con foco en PTY y conserva borradores.
- [x] `STATUS.md` actualizado y tag **`v0.2a.0-sandbox-pty`** en `main`.
