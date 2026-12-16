# Fase 2b: Vista Multi-Agente Herdr, Orquestación y Resto de CLIs (`v0.2b.0-multiagent`)

> **Dependencias previas:** [Fase 2a (`v0.2a.0-sandbox-pty`)](phase-2a.md)  
> **Documento rector:** [`../plan_maestro_arccode.md`](../plan_maestro_arccode.md)  
> **Etiqueta Git de cierre:** `v0.2b.0-multiagent`

---

## 1. Objetivo
Desplegar la experiencia completa de supervisión y orquestación multi-agente estilo **Herdr** + **Antigravity (`/grill-me`, `/swarm`)**, la Cola de Aprobaciones FIFO multi-agente y los 5 adaptadores CLI externos restantes con total honestidad de capacidades.

---

## 2. Alcance Completo
- **Vista Multi-Agente / Orquestación (estilo Herdr):**
  - Cuadrícula o splits en vivo mostrando Orquestador y cada sub-agente o CLI externo con su estado explícito (`Working`, `Blocked`, `Idle`, `Done` vía `completion_seq`, `Error`), modelo/CLI asignado, worktree, **estadísticas de diff lazy Nivel 1 (`numstat`)** y actividad en vivo.
  - **Roll-up jerárquico** al tab y al sidebar (prioridad visual: `Bloqueado` > `Error` > `Trabajando` > `Completado`).
  - **Intervención en vivo y seguridad de inyección:** Pausar/Reanudar, **Attach / Takeover humano** sobre PTY bloqueado (salir con `Shift+Esc`), **guarda `agent_blocked`** (bloquea inyección de `agent prompt` si estado == `Blocked` para no pisar diálogos `[y/N]`), **pausa de `100 ms` antes de `Enter`** en prompts multilínea, **Corregir en vivo** (modal que cede foco al input en motor propio; cancelación + reanudación de sesión en CLIs headless, nunca `SIGSTOP`), cambio de CLI **entre turnos** y Cancelar un único agente sin detener al equipo.
- **Motor Híbrido Multi-CLI completo, Protocolo *Self-Reporting* y `agent explain`:**
  - **Protocolo abierto *Self-Reporting*** con `--seq` monotónico anti-reordenamiento (`report_agent`, `report_agent_session` con `resume_argv` validado ≤64 args / ≤8 KiB, `release_agent`).
  - **Diagnóstico `agent explain` (`/explain` / `arccode agent explain <id> --json`):** Muestra exactamente qué regla JSON por región, señal OSC (`osc_title`/`osc_progress`) o evento `--seq` determinó el estado actual del agente.
  - Cero hooks pesados por tool call (`SessionStart` únicamente cuando aplica), manteniendo `PendingIdleConfirmation` (3×100 ms, tope 700 ms) e `IdleScreenScanSkipInput` (`content_seq`).
- **Cola de Aprobaciones FIFO multi-agente completa:**
  - Lista ordenada FIFO priorizando el proyecto actual, vista previa del diff/comando, clasificación de riesgo, acción `Shift+A` (lote solo-lectura, nunca destructivo) y **guarda anti-error de 250 ms tanto al aprobar (`a`/`Enter`) como al rechazar (`r`)**, bloqueando atajos de una tecla si hay foco en filtros o motivos.
- **Combos de Orquestación:**
  - Orquestador (modelo suelto, combo normal o CLI externo) + trabajadores (reutilizando `combo_id` existente, creando combos inline al momento o asignando CLIs) + verificador opcional.
  - **Alerta preventiva de cuota baja** si un combo paralelo asigna proveedores restrictivos (`< 100 RPD` OpenRouter sin recarga, `<= 1 RPS` Mistral o `8K TPM` Groq) a múltiples trabajadores.
- **Skills del sistema embebidas:**
  - Conjunto mínimo auditado embebido en el binario para operar protocolos nativos **`/grill-me`** (entrevista 1 pregunta a la vez con opción recomendada) y **`/swarm`** (coordinador + workers en worktrees + verificador), además de reglas del sandbox.
- **Resto de adaptadores CLI externos + Manifiestos JSON por región (1 módulo independiente por CLI):**
  - **`codex`** (Codex CLI), **`agy`** (Antigravity CLI / Agy Shell), **`gemini`** (Gemini CLI), **`cline`** (Cline CLI) y **`kimi`** (Kimi Code CLI), cada uno con su manifiesto declarativo `agent-detection/<cli>.json` (`schema_version: 1`) y soporte de overrides locales.
  - Respetando la **Matriz de Honestidad**: deshabilitar relevo mid-turn en UI para CLIs, mostrar distintivo `Gestionado por CLI` / `Estimado` y advertir que `agy` usa flujo/cuota nativa sin proxy LLM.

---

## 3. Módulos Esperados (referencia)
- `arccode-core/src/{orchestration.rs, system_skills.rs, approval_queue.rs}`
- `arccode-runtime/src/cli_adapters/{codex.rs, agy.rs, gemini.rs, cline.rs, kimi.rs}`
- `arccode-ui/src/views/{multi_agent.rs, grill_me.rs, swarm_board.rs}`
- `arccode-ui/src/widgets/approval_queue.rs`

---

## 4. Espacios Listos para Crecer
- Catálogo de roles de orquestación y protocolos de Skills base extensible.
- Adaptadores CLI aislados para actualizaciones rápidas si un CLI cambia flags o formato JSONL.

---

## 5. Comprobaciones Prácticas de Cierre (DoD)
- [ ] **Flujo `/grill-me` -> `/swarm`:** Entrevista interactiva seguida de orquestación con 1 Orquestador + 3 trabajadores (mezcla de Motor Propio ARCcode + CLI externo) gestionada desde Cola de Aprobaciones FIFO sin bloqueos ni colisiones.
- [ ] **Roll-up, seguridad de inyección y diagnóstico:** Un CLI externo en estado `Blocked` eleva la alerta hasta el sidebar y rechaza nuevos `agent prompt` con `agent_blocked`; envío de prompt multilínea respeta la **pausa de `100 ms` antes de `Enter`**; *Attach/Takeover* y *Corregir en vivo* funcionan en PTY y CLIs headless; **`agent explain`** muestra la regla JSON/OSC exacta; eventos `--seq` fuera de orden se descartan.
- [ ] **Diffs lazy y Honestidad UI:** Tarjetas muestran `numstat` ligero sin cargar hunks hasta enfocar; verificado distintivo `Gestionado por CLI`, bloqueo transparente de relevo mid-turn en CLIs y alerta preventiva al asignar Groq 8K TPM / OpenRouter 50 RPD / Mistral 1 RPS a múltiples trabajadores paralelos.
- [ ] **Guarda 250 ms:** Imposible aprobar o rechazar accidentalmente un ítem recién promovido en la Cola FIFO por doble pulsación.
- [ ] `STATUS.md` actualizado y tag **`v0.2b.0-multiagent`** en `main`.
