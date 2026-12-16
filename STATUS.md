# STATUS.md — Estado Vivo del Proyecto ARCcode

> **Última actualización:** 2026-12-16  
> **Ruta oficial del repositorio:** `D:\Test-repos\LlmCode` *(100% de la documentación base, investigación, diagramas y auditoría residen aquí sin dependencias externas)*  
> **Fase actual:** Fase 0 completada (`v0.0.0-foundation`); listo para iniciar Fase 1 (`v0.1.0-mvp`) tras confirmación  
> **Último tag verde (Win / macOS / Linux):** `v0.0.0-foundation` *(checks locales en verde en Windows con `stable-x86_64-pc-windows-gnu`; CI Win/macOS/Linux + MSRV 1.91.0 configurado en `.github/workflows/ci.yml`)*

---

## 1. Avance por Fases

| Fase | Tag objetivo | Estado | Resumen |
| :--- | :--- | :--- | :--- |
| **Planificación (Fases 1–5 + GitHub Top 10 / Multi-CLI)** | — | **Completado** | Investigación real (5 informes, incl. Top 10 GitHub y Multi-CLI Herdr), Plan Maestro, 5 diagramas, `ADR-001..011` y Auditoría `High`+`Neon`. |
| **Fase 0: Cimientos** | `v0.0.0-foundation` | **Completado** | Workspace Rust `1.91+` (`edition = 2024`), 5 crates esqueleto, 5 traits base, `schema_version: 1` + migrador `.bak`, `scripts/check_policy.py` y CI multi-SO. |
| **Fase 1: MVP Usable** | `v0.1.0-mvp` | Pendiente | `arccode-core`, `Build`/`Plan` (`Mod+Shift+B`), combos/CIR (499/evicción), Tier 1, `CREATE_NO_WINDOW`, `TabState::Unbuilt`, *Ink Nudge* AA, memoria Engram 3 capas. |
| **Fase 2a: PTY, Mediador y Sandbox** | `v0.2a.0-sandbox-pty` | Pendiente | PTY (`alacritty_terminal`+IME+`ARCCODE_ENV=1`), proxy `axum`, Mediador 6 recursos, `/undo`/`/redo` + `tooBroad`, diffs `numstat`/`gix`, motor híbrido JSON/OSC, 2 CLIs. |
| **Fase 2b: Multi-Agente y Orquestación** | `v0.2b.0-multiagent` | Pendiente | Vista Herdr (`PendingIdle`, `IdleSkip`, `AgentJobTracker`, `agent_blocked`, 100 ms pre-Enter, `--seq`, `explain`), Cola FIFO, `/grill-me`, `/swarm`, resto CLIs. |
| **Fase 3: MCPs, Skills y Voz** | `v0.3.0-mcp-voice` | Pendiente | `rmcp` + Deferred Search, Skills (0 contaminación, techo 20K tok), GenUI nativa `iced`, voz lazy `whisper-cli`, multitarea. |
| **Fase 4: Personalización y Portabilidad** | `v0.4.0-custom` | Pendiente | 3 perfiles atajos (`Mod+Shift+B`), temas JSON (*Ink Nudge* AA/`OLED`), `pane_grid`, primer inicio, backup sin secretos. |
| **Fase 5: Endurecimiento y Lanzamiento** | `v1.0.0` | Pendiente | Presets calibrados, crash recovery, auditoría anti-OOM/Secret Redactor, instaladores firmados. |

---

## 2. Presupuesto Objetivo vs. Métricas Medidas

| Métrica | Presupuesto objetivo | Medición actual | Estado |
| :--- | :--- | :--- | :--- |
| **RAM en reposo (sin proyectos)** | `< 40 MB` (`< 0.5% CPU`, `0 FPS`) | *Sin medir (pre-implementación)* | Pendiente F1 |
| **Ventana minimizada / 2.º plano** | `0% GPU` (`wgpu`) / `0% CPU render` (`tiny-skia`) | *Sin medir (pre-implementación)* | Pendiente F1 |
| **RAM con 1 proyecto activo** | `< 120 MB` (`< 3% CPU` en espera) | *Sin medir (pre-implementación)* | Pendiente F1 |
| **RAM con 3 proyectos (2 hibernados)** | `< 220 MB` | *Sin medir (pre-implementación)* | Pendiente F3 |
| **Tokens base MCP (Deferred Search)** | `< 2,000` tokens (3 defaults) | *Sin medir (pre-implementación)* | Pendiente F3 |
| **Skills de usuario sin activar** | `0` tokens inyectados | *Sin medir (pre-implementación)* | Pendiente F3 |
| **Latencia voz (`whisper-cli` `small-q5_0`)** | `2–5 s` en frío; `0 MB` RAM residual | *Sin medir (pre-implementación)* | Pendiente F3 |

---

## 3. Tareas en Curso y Bloqueos

- **En curso:** Fase 0 (`v0.0.0-foundation`) cerrada y verificada localmente en Windows; pendiente confirmación para iniciar **Fase 1 (`v0.1.0-mvp`)**.
- **Bloqueos abiertos / Notas de entorno local:** En este host Windows, `stable-x86_64-pc-windows-msvc` (`1.96.1`) carece de `link.exe` (sin Visual Studio Build Tools C++), y en `PATH` `llvm-mingw` precede a `WinLibs mingw64`. Todos los checks locales pasaron con `stable-x86_64-pc-windows-gnu` (`1.99.0`) anteponiendo `WinLibs mingw64\bin` al `PATH` de sesión. La ejecución en macOS/Linux queda configurada en `.github/workflows/ci.yml` (pendiente de runner remoto).
- **Regla operativa:** Todo commit/PR que cierre un hito debe actualizar este archivo en el mismo cambio (ver [`AGENTS.md`](AGENTS.md)).
