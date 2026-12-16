# STATUS.md — Estado Vivo del Proyecto ARCcode

> **Última actualización:** 2026-12-16  
> **Ruta oficial del repositorio:** `D:\Test-repos\LlmCode` *(100% de la documentación base, investigación, diagramas y auditoría residen aquí sin dependencias externas)*  
> **Fase actual:** Pivote estratégico a **Opción 1 (Arquitectura Híbrida Desacoplada con Herdr)** — Respaldo `backup/pre-herdr-pivot` (`checkpoint/pre-pivot-snapshot`), enmienda de ADRs y **Fase 1 (Gate Go/No-Go en Windows real)** completados en `feat/f1-herdr-windows-gate`; **pendiente aprobación del usuario para iniciar Fase 2**  
> **Último tag verde (Win / macOS / Linux):** `v0.2a.0-sandbox-pty` *(y respaldo pre-pivote `checkpoint/pre-pivot-snapshot`)*

---

## 1. Avance por Fases

| Fase | Tag objetivo | Estado | Resumen |
| :--- | :--- | :--- | :--- |
| **Planificación (Fases 1–5 + GitHub Top 10 / Multi-CLI)** | — | **Completado** | Investigación real (5 informes, incl. Top 10 GitHub y Multi-CLI Herdr), Plan Maestro, 5 diagramas, `ADR-001..011` y Auditoría `High`+`Neon`. |
| **Fase 0: Cimientos** | `v0.0.0-foundation` | **Completado** | Workspace Rust `1.91+` (`edition = 2024`), 5 crates esqueleto, 5 traits base, `schema_version: 1` + migrador `.bak`, `scripts/check_policy.py` y CI multi-SO. |
| **Fase 1: MVP Usable** | `v0.1.0-mvp` | **Completado** | `arccode-core`, `Build`/`Plan` (`Mod+Shift+B`), descubrimiento real `/models` + `/api/tags` (0 modelos fantasma), caché SQLite v2, sonda universal de 20 s (`max_tokens: 1`) sobre todos los modelos filtrados (`✓ Gratis`, `✕` degradado al fondo, `Solo pago`), saneamiento de errores, `tiny-skia` por defecto con override `ICED_BACKEND`, barra inferior acotada sin desborde, combos/CIR (499/evicción), `CREATE_NO_WINDOW`, `TabState::Unbuilt`, *Ink Nudge* AA + Markdown nativo, memoria Engram 3 capas e UI `iced 0.14.0` ES/EN. |
| **Fase 2a: PTY, Mediador y Sandbox** | `v0.2a.0-sandbox-pty` | **Completado (Base previa)** | PTY (`portable-pty` + `alacritty_terminal`), proxy `axum`, Mediador 6 recursos, Sandbox multi-SO, `/undo`/`/redo` y pilotos `claude`/`opencode`. Respaldado con cambios sin commit en `backup/pre-herdr-pivot` (`90/91` tests; fallo reproducido `pwsh >5 s`). |
| **Pivote Fase 0: Blueprint Herdr** | — | **Completado** | [`docs/architecture/arccode-herdr-blueprint.md`](docs/architecture/arccode-herdr-blueprint.md) aprobado: Opción 1 (`herdr-core` + `herdr-app` sin fork + `arccode-daemon` 100% Rust) y Plan B-1/B-2. |
| **Pivote Fase 1: Gate Windows Real** | `feat/f1-herdr-windows-gate` | **Completado (GO Opción 1)** | Respaldo `checkpoint/pre-pivot-snapshot`, ADRs (`ADR-002/003/004/005/007/011`) y `scripts/check_policy.py` sincronizados (`84/84` tests base en verde). Gate real validado con `herdr-core v0.1.23` + `herdr-app v0.1.21` (`pwsh` 7.7.1 con `$PROFILE` en `2.88 s`, `opencode 1.17.18` + MCPs/modelos intactos, `hc send` `188.8 ms`, `0` huérfanos `#638`, `10/10` hot-reloads y `3/3` reinicios sin `#2007`, `150.35 MB` WS reposo / `159.78 MB` WS activo Herdr). Ver [`docs/phases/phase-1-herdr-gate-report.md`](docs/phases/phase-1-herdr-gate-report.md). |
| **Fase 2b / Pivote Fase 2: Daemon + AGY + Agente Nativo** | `v0.2b.0-multiagent` | Pendiente aprobación | Implementar `arccode-daemon`, suite `ARCcode AGY` (suprimiendo `frame-welcome` y `mods/win98`), bucle nativo de herramientas y orquestación multi-agente. |
| **Fase 3: MCPs, Skills y Voz** | `v0.3.0-mcp-voice` | Pendiente | `rmcp` + Deferred Search, Skills (0 contaminación, techo 20K tok), GenUI nativa `iced`, voz lazy `whisper-cli`, multitarea. |
| **Fase 4: Personalización y Portabilidad** | `v0.4.0-custom` | Pendiente | 3 perfiles atajos (`Mod+Shift+B`), temas JSON (*Ink Nudge* AA/`OLED`), `pane_grid`, primer inicio, backup sin secretos. |
| **Fase 5: Endurecimiento y Lanzamiento** | `v1.0.0` | Pendiente | Presets calibrados, crash recovery, auditoría anti-OOM/Secret Redactor, instaladores firmados. |

---

## 2. Presupuesto Objetivo vs. Métricas Medidas

| Métrica | Presupuesto objetivo | Medición actual | Estado |
| :--- | :--- | :--- | :--- |
| **RAM en reposo (sin proyectos)** | `< 40 MB` (`tiny-skia` legacy) / Fluido GPU (`Opción 1`) | `29.82 MB` WS (`tiny-skia` legacy, con lag CPU); **Opción 1 medida:** `150.35 MB` WS (`110.36 MB` Priv) para `herdr-app` + `herdr-core` + `OpenConsole` con 1 shell `pwsh` | Medido Fase 1 (Gate GO) |
| **Ventana minimizada / 2.º plano** | `0% GPU` / baja actividad | Pendiente integración `arccode-daemon` + `herdr-app` en Fase 2 | Pendiente F2 |
| **RAM con 1 proyecto activo / 2 agentes** | Fluidez GPU + núcleo Rust contenido | **Opción 1 medida (`pwsh` + `opencode 1.17.18`):** `159.78 MB` WS (`115.85 MB` Priv) pila Herdr (`1,146.61 MB` WS total incl. `opencode` `759.61 MB` WS) | Medido Fase 1 (Gate GO) |
| **RAM con 3 proyectos (2 hibernados)** | `< 220 MB` | *Sin medir (pre-implementación)* | Pendiente F3 |
| **Tokens base MCP (Deferred Search)** | `< 2,000` tokens (3 defaults) | *Sin medir (pre-implementación)* | Pendiente F3 |
| **Skills de usuario sin activar** | `0` tokens inyectados | *Sin medir (pre-implementación)* | Pendiente F3 |
| **Latencia voz (`whisper-cli` `small-q5_0`)** | `2–5 s` en frío; `0 MB` RAM residual | *Sin medir (pre-implementación)* | Pendiente F3 |

---

## 3. Tareas en Curso y Bloqueos

- **En curso:** Fase 1 del pivote (`feat/f1-herdr-windows-gate`) completada y validada en Windows 11 x64 real con veredicto **GO Opción 1** (`docs/phases/phase-1-herdr-gate-report.md`); `backup/pre-herdr-pivot` (`checkpoint/pre-pivot-snapshot`) preserva intactos los 15 archivos previos; `84/84` tests base + `check_policy.py` + `clippy -D warnings` en verde. **Pendiente aprobación del usuario para iniciar Fase 2.**
- **Notas de entorno local e integración Herdr:** En este host Windows los crates Rust compilan con `+stable-x86_64-pc-windows-gnu` (`WinLibs mingw64\bin` en `$env:PATH`). Los binarios oficiales `herdr-core v0.1.23` y `herdr-app v0.1.21` viven aislados en `.local-vendor/herdr/` (ignorado en `.gitignore`). El lanzador de Fase 2 debe anteponer `herdr-core` a `PATH`, purgar `HERDR_APP_HOME/mods/win98` (`CC-BY-SA-3.0`) al iniciar/cerrar y pre-descartar `frame-welcome`.
- **Regla operativa:** Todo commit/PR que cierre un hito debe actualizar este archivo en el mismo cambio (ver [`AGENTS.md`](AGENTS.md)).
