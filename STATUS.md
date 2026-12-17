# STATUS.md — Estado Vivo del Proyecto ARCcode

> **Última actualización:** 2026-12-16  
> **Ruta oficial del repositorio:** `D:\Test-repos\LlmCode` *(100% de la documentación base, investigación, diagramas y auditoría residen aquí sin dependencias externas)*  
> **Fase actual:** **Pivote Fase 2 Completada (Pendiente prueba visual del usuario en Windows antes de Fase 3)** — Rama `feat/f2-daemon-agy-agent`: `arccode-daemon` + `arccode-launcher`, Agente Nativo con herramientas + `/undo`, Orquestación Multi-Agente Herdr y suite UI **ARCcode AGY** implementados y verificados (`90/90` tests workspace, `clippy -D warnings`, `check_policy.py` y compilado `--release`)  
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
| **Fase 2b / Pivote Fase 2: Daemon + AGY + Agente Nativo** | `v0.2b.0-multiagent` | **Completado (Pendiente prueba visual)** | Implementados `arccode-daemon` (`127.0.0.1:0` + token CSPRNG 512-bit + frontera `keyring`), `arccode-launcher` (salta `frame-welcome`, purga `mods/win98`, limpieza `#638` por `arccode_session`), agente nativo con herramientas (`read_file`/`list_dir`/`grep`/`write_file`/`edit_file`/`pwsh`) + `Plan`/`Build` + `Safe`/`Turbo` + `/undo`, orquestación `HerdrBridge` (`Native`/`opencode`/`claude`/`codex`/`gemini`) y suite UI `ui/herdr-agy/` (5/5 mods `herdr-app check` + smoke test visual en Windows). Verificados `90/90` tests (`38` core + `27` runtime + `9` storage + `13` ui + `2` daemon + `1` voice), `clippy -D warnings`, `check_policy.py` y `--release`. |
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

- **En curso:** **Fase 2 completada y detenida antes de Fase 3 para prueba visual en Windows.**
  - Commits en `feat/f2-daemon-agy-agent`: `ddd34ff` (`arccode-core`), `2096b92` (`arccode-runtime`), `61c8046` (`arccode-daemon`), `1e582eb` (`ui/herdr-agy/`).
  - Binarios `--release` verificados (`+stable-x86_64-pc-windows-gnu`): `target/release/arccode-launcher.exe` (`28,773,376` bytes) y `target/release/arccode-daemon.exe` (`28,753,408` bytes).
  - **Comando exacto para abrir ARCcode:** `.\target\release\arccode-launcher.exe` (desde `D:\Test-repos\LlmCode`, o pasando `--project <ruta>`).
- **Notas de entorno local e integración Herdr:** En este host Windows los crates Rust compilan con `+stable-x86_64-pc-windows-gnu` (`WinLibs mingw64\bin` en `$env:PATH`). Los binarios oficiales `herdr-core v0.1.23` y `herdr-app v0.1.21` viven aislados en `.local-vendor/herdr/` (ignorado en `.gitignore`). El lanzador de Fase 2 debe anteponer `herdr-core` a `PATH`, purgar `HERDR_APP_HOME/mods/win98` (`CC-BY-SA-3.0`) al iniciar/cerrar y pre-descartar `frame-welcome`.
- **Regla operativa:** Todo commit/PR que cierre un hito debe actualizar este archivo en el mismo cambio (ver [`AGENTS.md`](AGENTS.md)).
