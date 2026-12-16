# Fase 3: MCPs Ligeros, Skills Estrictas, Voz Lazy y Multitarea (`v0.3.0-mcp-voice`)

> **Dependencias previas:** [Fase 2b (`v0.2b.0-multiagent`)](phase-2b.md)  
> **Documento rector:** [`../plan_maestro_arccode.md`](../plan_maestro_arccode.md)  
> **Etiqueta Git de cierre:** `v0.3.0-mcp-voice`

---

## 1. Objetivo
Integrar el ecosistema de herramientas MCP sin inflar el contexto (`< 2,000` tokens base), el repositorio de Skills del usuario con cero contaminación, el dictado por micrófono offline/privado/lazy (`0 MB` residuales) y la multitarea entre múltiples proyectos con hibernación de RAM y avisos agrupados.

---

## 2. Alcance Completo
- **MCPs (`rmcp 3.15.0`) + *Deferred Tool Search* obligatorio:**
  - Índice mínimo en prompt base (**`< 2,000` tokens** totales) resolviendo esquemas JSON completos bajo demanda (eliminando el *context bloat* de 50K–150K tokens).
  - **Set mínimo preconfigurado (3 piezas ligeras, `$0 USD`, sin API keys obligatorias):**
    1. **Workspace / Coding Tools nativas:** Lectura paginada, parches multi-archivo y búsqueda acotada al proyecto.
    2. **Context7:** Documentación actualizada de librerías bajo demanda (< 200 tokens iniciales).
    3. **`Fetch` local ligero (`$0 USD`, sin API key):** Lectura web limpia en Markdown (~1.2K tokens). **`Exa`** disponible como opcional BYOK.
  - **Regla Git/GitHub:** Si `gh` CLI está autenticado, se omite el MCP de GitHub.
  - **Navegación web ligera bajo demanda:** **`agent-browser`** (Rust+CDP, `< 50 ms`, `@e1`/`@e2`) por defecto; `@playwright/cli`, `Lightpanda` y `chrome-devtools-mcp` activables por proyecto cuando hagan falta.
  - **MCPs del usuario (`mcps.json`, `schema_version: 1`):** Globales o por proyecto con permisos granulares.
- **Repositorio de Skills del usuario — REGLA ESTRICTA DE CERO CONTAMINACIÓN y Techo 20,000 Tokens:**
  - Almacenamiento en `data_local_dir/skills/`, gestor visual y `/skill`.
  - **Garantía técnica:** Ninguna skill instalada entra jamás al prompt ni consume tokens salvo: (1) activación explícita en ese proyecto, (2) invocación directa (`/skill <nombre>`), o (3) instalación explícita en el perfil activo del proyecto.
  - **Presupuesto techo de personalización (`20,000` tokens):** Inspirado en Antigravity (`agy`), la suma de skills activas del proyecto, esquemas MCP cargados, reglas y workflows queda sujeta a un tope máximo de `20,000` tokens medido con `tiktoken-rs 0.12.1`, alertando antes de saturar free tiers.
- **Generative UI nativa básica en `iced` (cero WebView y cero `svg`/`resvg`):**
  - Renderizado nativo con **widgets nativos de `iced` + `iced::widget::canvas`** (`features = ["canvas", "wgpu", "tiny-skia"]`) para tablas estructuradas, checklists interactivos, formularios de alineación (`/grill-me`) y diagramas simples dentro de la conversación o fijados en panel lateral, **sin `wry`/WebView ni `resvg`**.
- **Voz a texto privada y lazy (`arccode-voice`, feature opcional `voice`):**
  - Cero escucha pasiva (*no wake-word*); stream `cpal 0.18.2` solo al pulsar botón/atajo.
  - **Descarga bajo demanda en primer uso (`$0 USD`):** Diálogo de consentimiento + progreso + **verificación SHA-256 en ~80 líneas de Rust `std` (RFC 6234, sin crates `sha2`/`zip`/`flate2`)** hacia `data_local_dir/voice_bin/whisper-cli` (descarga directa de binario o extracción con herramienta estándar `tar` del SO, o detección en `PATH`) y `data_local_dir/voice_models/ggml-small-q5_0.bin` (~190 MB; opcional `ggml-large-v3-turbo-q8_0.bin` ~880 MB).
  - **Pipeline DSP en Rust puro (0 crates extra):** Captura nativa `cpal` -> detección de permiso denegado (`RMS == 0` > 1 s con enlace directo a `ms-settings:privacy-microphone` o `x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone`) -> mezcla mono + adaptación `44.1→48 kHz` -> AGC `f32` (`-16 dBFS`) -> `nnnoiseless 0.5.2` (denoise + VAD con **pre-roll 200 ms y hangover 300 ms**) -> decimador FIR 3:1 (`48→16 kHz`) + cabecera WAV RIFF 44 bytes en `std` -> `whisper-cli` (latencia realista `2–5 s` con *initial prompt* para **Spanglish técnico**).
  - Audio temporal solo vía `stdin` o `cache_dir/voice_tmp/` borrado al instante (nunca toca la carpeta del proyecto).
  - Cierre inmediato en **Eco** (`0 MB` residuales) y TTL opcional de 30 s en **Equilibrado/Intensivo** antes de cerrar liberando el 100% de RAM.
- **Multitarea multi-proyecto, hibernación y avisos agrupados:**
  - Múltiples hilos por proyecto (`Mod+N`, `Mod+W`, `Ctrl+Tab`, búsqueda SQLite FTS5 `Mod+F`, archivado).
  - Hibernación automática de proyectos inactivos (`> 5 min`: descarga mensajes de RAM a SQLite manteniendo solo estado de alerta y Roll-up en sidebar).
  - Notificaciones agrupadas vía `notify-rust 4.19.0` (ventana de agrupación de 3 s; click-to-focus informativo en Windows; silenciables por proyecto).

---

## 3. Módulos Esperados (referencia)
- `arccode-runtime/src/mcp/{client.rs, deferred_search.rs, builtin_workspace.rs, fetch_local.rs}`
- `arccode-voice/src/{lib.rs, capture.rs, dsp.rs, downloader.rs, whisper_proc.rs}`
- `arccode-runtime/src/notifications.rs`
- `arccode-storage/src/skills_repo.rs`
- `arccode-ui/src/widgets/{voice_controls.rs, skills_popover.rs, project_sidebar.rs}`

---

## 4. Espacios Listos para Crecer
- Catálogo extensible de MCPs y Skills sin tocar `arccode-core`.
- Backend STT intercambiable detrás de `arccode-voice`.

---

## 5. Comprobaciones Prácticas de Cierre (DoD)
- [ ] **Contexto MCP:** Medición real confirma que los 3 MCPs por defecto con *Deferred Tool Search* inyectan **`< 2,000` tokens** en el prompt base.
- [ ] **Cero contaminación de Skills y techo 20K:** Instalar 20 skills en el repositorio de usuario sin activarlas añade exactamente **`0` tokens** al contexto del proyecto; activar skills/MCPs respetando el **techo máximo de `20,000` tokens** muestra aviso preventivo al aproximarse al límite; Generative UI básica renderiza tablas/checklists nativamente en `iced` sin procesos WebView.
- [ ] **Voz end-to-end:** Descarga bajo demanda de `whisper-cli` + `ggml-small-q5_0.bin` verificada por SHA-256; manejo probado de permiso denegado (`RMS == 0` -> botón a ajustes del SO); dictado de prueba en *Spanglish técnico* con voz suave y ruido ambiente transcribe correctamente y vuelve a **`0 MB` RAM residual** al cerrar el subproceso.
- [ ] **Multitarea y avisos:** 3 proyectos abiertos (1 activo + 2 hibernados) consumen **`< 220 MB RAM`**; 3 agentes solicitando permiso dentro de 3 s generan **1 sola notificación agrupada**; 0 archivos de audio/datos en carpeta del proyecto.
- [ ] `STATUS.md` actualizado y tag **`v0.3.0-mcp-voice`** en `main`.
