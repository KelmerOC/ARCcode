# Diagrama 1: Arquitectura General del Sistema y Bloques Independientes

> **Fuente:** [`../plan_maestro_arccode.md`](../plan_maestro_arccode.md#L429-L510) (actualizado con hallazgos GitHub Top 10 y Multi-CLI Herdr).

## Diagrama Mermaid

```mermaid
flowchart TB
    subgraph UI["arccode-ui (iced 0.14.0 + IME + TabState Unbuilt + Fallback tiny-skia)"]
        UI_VIEWS["Vistas Limpia, Multi-Agente Herdr (numstat) y Widget Terminal"]
        UI_PANE["pane_grid, Temas JSON (Ink Nudge AA / OLED), GenUI Nativa e i18n"]
        UI_INPUT["Teclado (F1-F12 / Mod+E / Mod+Shift+B), Raton y Comandos /"]
        UI_QUEUE["Cola de Aprobaciones FIFO y Panel Diffs 2 Niveles"]
    end

    subgraph VOICE["arccode-voice (Feature Opcional Lazy)"]
        V_CAP["cpal 0.18.2 (Mono + 44.1->48kHz + AGC f32)"]
        V_DSP["nnnoiseless 0.5.2 (Denoise + VAD 200ms/300ms)"]
        V_WAV["Decimador 3:1 (48->16kHz) + WAV std"]
        V_STT["whisper-cli en voice_bin (0 MB RAM residual)"]
        V_CAP --> V_DSP --> V_WAV --> V_STT
    end

    subgraph CORE["arccode-core (100% Rust Puro - Sin UI ni I/O)"]
        C_CMD["CommandRegistry (Fuente Unica de Acciones + Build/Plan)"]
        C_KEY["Validador de Atajos (5 Zonas / 3 Perfiles) y list_nav"]
        C_CIR["CIR + Compactacion Precomputada (Eviccion Real)"]
        C_ROUTE["Combos, Circuit Breaker (499 / max_trusted_cooldown / Guard TPM)"]
        C_SM["Motor Hibrido Multi-CLI (Manifiestos JSON + OSC + --seq + PendingIdle)"]
    end

    subgraph RUNTIME["arccode-runtime (Proceso Unico mpsc -> Futuro Daemon IPC)"]
        R_HTTP["Cliente HTTP/SSE (reqwest rustls-tls + Keepalive + Sticky session_id)"]
        R_SEC["Proxy Local Multi-Protocolo (axum 0.8.9) + Secret Redactor"]
        R_MCP["Cliente/Servidor MCP (rmcp 3.15.0 + Deferred Search <= 20K tok)"]
        R_CLI["Adaptadores Multi-CLI + AgentJobTracker + ARCCODE_ENV=1 + 100ms Enter"]
        R_MED["Mediador 6 Recursos (Worktrees, Mutex, Puertos, notify)"]
        R_SBX["Sandbox y OS (windows-sys CREATE_NO_WINDOW / Seatbelt / bwrap + libc)"]
        R_PTY["PTY (portable-pty 0.9.0 + alacritty_terminal 0.26.0 + content_seq)"]
        R_NOTIF["Avisos Agrupados (notify-rust 4.19.0)"]
    end

    subgraph STORAGE["arccode-storage (Fuera del Proyecto)"]
        S_DB["SQLite WAL + FTS5 (rusqlite 0.44.0 bundled)"]
        S_MEM["Memoria 3 Capas Engram (mem_search -> mem_timeline -> mem_get)"]
        S_CHK["Shadow Checkpoints (/undo /redo), Worktrees y Shadow Git (tooBroad + gix)"]
        S_CFG["Configs JSON (schema_version), Catalogo models.dev y Retencion"]
        S_KEY["Llavero Nativo del SO (keyring 4.2.0)"]
    end

    subgraph EXT["Puntos de Extension Sin Tocar el Nucleo"]
        E_PROV["ProviderAdapter"]
        E_CLI["ExternalCliAdapter + Manifiestos JSON"]
        E_THEME["ThemePack (JSON + Ink Nudge)"]
        E_TRIG["InputTrigger / PanelSlot"]
    end

    UI_INPUT --> C_KEY --> C_CMD
    UI_VIEWS --> C_CMD
    UI_QUEUE --> C_CMD
    V_STT --> C_CMD
    C_SM --> UI_VIEWS
    R_PTY --> C_SM
    R_PTY --> UI_VIEWS
    R_NOTIF --> UI_QUEUE
    R_MED --> UI_QUEUE
    C_CMD --> R_HTTP
    C_CMD --> R_CLI
    C_CIR --> R_HTTP
    C_ROUTE --> R_HTTP
    R_SEC --> R_HTTP
    R_SEC --> R_CLI
    R_SEC --> S_KEY
    R_HTTP --> R_MCP
    R_HTTP --> R_MED
    R_CLI --> R_SBX --> R_PTY
    R_MED --> R_SBX
    R_MED --> S_CHK
    S_CHK --> UI_QUEUE
    R_HTTP --> S_DB
    S_DB --> S_MEM
    C_CMD --> S_CFG
    E_PROV -.-> R_HTTP
    E_CLI -.-> R_CLI
    E_THEME -.-> UI_PANE
    E_TRIG -.-> C_CMD
```

## Notas Técnicas Clave
- **Fronteras estrictas:** `arccode-core` carece de dependencias de UI (`iced`) o I/O (red, disco, syscalls). Toda entrada (teclado, ratón, botones de UI, comandos `/` y voz transcrita) converge en `CommandRegistry`, incluyendo modos `Build`/`Plan` (`Mod+Shift+B`) y el motor declarativo Multi-CLI en JSON (`schema_version: 1`, 0 crate TOML).
- **Proceso único -> Daemon IPC:** En MVP–v1.0 `arccode-ui` y `arccode-runtime` operan en un único proceso vía `tokio::sync::mpsc` con pestañas *lazy* (`TabState::Unbuilt`); la frontera limpia permite extraer `arccode-runtime` a daemon IPC con *Live Handoff* en Post-v1.0 sin reescribir la UI ni el núcleo.
- **Seguridad y almacenamiento externo:** `R_SEC` (Proxy `axum 0.8.9` + `Secret Redactor`) media entre el llavero (`keyring 4.2.0`) y los motores HTTP/CLIs sin exponer claves en el sandbox (`R_SBX`, con `CREATE_NO_WINDOW` en Windows). Toda persistencia (`arccode-storage`: memoria 3 capas Engram, Shadow Git con guarda `tooBroad`, `/undo`/`/redo` y catálogo `models.dev`) reside fuera de la carpeta del proyecto del usuario.
