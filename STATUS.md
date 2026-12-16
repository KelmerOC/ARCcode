# STATUS.md — Estado Vivo del Proyecto ARCcode

> **Última actualización:** 2026-12-16  
> **Ruta oficial del repositorio:** `D:\Test-repos\LlmCode` *(100% de la documentación base, investigación, diagramas y auditoría residen aquí sin dependencias externas)*  
> **Fase actual:** Fase 1 completada (`v0.1.0-mvp`); pendiente validación visual/interactiva del usuario antes de Fase 2a  
> **Último tag verde (Win / macOS / Linux):** `v0.1.0-mvp` *(checks locales y release Windows `gnu` en verde; CI Win/macOS/Linux en `.github/workflows/ci.yml`)*

---

## 1. Avance por Fases

| Fase | Tag objetivo | Estado | Resumen |
| :--- | :--- | :--- | :--- |
| **Planificación (Fases 1–5 + GitHub Top 10 / Multi-CLI)** | — | **Completado** | Investigación real (5 informes, incl. Top 10 GitHub y Multi-CLI Herdr), Plan Maestro, 5 diagramas, `ADR-001..011` y Auditoría `High`+`Neon`. |
| **Fase 0: Cimientos** | `v0.0.0-foundation` | **Completado** | Workspace Rust `1.91+` (`edition = 2024`), 5 crates esqueleto, 5 traits base, `schema_version: 1` + migrador `.bak`, `scripts/check_policy.py` y CI multi-SO. |
| **Fase 1: MVP Usable** | `v0.1.0-mvp` | **Completado** | `arccode-core`, `Build`/`Plan` (`Mod+Shift+B`), descubrimiento real `/models` + `/api/tags` (0 modelos fantasma), caché SQLite v2 con normalización y orden inteligente garantizados, sonda real por clave `maxOutputTokens: 1` (`Gratis (verificado)` vs `Solo pago`) + auto-curación (`ADR-012`), causas reales en envíos consecutivos sin falsos genéricos, layout de Ajustes sin recortes, combos/CIR (499/evicción), `CREATE_NO_WINDOW`, `TabState::Unbuilt`, *Ink Nudge* AA + Markdown nativo, memoria Engram 3 capas e UI `iced 0.14.0` ES/EN. |
| **Fase 2a: PTY, Mediador y Sandbox** | `v0.2a.0-sandbox-pty` | Pendiente | PTY (`alacritty_terminal`+IME+`ARCCODE_ENV=1`), proxy `axum`, Mediador 6 recursos, `/undo`/`/redo` + `tooBroad`, diffs `numstat`/`gix`, motor híbrido JSON/OSC, 2 CLIs. |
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

- **En curso:** Fase 1 (`v0.1.0-mvp`) completada y verificada (`58` tests workspace + `clippy` + `check_policy.py` + `--smoke-test` + release `strip=true`); pendiente nueva prueba interactiva del usuario (AI Studio caché v2/verificación gratuita, envíos consecutivos OpenRouter, layout de Ajustes) antes de iniciar **Fase 2a (`v0.2a.0-sandbox-pty`)**.
- **Bloqueos abiertos / Notas de entorno local:** En este host Windows se usa `+stable-x86_64-pc-windows-gnu` (`1.99.0`) con `WinLibs mingw64\bin` al frente de `$env:PATH` de sesión (por ausencia de `link.exe` MSVC y precedencia de `llvm-mingw`). Con `ICED_BACKEND=tiny-skia`, la RAM en reposo es **`29.82 MB` WS (`10.91 MB` Private)** (dentro del objetivo `< 40 MB`), mientras que el driver `wgpu` DX12 consume **`182.52 MB` WS** por reservas de GPU; en Fase 5 se evaluará `tiny-skia` por defecto o selector de backend. La ejecución en macOS/Linux queda en `.github/workflows/ci.yml`.
- **Regla operativa:** Todo commit/PR que cierre un hito debe actualizar este archivo en el mismo cambio (ver [`AGENTS.md`](AGENTS.md)).
