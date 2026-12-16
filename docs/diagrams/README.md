# Índice de Diagramas del Sistema (ARCcode)

> **Origen:** Extraídos y sincronizados con [`../plan_maestro_arccode.md`](../plan_maestro_arccode.md#L427-L715) (incluyendo integración de hallazgos GitHub Top 10 y Orquestación Multi-CLI Herdr).

| # | Diagrama | Qué muestra | Archivo |
| :--- | :--- | :--- | :--- |
| **1** | **Arquitectura General y Bloques Independientes** | Separación de los 5 crates (`arccode-ui` con `TabState::Unbuilt`/Ink Nudge, `arccode-voice`, `arccode-core` con `Build`/`Plan` y motor híbrido Multi-CLI JSON/OSC/`PendingIdle`, `arccode-runtime` con `CREATE_NO_WINDOW`/`ARCCODE_ENV=1`, `arccode-storage` con memoria 3 capas Engram y `tooBroad`) + puntos de extensión. | [`01-arquitectura-general.md`](01-arquitectura-general.md) |
| **2** | **Flujo Completo de Extremo a Extremo** | Entrada por texto/atajo (`Mod+Shift+B`)/micrófono -> `CommandRegistry` -> bifurcación Motor Propio (`HTTP 499`, errores en `200 OK`, `max_trusted_cooldown`, keepalive SSE) vs CLI Externo (motor híbrido Herdr, `agent_blocked`) -> `Build`/`Plan` -> Cola FIFO / Modo Turbo -> Parada de Emergencia (`oneshot`) -> Diffs 2 niveles (`numstat`/`gix`) y `/undo`/`/redo`. | [`02-flujo-completo.md`](02-flujo-completo.md) |
| **3** | **Casos de Uso** | Actores humanos (`Uso Diario`, `Orquestación Multi-Agente`, `Teclado/Voz/Personalización`), escenarios completos y sistemas externos (Proveedores LLM/Ollama, CLIs externos, Sistema Operativo). | [`03-casos-de-uso.md`](03-casos-de-uso.md) |
| **4** | **Mapa de Funcionalidades** | Progresión de MVP (`v0.1`), `v0.2a`, `v0.2b`, `v0.3`, `v0.4–v1.0` y escala futura `Post-v1.0` (Daemon IPC + *Live Handoff*, federación SSH, LSP FIFO, cliente web/móvil, bots, macros y paneles declarativos). | [`04-mapa-funcionalidades.md`](04-mapa-funcionalidades.md) |
| **5** | **Mediación en Paralelo** | Coordinación de los 6 recursos (Worktrees/Shadow Git con `tooBroad`, `index.lock`, mutex lockfiles, `port_leases`, semáforo de preset y watcher `notify 9.0.0`), Sandbox (`CREATE_NO_WINDOW`, `ARCCODE_ENV=1`, `AgentJobTracker`), diffs 2 niveles `numstat` y liberación en Crash/Emergencia. | [`05-mediacion-paralelo.md`](05-mediacion-paralelo.md) |
