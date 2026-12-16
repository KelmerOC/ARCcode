# Fase 1: MVP Usable (`v0.1.0-mvp`)

> **Dependencias previas:** [Fase 0 (`v0.0.0-foundation`)](phase-0.md)  
> **Documento rector:** [`../plan_maestro_arccode.md`](../plan_maestro_arccode.md)  
> **Etiqueta Git de cierre:** `v0.1.0-mvp`

---

## 1. Objetivo
Entregar una primera versión mínima usable, ligera (`< 40 MB` RAM en reposo, `< 120 MB` con 1 proyecto), segura desde el primer día y operable 100% con teclado, con motor propio de combos/failover y proveedores gratuitos Tier 1.

---

## 2. Alcance Completo
- **`arccode-core`:**
  - `CommandRegistry` (fuente única de acciones), modos **`Build` / `Plan`** (solo lectura en `Plan`, atajo **`Mod+Shift+B`**) y validador base de atajos sin colisiones.
  - `CIR` (*Canonical Intermediate Representation*) agnóstico al proveedor con atomicidad de streaming, idempotencia (`call_id`), **`session_id` sticky** por sesión (preserva *prompt caching*) y **`session-profile-freeze`** (congela el perfil heredado al iniciar sesión).
  - Motor de **Combos Normales** (tiers + pesos), **Circuit Breaker** (`Closed -> Open -> Half-Open`) por `(provider_id, model_id, account_id)` con tope **`max_trusted_cooldown`** (impide bloqueos de 7 días por resets semanales), timeouts diferenciados (`ttft_timeout` 8–12 s, `chunk_idle_timeout` 15–20 s, `request_timeout` 90–180 s), clasificación estricta HTTP (**guarda `HTTP 499`** contra reintentos fantasma, **inspección de errores embebidos en `HTTP 200 OK`**, `429` separado de fallo de credencial OAuth, `502`/`503`/`529` vs `400` vs `401`/`402`/`403`) y **`Capability, Context & TPM Guard`** con `effective_tpm_cap` (nunca degrada silenciosamente `tools`).
  - Políticas de recorte *Head+Tail* (> 150 líneas / ~3,000 tokens -> 40 primeras + 80 últimas), compactación progresiva al **80%** con buffer mínimo **`max(15%, 16k tokens)`**, **precomputación en segundo plano / idle** y **evicción real de payloads compactados** (`state.output`/adjuntos viejos) en RAM para prevenir fugas OOM.
  - Utilidades puras de UI: `list_nav` y auto-contraste ***Ink Nudge* WCAG AA** (`INK_COVERAGE = 0.92`, `4.5:1` texto / `3:1` UI) en `std`.
- **`arccode-runtime` (proceso único vía `tokio::sync::mpsc`):**
  - Adaptadores Tier 1: **Google AI Studio**, **OpenRouter** (`:free`, `/api/v1/key`, `/api/v1/generation` con retardo 500–1500 ms), **Cerebras** (con validación estricta JSON/esquema) y **Ollama local**, respaldados por un **catálogo desacoplado estilo `models.dev` con snapshot tipado embebido offline**.
  - Cliente `reqwest 0.13.5` (`features = ["stream", "rustls-tls"]`) + módulo parser SSE propio (framing `\n\n`, reensamblado UTF-8 partido entre chunks TCP, eventos OpenAI/Anthropic/Gemini y **pings SSE keepalive** durante bloques `<think>`).
  - **`CREATE_NO_WINDOW` (`0x08000000`) obligatorio en todo subproceso Windows** (`windows-sys`/`CommandExt`) para eliminar flashes negros de consola.
  - **`keyring 4.2.0`** + **`Secret Redactor` base** (enmascara claves en logs/prompts desde el MVP).
  - **Aprobación inline/modal básica con guarda anti-error de 250 ms** y **cancelación explícita de canales `oneshot` huérfanos** al cerrar/cancelar sesión en **Modo Seguro**.
  - **Parada de Emergencia base (`Mod+Shift+Backspace`)** cancelando streams, `oneshot` pendientes y procesos hijos conservando borradores.
  - **Visor ligero de salida ANSI de comandos en Modo Seguro** (posponiendo el emulador VT100 interactivo completo a Fase 2a).
- **`arccode-storage` (fuera del proyecto vía `directories 6.0.0`):**
  - SQLite WAL + FTS5 (`rusqlite 0.44.0` con `features = ["bundled"]`), historial CIR, autosave de borradores cada 2 s, logs truncados en `cache_dir/truncated_outputs/` y **memoria persistente en 3 capas estilo Engram** (*Progressive Disclosure*: `mem_search` ~100 tok/ítem -> `mem_timeline` -> `mem_get_observation`, con `scope`, `topic_key` upsert e higiene `active`/`needs_review`, ≤ 800 tokens inyectados).
- **`arccode-ui` (`iced 0.14.0`):**
  - Vista Limpia *Zero-Chrome* con **pestañas *lazy* (`TabState::Unbuilt`)**, jerarquía estricta de barra de chat (máx. 4 controles fijos + avisos contextuales + engranaje), temas claro, oscuro y **`OLED Black`** (`#000000` / `solid`) validados con ***Ink Nudge* WCAG AA**, soporte **IME** (`Preedit`/`Commit`) y fallback `tiny-skia`, i18n **ES/EN** en vivo, barra de contexto diferenciando **`Exacto`** vs **`Estimado`** (`tiktoken-rs 0.12.1` + EMA) y pie discreto con modelo usado y aviso de relevo automático.

---

## 3. Módulos Esperados (referencia)
- `arccode-core/src/{commands.rs, cir.rs, router.rs, guard.rs, context_trim.rs, keymap.rs}`
- `arccode-runtime/src/{sse_parser.rs, secret_redactor.rs, providers/{ai_studio.rs, openrouter.rs, cerebras.rs, ollama.rs}, safe_exec.rs}`
- `arccode-storage/src/{db.rs, migrations.rs, memory.rs, drafts.rs}`
- `arccode-ui/src/{app.rs, views/clean_chat.rs, widgets/{chat_bar.rs, approval_modal.rs, output_viewer.rs}, i18n/}`

---

## 4. Espacios Listos para Crecer
- `ProviderAdapter`, `ThemePack`, `CommandRegistry` y contrato `UiEvent` / `CommandInvocation` completamente desacoplados para incorporar PTY interactiva, multi-agente, MCPs y voz en fases posteriores sin refactorizar el núcleo.

---

## 5. Comprobaciones Prácticas de Cierre (DoD)
- [ ] **RAM, GPU y Windows sin flashes:** Reposo `< 40 MB RAM` (`< 0.5% CPU`, `0 FPS`) con **`TabState::Unbuilt`** verificado al abrir 10+ pestañas guardadas, 1 proyecto activo `< 120 MB RAM`, ventana minimizada `0% GPU` (`0% CPU render` en `tiny-skia`) y **0 flashes de consola negra en Windows (`CREATE_NO_WINDOW`)**.
- [ ] **Privacidad y limpieza:** Verificado **0 archivos creados o modificados** por ARCcode dentro de la carpeta del proyecto del usuario; **0 secretos en texto plano** en `settings.json`, backups o `cache_dir/logs/`; arranque 100% offline con catálogo `models.dev` embebido.
- [ ] **Failover, guarda `HTTP 499` y memoria:** Simulación de `429`, `503`, timeout TTFT (`8–12 s`), error embebido en `HTTP 200 OK` y `max_trusted_cooldown` demuestra relevo limpio preservando CIR y `session_id` sticky; aborto **`HTTP 499`** genera **0 reintentos fantasma**; recorte *Head+Tail*, compactación precomputada (`max(15%, 16k)`) con **evicción real de payloads** y memoria FTS5 en 3 capas validados.
- [ ] **Seguridad, `Build`/`Plan`, *Ink Nudge* y teclado:** Modo **`Plan`** (`Mod+Shift+B`) bloquea ediciones por defecto; aprobación inline/modal aplica guarda de 250 ms y cancela `oneshot` huérfanos al cerrar sesión; *Ink Nudge* garantiza contraste WCAG AA (`4.5:1`/`3:1`) en temas personalizados y `OLED Black`; flujo completo operable 100% con teclado sin choques.
- [ ] `STATUS.md` actualizado con mediciones reales y tag **`v0.1.0-mvp`** en `main`.
