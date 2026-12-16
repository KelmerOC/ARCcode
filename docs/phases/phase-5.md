# Fase 5: Endurecimiento, Crash Recovery y Lanzamiento (`v1.0.0`) + Hoja de Ruta `Post-v1.0`

> **Dependencias previas:** [Fase 4 (`v0.4.0-custom`)](phase-4.md)  
> **Documento rector:** [`../plan_maestro_arccode.md`](../plan_maestro_arccode.md)  
> **Etiqueta Git de cierre:** `v1.0.0`

---

## 1. Objetivo
Calibrar y certificar la estabilidad, seguridad y bajo consumo de ARCcode en condiciones extremas (crashes `kill -9`, cortes de red, saturación de memoria y auditoría formal del `Secret Redactor`) para emitir los instaladores nativos firmados de **`v1.0.0`**, dejando limpio el camino hacia **`Post-v1.0`**.

---

## 2. Alcance Completo (`v1.0.0`)
- **Calibración de Presets de Consumo:**
  - Medición y ajuste fino en equipos reales (8 GB y ≥16 GB RAM) de **Eco**, **Equilibrado (Default)** e **Intensivo** (límites de agentes paralelos, proyectos calientes, scrollback PTY y política inmediata vs TTL 30 s de `whisper-cli`).
- **Pruebas de Crash Recovery y Resiliencia:**
  - Simulación de cierre brusco (`kill -9` / corte eléctrico) en mitad de edición multi-agente: verificación de diario SQLite WAL, limpieza de worktrees/mutex/puertos huérfanos al reabrir y restauración de borradores escritos/dictados (autosave cada 2 s).
  - Simulación de corte total de internet en mitad de turno: pausa limpia con backoff exponencial y transición fluida a **Ollama local**.
- **Auditoría formal de seguridad y resiliencia (`Secret Redactor`, Sandbox y Anti-OOM):**
  - Test de fuzzing/regresión verificando que ninguna API key, token OAuth o variable sensible se filtre en prompts, logs, backups o procesos sandboxed en Windows, macOS y Linux.
  - Pruebas de resistencia en sesiones largas verificando **0 fugas OOM** (evicción real de payloads compactados, ring buffers acotados, cancelación de `oneshot` huérfanos), **`CREATE_NO_WINDOW`** en Windows, guarda **`tooBroad`** en Shadow Git, guarda **`HTTP 499`**, **`max_trusted_cooldown`** y **`PendingIdleConfirmation`**.
- **Empaquetado e instaladores nativos firmados:**
  - **Windows:** Instalador nativo (MSIX / EXE firmado).
  - **macOS:** Bundle `.app` en DMG firmado y notarizado con `NSMicrophoneUsageDescription` en `Info.plist`.
  - **Linux:** AppImage, `.deb` y `.rpm`.
  - Inclusión del hash de compilación (`git rev-parse --short HEAD`) en `arccode --version` y en *Acerca de* para trazabilidad inmediata (Paso 0 del Protocolo de Diagnóstico).

---

## 3. Comprobaciones Prácticas de Cierre (`v1.0.0` DoD)
- [ ] **Crash recovery:** `kill -9` en mitad de ejecución paralela conserva el 100% de los borradores y limpia worktrees/`port_leases` huérfanos al reiniciar.
- [ ] **Corte de red:** Desconexión física durante streaming permite reanudar o continuar con Ollama local sin pérdida del CIR.
- [ ] **Presupuestos de recursos certificados en los 3 SOs:**
  - Reposo `< 40 MB RAM`, `< 0.5% CPU`, `0 FPS`.
  - Minimizada `0% GPU` (`0% CPU render` en fallback `tiny-skia`).
  - 1 proyecto activo `< 120 MB RAM`.
  - 3 proyectos (2 hibernados) `< 220 MB RAM`.
  - Dictado `whisper-cli` retorna a `0 MB` RAM residual.
- [ ] **Auditoría Secret Redactor, Sandbox y anti-regresión:** 0 fugas de secretos en logs/JSON/entorno aislado; pruebas pasadas de `CREATE_NO_WINDOW` (Win), `tooBroad`, `HTTP 499`, `max_trusted_cooldown`, `PendingIdleConfirmation`, `TabState::Unbuilt`, *Ink Nudge* AA y 0 OOM en sesiones largas; instaladores firmados probados en instalaciones limpias de Win/macOS/Linux.
- [ ] `STATUS.md` actualizado con mediciones finales de lanzamiento y tag **`v1.0.0`** en `main`.

---

## 4. Hoja de Ruta `Post-v1.0` (Escala Futura sin Romper el Núcleo)
Gracias a los contratos desacoplados definidos desde la Fase 0 (`arccode-core`, `CommandRegistry`, `schema_version`, traits de extensión y frontera `CommandInvocation`/`UiEvent`), quedan habilitadas sin reescritura:
1. **Modo Daemon IPC (`Unix socket` / `Named Pipe`) + *Live Handoff* de FDs/PTYs:** Extraer `arccode-runtime` a un daemon persistente independiente estilo Herdr para supervivencia ante reinicios/actualizaciones de la UI sin detener agentes ni PTYs.
2. **Federación Multi-Máquina por SSH:** Conectar máquinas remotas (`ControlMaster`/`ControlPersist` + `surface_interest`) unificando agentes locales y remotos en el mismo sidebar.
3. **Integración LSP automática con evicción FIFO:** Diagnósticos de compilación/tipos al editar archivos con límite estricto FIFO para evitar las fugas de memoria observadas en OpenCode.
4. **Cliente Web/Móvil remoto y Bots (Discord / Telegram):** Pairing TLS 1.3 + WebSocket (`herdr-web` / `gentle-shell-server`) y control asíncrono opcional desde mensajería.
5. **Macros Rápidas (`InputTrigger`), Paneles Declarativos (`PanelSlot` vía JSON/MCP) y nuevos Proveedores/CLIs:** Añadibles sin romper el núcleo ni introducir plugins `.dll`/`.so`.
