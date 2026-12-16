# STATUS.md — Estado Vivo del Proyecto ARCcode

> **Última actualización:** 2026-12-16  
> **Ruta oficial del repositorio:** `D:\Test-repos\LlmCode` *(100% de la documentación base, investigación, diagramas y auditoría residen aquí sin dependencias externas)*  
> **Fase actual:** Fase 2a completada (`v0.2a.0-sandbox-pty`); pendiente validación interactiva del usuario antes de Fase 2b  
> **Último tag verde (Win / macOS / Linux):** `v0.2a.0-sandbox-pty` *(checks locales y release Windows `gnu` en verde; CI Win/macOS/Linux en `.github/workflows/ci.yml`)*

---

## 1. Avance por Fases

| Fase | Tag objetivo | Estado | Resumen |
| :--- | :--- | :--- | :--- |
| **Planificación (Fases 1–5 + GitHub Top 10 / Multi-CLI)** | — | **Completado** | Investigación real (5 informes, incl. Top 10 GitHub y Multi-CLI Herdr), Plan Maestro, 5 diagramas, `ADR-001..011` y Auditoría `High`+`Neon`. |
| **Fase 0: Cimientos** | `v0.0.0-foundation` | **Completado** | Workspace Rust `1.91+` (`edition = 2024`), 5 crates esqueleto, 5 traits base, `schema_version: 1` + migrador `.bak`, `scripts/check_policy.py` y CI multi-SO. |
| **Fase 1: MVP Usable** | `v0.1.0-mvp` | **Completado** | `arccode-core`, `Build`/`Plan` (`Mod+Shift+B`), descubrimiento real `/models` + `/api/tags` (0 modelos fantasma), caché SQLite v2, sonda universal de 20 s (`max_tokens: 1`) sobre todos los modelos filtrados (`✓ Gratis`, `✕` degradado al fondo, `Solo pago`), saneamiento de errores, `tiny-skia` por defecto con override `ICED_BACKEND`, barra inferior acotada sin desborde, combos/CIR (499/evicción), `CREATE_NO_WINDOW`, `TabState::Unbuilt`, *Ink Nudge* AA + Markdown nativo, memoria Engram 3 capas e UI `iced 0.14.0` ES/EN. |
| **Fase 2a: PTY, Mediador y Sandbox** | `v0.2a.0-sandbox-pty` | **Completado** | PTY (`portable-pty` + `alacritty_terminal` widget `iced`, IME, `Shift+Esc`, `ARCCODE_ENV=1`), proxy `axum` (`/v1/chat/completions`, `/v1/responses`, `/v1/messages`), Mediador 6 recursos (Worktrees, `shadow_git` con guarda `tooBroad`, `GIT_Q`, mutex lockfiles, `port_leases`, watcher `notify` `< 1.5 s`), Sandbox multi-SO (`WindowsJobObject` + `CREATE_NO_WINDOW` / Seatbelt / `bwrap` + Landlock), Modo Turbo + `/undo`/`/redo` + Parada de Emergencia completa, diffs `numstat`/`gix` + reversión por agente, motor híbrido JSON/OSC (`PendingIdleConfirmation`, `IdleScreenScanSkipInput`, `AgentJobTracker`) y 2 CLIs piloto (`claude`, `opencode`) con Matriz de Honestidad en UI. |
| **Fase 2b: Multi-Agente y Orquestación** | `v0.2b.0-multiagent` | Pendiente | Vista Herdr (`PendingIdle`, `IdleSkip`, `AgentJobTracker`, `agent_blocked`, 100 ms pre-Enter, `--seq`, `explain`), Cola FIFO, `/grill-me`, `/swarm`, resto CLIs. |
| **Fase 3: MCPs, Skills y Voz** | `v0.3.0-mcp-voice` | Pendiente | `rmcp` + Deferred Search, Skills (0 contaminación, techo 20K tok), GenUI nativa `iced`, voz lazy `whisper-cli`, multitarea. |
| **Fase 4: Personalización y Portabilidad** | `v0.4.0-custom` | Pendiente | 3 perfiles atajos (`Mod+Shift+B`), temas JSON (*Ink Nudge* AA/`OLED`), `pane_grid`, primer inicio, backup sin secretos. |
| **Fase 5: Endurecimiento y Lanzamiento** | `v1.0.0` | Pendiente | Presets calibrados, crash recovery, auditoría anti-OOM/Secret Redactor, instaladores firmados. |

---

## 2. Presupuesto Objetivo vs. Métricas Medidas

| Métrica | Presupuesto objetivo | Medición actual | Estado |
| :--- | :--- | :--- | :--- |
| **RAM en reposo (sin proyectos)** | `< 40 MB` (`< 0.5% CPU`, `0 FPS`) | `29.82 MB` WS (`10.91 MB` Priv) con `ICED_BACKEND=tiny-skia`; `182.52 MB` WS (`219.53 MB` Priv) con `wgpu` DX12 (release `35.17 MB` con `strip=true`, Win11, `Start-Process` 3 s) | Cumple `< 40 MB` en `tiny-skia`; driver `wgpu` DX12 excede por GPU buffers |
| **Ventana minimizada / 2.º plano** | `0% GPU` (`wgpu`) / `0% CPU render` (`tiny-skia`) | Timers pausados al perder foco (`Subscription::none`); pendiente GPU profiler visual | Parcial F1 (validación usuario) |
| **RAM con 1 proyecto activo** | `< 120 MB` (`< 3% CPU` en espera) | `29.82 MB` WS (`tiny-skia`) / `182.52 MB` WS (`wgpu` DX12) + `TabState::Unbuilt` (`catalog_models=0` iniciales, 11/12 pestañas sin construir en `--smoke-test`) | Cumple en `tiny-skia`; `wgpu` DX12 sobre presupuesto por driver GPU |
| **RAM con 3 proyectos (2 hibernados)** | `< 220 MB` | *Sin medir (pre-implementación)* | Pendiente F3 |
| **Tokens base MCP (Deferred Search)** | `< 2,000` tokens (3 defaults) | *Sin medir (pre-implementación)* | Pendiente F3 |
| **Skills de usuario sin activar** | `0` tokens inyectados | *Sin medir (pre-implementación)* | Pendiente F3 |
| **Latencia voz (`whisper-cli` `small-q5_0`)** | `2–5 s` en frío; `0 MB` RAM residual | *Sin medir (pre-implementación)* | Pendiente F3 |

---

## 3. Tareas en Curso y Bloqueos

- **En curso:** Fase 2a (`v0.2a.0-sandbox-pty`) completada con las 5 correcciones pre-2b aplicadas (PTY reactivo con `Ctrl+C`/colores/resize/selector, layout 3 bandas sin desborde, Paleta legible sin IDs crudos, sonda OpenRouter corregida y versión dinámica `0.2.0-sandbox-pty`) y verificada (`84` tests workspace: 36 core + 25 runtime + 9 storage + 13 ui + 1 voice, `fmt --check`, `check --all-targets`, `clippy -D warnings`, `cargo tree -p arccode-core`, `check_policy.py`, `--smoke-test` y release `43.95 MB`); pendiente validación interactiva del usuario antes de iniciar **Fase 2b (`v0.2b.0-multiagent`)**.
- **Bloqueos abiertos / Notas de entorno local:** En este host Windows se usa `+stable-x86_64-pc-windows-gnu` (`1.99.0`) con `WinLibs mingw64\bin` al frente de `$env:PATH` de sesión (por ausencia de `link.exe` MSVC y precedencia de `llvm-mingw`). `arccode` usa `tiny-skia` por defecto en el arranque (override disponible vía `ICED_BACKEND=wgpu`), logrando **`29.82 MB` WS (`10.91 MB` Private)** en reposo (dentro del objetivo `< 40 MB`). La ejecución en macOS/Linux queda en `.github/workflows/ci.yml`.
- **Regla operativa:** Todo commit/PR que cierre un hito debe actualizar este archivo en el mismo cambio (ver [`AGENTS.md`](AGENTS.md)).
