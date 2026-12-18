# STATUS.md — Estado actual del proyecto

> **Actualizado:** Tras completar y verificar la **estabilización individual de ArcCode (Etapa 5)** sobre OpenCode `v2.5.1` + `arccode-router` en Windows 11 x64 (`patches/opencode-stage5.patch`).

## Etapas completadas
- [x] **Etapa 1 — Base limpia de ARCapp en Windows:** Compilación MSVC/Zig de `herdr-core v0.1.23` + `herdr-app v0.1.21` con `conpty\`, cero telemetría, actualizador externo desactivado, `win98` (`CC-BY-SA-3.0`) eliminado desde fuente, sin `frame-welcome`, canal `HC_SESSION=arcapp`, continuidad al cerrar/reabrir y compatibilidad comunitaria verificada (`patches/herdr-app-stage1.patch`).
- [x] **Etapa 2 — ArcCode aislado + arranque directo + red de seguridad:**
  - OpenCode `v2.5.1` compilado como `dist\arcapp\arccode-core.exe` (`opencode v2.5.1`) + wrapper de aislamiento `dist\arcapp\arccode.exe`.
  - Arranque automático y directo en **ArcCode** al abrir sin espacios previos o crear un espacio local.
  - Config y Shadow Git `/undo` aislados en `<ARCAPP_HOME>\arccode\` sin ensuciar el proyecto ni tocar `%USERPROFILE%\.config\opencode` / `.local\share\opencode`.
  - **Parada de Emergencia** (`arcapp.emergency_stop`, botón `Stop` y `Ctrl+Shift+Backspace`) verificada con `0` procesos huérfanos.
- [x] **Etapa 3 — Llavero seguro de Windows + Sonda 20 s + Refresco sin fantasmas + Motor Revólver (`tools/arccode-router/`):**
  - Ajuste de arranque y título: evitada la duplicación de espacios al cerrar/reabrir `ARCapp` y conservado el título `ArcCode` en pestaña y lista de agentes.
  - Guardado de claves API en **Windows Credential Manager** (una entrada individual <= 2,500 bytes por clave, cero texto plano en disco y redacción automática `[REDACTED]`).
  - Proveedores gratuitos 2026 verificados (`google`, `openrouter`, `cerebras`, `groq` + secundarios opcionales; `github-models`, `chutes` y `huggingface` excluidos) con aviso explícito de privacidad para planes gratuitos que entrenan con prompts.
  - Sonda rápida de **20 s** con ordenamiento favoritos/latencia verde arriba y descartados (`Sin respuesta (>20s)`) al fondo; refresco individual por proveedor sincronizado con `models.dev` y `opencode.json` (cero modelos fantasma).
  - Motor **Revólver** acoplado silenciosamente en `arccode.exe` con rotación multi-clave sobre el mismo modelo, salto al siguiente modelo del combo, detección de errores en `HTTP 200 OK`, cancelación `499` sin reintentos, separación `401/403` vs `429` (cooldown <= 900 s), keepalive SSE y caché de sesión estable.
- [x] **Etapa 4 — Catálogo visual de Proveedores y Combos + ajustes previos (`patches/herdr-app-stage4.patch`):**
  - **Doble `Esc` en `ARCapp`:** Corregido manejo de `CSI ?...9001 h/l`, liberación/repetición Kitty (`EVENT_TYPES`) y salida inmediata de `escape` en `upstream/herdr-app` sin afectar `AltGr` ni atajos; verificado en vivo interrumpiendo streaming de `ArcCode`.
  - **Concurrencia acotada en sonda (`tools/arccode-router/src/prober.rs`):** Límite e intervalo mínimo por proveedor para evitar falsos `429` al sondear claves gratuitas reales.
  - **Catálogo visual (`frame-catalog` + `catalog_bridge`):** Accesible con el botón `Catálogo` en barra de pestañas, paleta de comandos, atajo `Ctrl+Shift+M` y CLI `arccode catalog`.
- [x] **Etapa 5 — Estabilización individual de ArcCode sobre OpenCode `v2.5.1` (`patches/opencode-stage5.patch` + `tools/arccode-router/`):**
  - **Barra minimalista de 1 fila (`mouse-bar.tsx`, `prompt/index.tsx`):** Reemplazadas las 2 filas anteriores por una única fila oscura monocromática (`[+]`, `Build`/`Plan`/`Ask`, modelo/combo/orquestador activo, `Permisos` [`Pedir revisión`/`Automático`/`Turbo`], `◔ XX%`, `🎙` placeholder Etapa 8 y `[↑/■]`) con compresión estricta para 80 cols.
  - **4 menús flotantes interactivos + Catálogo 2 paneles + `DialogOrchestrator`:** Popovers `+`, `Modo` (con botón clicable `Cambiar a Build y ejecutar este plan` al terminar en `Plan`), `Modelos y Combos` (4 favoritos máx + `Ver más`, buscador + proveedor no conectado, `Thinking effort` condicional con hover 150 ms / clic en `>` e inline `<90` cols), `Permisos`/`Context Window` (cuota por proveedor del Orquestador y estado Revólver); Catálogo dividido en 2 paneles con selección individual por API (`key_id`), `Copiar selección a otras APIs`, impacto al eliminar clave, validación pre-llavero (`401/403` y rechazo de prefijos de otros proveedores) y ventana `Crear / Editar Orquestador` con confirmación de conflicto de API compartida.
  - **Motor Core/Router y 11 salvaguardas UX:** Agente primario `ask`, `/undo` atómico multi-sesión (`SessionRevert.plan` + lock), hook `orchestrator` + cola secuencial `Semaphore(1)` por clave compartida, delegación anti-saturación, Ollama sin clave + SSE offline, fallback mixto Thinking->Estándar, validación de contexto `409`, guardia de claves pegadas en chat, tarjeta sin claves, cambio de modelo en streaming, banner cooldown `429` con modo solo Orquestador, auditoría colapsable por turno, cola ordenada de permisos y jerarquía estricta de `Esc`.

## Etapas pendientes
- [ ] **Etapa 6:** Integración avanzada en `ARCapp` y reparto multi-workspace.
- [ ] **Etapa 7:** Memoria persistente por proyecto fuera de la carpeta + flujo Gentle (`/grill-me`).
- [ ] **Etapa 8:** Entrada por voz local con consumo cero en reposo (`whisper.cpp`) + validación final integral.

## Comando exacto para abrir y probar ArcCode directamente en Windows
```powershell
D:\Test-repos\LlmCode\dist\arcapp\arccode.exe
```
*(O dentro de ARCapp: `powershell -NoProfile -ExecutionPolicy Bypass -File d:\Test-repos\LlmCode\scripts\run-arcapp.ps1`.)*
