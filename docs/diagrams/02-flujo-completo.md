# Diagrama 2: Flujo Completo de Extremo a Extremo

> **Fuente:** [`../plan_maestro_arccode.md`](../plan_maestro_arccode.md#L512-L560) (actualizado con hallazgos GitHub Top 10 y Multi-CLI Herdr).

## Diagrama Mermaid

```mermaid
flowchart TD
    IN_TEXT["Entrada Escrita o Comando / (/undo /redo /explain)"] --> REG["CommandRegistry, Enrutador de Zona y Modo Build/Plan"]
    IN_KEY["Atajo Teclado (F1-F12 / Mod+E / Mod+Shift+B)"] --> REG
    IN_MIC["Microfono cpal (44.1->48kHz + AGC + nnnoiseless VAD)"] --> MIC_OK{"Audio valido (RMS > 0)"}
    MIC_OK -->|"Silencio / Bloqueado"| MIC_ERR["Aviso Permiso SO (Win Privacidad / macOS TCC)"]
    MIC_OK -->|"Audio valido"| MIC_STT["Resample 3:1 (16kHz) + WAV std -> whisper-cli (0 MB al cerrar)"] --> BOX_CHK{"Revisar en caja o envio directo"}
    BOX_CHK -->|"Revisar (Default)"| IN_TEXT
    BOX_CHK -->|"Directo"| REG

    REG --> SEL{"Destino: Motor Propio ARCcode o CLI Externo"}

    SEL -->|"Motor Propio ARCcode"| GUARD{"Guard Capacidad, Contexto y effective_tpm_cap"}
    GUARD -->|"Supera 80% o TPM cap"| COMPACT["Recorte Head+Tail y Compactacion Precomputada (Eviccion Real)"] --> SEND_OWN
    GUARD -->|"Compatible"| SEND_OWN["Envio SSE (CIR + Sticky session_id + Keepalive + Proxy axum)"]
    SEND_OWN --> RESP{"Respuesta SSE / TTFT / Idle / Cuerpo HTTP 200"}
    RESP -->|"HTTP 499 (Aborto Cliente)"| ABORT_STOP["Detener turno al instante (0 reintentos fantasma)"]
    RESP -->|"429 / 502 / 503 / 529 / Error en 200 / Timeout"| CB["Circuit Breaker (Open + max_trusted_cooldown por cuenta)"]
    CB --> NEXT{"Siguiente candidato sano en Combo"}
    NEXT -->|"Existe"| NOTIF_SW["Aviso discreto de relevo mid-turn"] --> GUARD
    NEXT -->|"Todos fallaron"| ALL_FAIL["Politica on_all_failed (Pausar / Ollama Local)"]
    RESP -->|"400 Bad Request"| ERR_400["Compactar CIR o corregir esquema (No rotar a ciegas)"]
    RESP -->|"401 / 402 / 403"| ERR_AUTH["Desactivar perfil/clave y avisar (Rotar solo otra cuenta)"]
    RESP -->|"OK + Tool Call"| MODE{"Modo Build/Plan y Terminal del Agente"}

    SEL -->|"CLI Externo (claude/codex/agy/etc.)"| CLI_RUN["Sandbox Multi-SO (CREATE_NO_WINDOW) + ARCCODE_ENV=1 + OAuth RW / Proxy"]
    CLI_RUN --> CLI_STATE{"Motor Hibrido Herdr (JSON + OSC + --seq + PendingIdle 3x100ms)"}
    CLI_STATE -->|"Fallo / Cuota"| CLI_TURN["Relevo entre turnos (Sin cambio mid-turn)"]
    CLI_STATE -->|"Blocked (Guarda agent_blocked)"| APPROVE
    CLI_STATE -->|"Completado"| OUT_CLI["Salida UI (Etiqueta: Gestionado por CLI / numstat lazy)"]

    MODE -->|"Modo Plan (Solo Lectura)"| PLAN_DENY["Denegar edicion y pedir confirmacion shell"] --> APPROVE
    MODE -->|"Modo Seguro"| APPROVE["Cola de Aprobaciones FIFO (Estado Blocked + Aviso Agrupado)"]
    APPROVE -->|"Rechazado (Guarda 250ms)"| FEEDBACK["Devolver rechazo al agente"] --> SEND_OWN
    APPROVE -->|"Aprobado (Guarda 250ms)"| EXEC
    MODE -->|"Modo Turbo"| CHK_PRE["Shadow Checkpoint Automatico (tooBroad) + Guardrails"] --> EXEC

    EXEC["Ejecucion en Worktree / Shadow Git y Sandbox"] --> EMERG{"Parada de Emergencia (Mod+Shift+Backspace)"}
    EMERG -->|"Activada"| KILL["Detener streams, cancelar oneshot, matar arbol OS y liberar locks"] --> KEEP_DRAFT["Conservar borrador escrito/dictado"] --> POST_EMERG{"Decision del usuario"}
    POST_EMERG -->|"Inspeccionar cambios"| DIFF
    POST_EMERG -->|"Revertir ahora"| ROLLBACK
    EMERG -->|"Normal"| OUT_OWN["Respuesta UI (Modelo usado + Contexto Exacto/Estimado)"]

    OUT_OWN --> DIFF["Diffs Lazy 2 Niveles (numstat -> Hunk gix 0.70.0)"]
    OUT_CLI --> DIFF
    DIFF -->|"Aceptar"| MERGE["Integracion serializada al proyecto"]
    DIFF -->|"Deshacer este agente o /undo"| ROLLBACK["Revertir solo worktree/checkpoint o CIR + Shadow Git (/undo /redo)"]
```

## Notas Técnicas Clave
- **Honestidad y resiliencia en combos:** El Motor Propio implementa guarda **`HTTP 499`** (0 reintentos fantasma), inspección de errores embebidos en **`HTTP 200 OK`**, **`max_trusted_cooldown`**, **`session_id` sticky**, pings SSE keepalive en `<think>` y compactación precomputada con evicción real; los CLIs externos operan con motor híbrido Herdr (`JSON + OSC + --seq + PendingIdleConfirmation`) y relevo **entre turnos**.
- **Modos `Build`/`Plan` y `Undo`/`Redo`:** `Mod+Shift+B` alterna el modo solo lectura (`Plan`), mientras `/undo` y `/redo` revierten o rehacen atómicamente CIR + Shadow Git (protegido por `tooBroad`).
- **Parada de Emergencia y Reversión:** `Mod+Shift+Backspace` detiene streams, cancela canales `oneshot` pendientes, mata el árbol de procesos OS, libera locks/leases, conserva borradores y ofrece inspeccionar cambios o revertir al último checkpoint sin afectar a otros agentes.
