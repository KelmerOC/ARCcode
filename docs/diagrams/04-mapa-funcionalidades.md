# Diagrama 4: Mapa de Funcionalidades (MVP `v0.1` vs. `v0.2–v1.0` vs. Post-`v1.0`)

> **Fuente:** [`../plan_maestro_arccode.md`](../plan_maestro_arccode.md#L627-L687) (actualizado con hallazgos GitHub Top 10 y Multi-CLI Herdr).

## Diagrama Mermaid

```mermaid
flowchart LR
    ROOT["ARCcode (Rust 1.91+ / iced 0.14.0)"]

    subgraph MVP["Fase 1 - MVP v0.1"]
        M0["Hito MVP v0.1"]
        M1["arccode-core, CommandRegistry, Build/Plan (Mod+Shift+B) y proceso mpsc"]
        M2["Combos, CIR Eviccion Real, 499 Guard, max_trusted_cooldown y Keepalive"]
        M3["Tier 1 (AI Studio, OpenRouter, Cerebras, Ollama) + Catalogo models.dev"]
        M4["keyring 4.2.0, Secret Redactor, CREATE_NO_WINDOW y Aprobacion 250ms"]
        M5["Vista Limpia, TabState Unbuilt, Ink Nudge AA / OLED Black e i18n"]
        M6["SQLite bundled, Memoria 3 Capas Engram y session-profile-freeze"]
    end

    subgraph F2A["Fase 2a - v0.2a (Motor Seguro y PTY)"]
        P2A0["Hito v0.2a"]
        P2A1["PTY (alacritty_terminal + IME + Shift+Esc + ARCCODE_ENV=1)"]
        P2A2["Proxy Local Multi-Protocolo (axum 0.8.9)"]
        P2A3["Mediador 6 Recursos + Shadow Git tooBroad + /undo /redo"]
        P2A4["Sandbox Multi-SO + Modo Turbo + Checkpoints + Parada Completa"]
        P2A5["Diffs 2 Niveles (numstat/gix) + Motor Hibrido JSON/OSC + 2 CLIs Piloto"]
    end

    subgraph F2B["Fase 2b - v0.2b (Orquestacion Multi-Agente)"]
        P2B0["Hito v0.2b"]
        P2B1["Vista Herdr (PendingIdle 3x100ms, IdleSkip, AgentJobTracker, Takeover)"]
        P2B2["Cola FIFO (250ms), Guarda agent_blocked y Pausa 100ms pre-Enter"]
        P2B3["Combos Orquestacion, /grill-me, /swarm, Self-Reporting --seq y explain"]
        P2B4["Resto de CLIs + Manifiestos JSON (codex, agy, gemini, cline, kimi)"]
    end

    subgraph F3["Fase 3 - v0.3 (MCPs, Skills y Voz)"]
        P30["Hito v0.3"]
        P31["MCP rmcp 3.15.0 + Deferred Search (<2K tok) + Techo 20K Personalizacion"]
        P32["Repositorio Skills Usuario (0 Contaminacion) + GenUI Nativa iced"]
        P33["Voz Lazy Offline (cpal + nnnoiseless + whisper-cli SHA-256 0 MB)"]
        P34["Multitarea Multi-Proyecto con Hibernacion y Avisos Agrupados"]
    end

    subgraph F45["Fases 4 y 5 - v0.4 a v1.0"]
        P40["Hito v0.4 - v1.0"]
        P41["3 Perfiles Atajos (Mod+Shift+B / F1-F12) y Validador Vivo"]
        P42["Temas JSON (Ink Nudge AA), pane_grid, Primer Inicio y Backup sin Secretos"]
        P43["Presets Calibrados, Crash Recovery, Auditoria OOM/Redactor e Instaladores"]
    end

    subgraph POST["Post-v1.0 (Escala Futura)"]
        PF0["Hito Post-v1.0"]
        PF1["Modo Daemon IPC + Live Handoff FDs/PTYs + Federacion SSH"]
        PF2["LSP Automatico FIFO + Cliente Web/Movil Remoto + Bots Discord/Telegram"]
        PF3["Macros Rapidas (InputTrigger) y Paneles Declarativos JSON/MCP"]
    end

    ROOT --> M0
    M0 --> P2A0
    P2A0 --> P2B0
    P2B0 --> P30
    P30 --> P40
    P40 --> PF0
```

## Notas Técnicas Clave
- **MVP viable (`v0.1`):** Rescata desde el día 1 las garantías de estabilidad y RAM que evitan deuda técnica (`Build`/`Plan` `Mod+Shift+B`, `TabState::Unbuilt`, *Ink Nudge* WCAG AA, `CREATE_NO_WINDOW`, evicción real de payloads compactados, cancelación `oneshot`, guarda `HTTP 499`, `max_trusted_cooldown`, `session_id` sticky, `session-profile-freeze`, catálogo embebido `models.dev` y memoria 3 capas estilo Engram), sin añadir un solo crate fuera de `ADR-003`.
- **División de Fase 2 (`v0.2a` / `v0.2b`):** Introduce primero el endurecimiento PTY/sandbox/mediador + `/undo`/`/redo` con `tooBroad` + diffs 2 niveles `numstat` + base del motor híbrido JSON/OSC con 2 CLIs piloto (`v0.2a`), y completa luego la orquestación Multi-CLI estilo Herdr (`PendingIdleConfirmation`, `IdleScreenScanSkipInput`, `AgentJobTracker`, `agent_blocked`, pausa 100 ms pre-`Enter`, `--seq`, `agent explain`, `/grill-me`, `/swarm` y 5 CLIs restantes) en `v0.2b`.
- **Post-v1.0:** Deja el núcleo preparado para Daemon IPC + *Live Handoff*, federación SSH multi-máquina, LSP automático con evicción FIFO, cliente web/móvil remoto, bots Discord/Telegram, macros rápidas y paneles declarativos JSON/MCP.
