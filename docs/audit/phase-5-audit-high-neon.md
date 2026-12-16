# Auditoría Final Fase 5 (`High` + `Neon`): Hallazgos, Verificación y Trazabilidad

> **Fecha:** 2026-12-15  
> **Participantes:** Sub-agente Auditor **`auditor-high`** (modelo `Gemini 4 Hydrogen (High)`) + Coordinador **`Neon`** (`Gemini 4 Neon (High)`)  
> **Documento auditado:** [`../plan_maestro_arccode.md`](../plan_maestro_arccode.md)  
> **Contrastado contra:** [`../../gemini-code-1797374567333.md`](../../gemini-code-1797374567333.md) y los 4 informes de Fase 1 en [`../research/`](../research/README.md)  
> **Estado:** **24 hallazgos detectados (11 Alta, 10 Media, 3 Baja) — 100% corregidos y aplicados en [`../plan_maestro_arccode.md`](../plan_maestro_arccode.md)**

---

## 1. Informe Íntegro del Sub-Agente Auditor (`Hydrogen High`)

### EJE 1: Minimalismo de Rust, lenguajes y librerías
- **[ALTA] MSRV inconsistente (`1.88+` vs `notify 9.0.0` `1.91.0`) — §1.2, §2.1, §4.1 Fase 0:** El plan inicial fijaba MSRV `1.88+`, pero `notify = "9.0.0"` exige **Rust `1.91.0`**. Además, versiones recientes de `gix` suben el MSRV en líneas posteriores. **Corrección aplicada:** Subir el MSRV declarado a **`1.91+`** (fijado en `rust-toolchain.toml`).
- **[ALTA] Faltan crates/primitivas OS indispensables para Sandbox y Parada de Emergencia — §2.1, §2.6:** `std::process::Command` no expone Job Objects, AppContainer, Restricted Tokens, `setpgid`/`killpg` ni Landlock LSM. **Corrección aplicada:** Añadir en §2.1 los bindings OS mínimos con versión estable exacta verificada (`windows-sys = "0.101.0"` en target Windows y `libc = "0.2.191"` en target Unix) y restringirlos a `arccode-runtime/src/platform/`.
- **[ALTA] Falta componente servidor HTTP para el Proxy local (`127.0.0.1`) — §2.1, §2.4, §2.6:** El plan dependía de un *"proxy local de credenciales/LLM (`127.0.0.1`)"* para CLIs externos y protección de API keys, pero §2.1 no incluía ningún servidor HTTP. **Corrección aplicada:** Declarar explícitamente **`axum = "0.8.9"`** (comparte pila Tokio/Hyper con `rmcp 3.15.0` sin duplicar motores).
- **[ALTA] `reqwest 0.13.5` no parsea SSE ni fija TLS ligero — §2.1, §2.3:** `reqwest` solo entrega `bytes_stream()`. Sin especificar parser SSE (framing `\n\n`, `data:`, `[DONE]`, UTF-8 partido entre chunks TCP, eventos `event:` distintos en Anthropic/Gemini/OpenAI) ni `rustls-tls` (para evitar depender de OpenSSL en Linux), habría fallos de streaming y cross-compile. **Corrección aplicada:** Explicitar `reqwest = "0.13.5"` con `features = ["stream", "rustls-tls"]` y módulo parser SSE puro en `arccode-runtime`.
- **[MEDIA] Resampling 48 kHz -> 16 kHz, cabecera WAV y `rusqlite` `bundled` sin especificar — §2.1, §2.5:** `nnnoiseless 0.5.2` exige 48 kHz (480 muestras) y `whisper-cli` exige WAV PCM 16 kHz, pero §2.1 omitía el resampling. **Corrección aplicada:** Explicitar decimador puro en Rust 3:1 con filtro pasa-bajos anti-aliasing + cabecera WAV RIFF de 44 bytes en `std` (0 crates extra), y exigir **`features = ["bundled"]`** en `rusqlite = "0.44.0"` para garantizar SQLite + FTS5 en Windows y Linux sin `libsqlite3-dev`.
- **[MEDIA] Contradicción `gix 0.70.0` vs `git` CLI y compilación pesada — §2.1, §2.6, §2.7, §3.6:** §2.1 decía que `git` CLI se invocaba únicamente para `worktree add/remove`, pero §2.6/§2.7/§3.6 exigen Shadow Checkpoints y `merge`/integración a la rama principal. **Corrección aplicada:** Usar `gix = "0.70.0"` con `default-features = false` (solo lectura/diffs/rev-walk) y reconocer en §2.1 que `git` CLI se invoca para `worktree`, `merge`/`apply` y creación/restauración de refs de checkpoint.
- **[MEDIA] Widget Terminal en `iced 0.14.0`, IME/Wayland y fallback sin GPU — §1.2, §2.1:** `alacritty_terminal 0.26.0` no es un widget de `iced`; renderizarlo exige un widget custom `Canvas`/`Shader`, manejo explícito de eventos **IME** (`Preedit`/`Commit` para tildes/teclas muertas ES/LATAM y Wayland) y fallback software (`tiny-skia`) en VMs/laptops sin Vulkan/DX12. **Corrección aplicada:** Documentar ambos en §0.2/§2.1 y aclarar el caso software en la meta de `0% GPU`.
- **[BAJA] `notify-rust 4.19.0` en Windows — §0.2, §3.5:** En Windows usa `winrt-notification`, donde botones de acción interactiva/callbacks tienen soporte limitado frente a Linux D-Bus o macOS. **Corrección aplicada:** Marcar las notificaciones en Windows como informativas / click-to-focus básico.

---

### EJE 2: Tabla maestra de atajos (`F1`–`F12`, controles habituales y cero colisiones)
- **[ALTA] `Ctrl+Space` (Leader Key) choca con macOS Input Source, Linux IME y `EmbeddedTerminal` — §3.2, §4.2 A, §4.2 B:**
  - En **macOS** con 2+ idiomas, `Ctrl+Space` cambia la fuente de entrada del sistema por defecto.
  - En **Linux** (Fcitx/IBus), `Ctrl+Space` activa/alterna el IME.
  - En **`EmbeddedTerminal`**, incluir `Ctrl+Space` en la allowlist secuestra `NUL` (`0x00`) en Emacs/readline, Neovim y `tmux`.
  - Además existía contradicción en `terminal.toggle` (`Mod+J` / ``Ctrl+` `` en Global vs `Ctrl+Space, w` en PTY).
  - **Corrección aplicada:** Dejar **`Shift+Esc`** como escape único y visible de `EmbeddedTerminal` (sacando `Ctrl+Space` de la allowlist del PTY; `Cmd+J` permitido solo en macOS dentro de la allowlist sin tocar `Ctrl+J`), y cambiar la Leader Key global a **`Mod+E`** (`h/j/k/l`, `s/v`, `z`, `w`).
- **[ALTA] `Alt+Shift+Space` (`voice.ptt`) activa cambio de idioma de teclado en Windows — §4.2 A:** En Windows, `Alt+Shift` alterna el idioma/layout del teclado. **Corrección aplicada:** Reemplazar por **`Mod+Shift+Space`** (Perfil 1) y **`F6` (mantener)** (Perfil 2 con supresión de auto-repeat y aviso de `Fn`).
- **[MEDIA] `Mod+/` (`help.shortcuts`) y ``Ctrl+` `` (`terminal.toggle`) en teclados ES/LATAM — §4.2 A:** En teclados ES/LATAM `/` es `Shift+7` y `` ` `` es tecla muerta. **Corrección aplicada:** Usar **`F1` / `Mod+Shift+H`** para ayuda y **`Mod+J`** como primario único de terminal (con ``Ctrl+` `` solo como alias opcional para layout US).
- **[MEDIA] Acciones faltantes y detalles de foco en §4.2:**
  1. Faltaba atajo directo para **`chat.focus`** (`Mod+L`).
  2. Faltaban **`thread.close`** (`Mod+W`) y **`pane.next` / `pane.prev`** (`Mod+Shift+]` / `Mod+Shift+[`).
  3. En **`MultiAgentView`**, al pulsar `Shift+I` (*Corregir en vivo*) el campo modal cede el foco a `ChatInput`/Modal y desactiva atajos de una letra mientras se escribe.
  4. En **`ApprovalQueue`**, exigir `a`/`Enter` (aprobar) y `r` (rechazar) con **guarda anti-error de 250 ms tanto al aprobar como al rechazar**, bloqueando atajos de una tecla si hay foco en filtros o campos de motivo.
  5. En **Perfil 2 (`Directo F1–F12`)**, explicitar banner visual cuando `EmbeddedTerminal` tiene el foco (*"Foco en PTY: teclas van al CLI · `Shift+Esc` para salir · F1–F12 van al CLI"*).

---

### EJE 3: Dictado por micrófono viable, ligero y sin costos ocultos
- **[ALTA] Origen, instalación y ubicación del binario `whisper-cli` sin definir — §2.1, §2.5, §2.7:** Faltaba definir dónde vive el binario `whisper-cli` y cómo se obtiene sin engordar el instalador base (~10–20 MB). **Corrección aplicada:** Añadir `data_local_dir/voice_bin/` y definir descarga **bajo demanda al activar voz por primera vez** (consentimiento + progreso + **verificación SHA-256**) desde releases verificados de `whisper.cpp` (o reutilizar `whisper-cli` en `PATH`) junto con `ggml-small-q5_0.bin` desde Hugging Face a `$0 USD`.
- **[ALTA] Desajuste en `cpal` (frecuencia/canales del dispositivo) y pérdida de inicio de palabra en VAD — §2.5:** `cpal` no garantiza abrir cualquier micrófono a 48 kHz mono, y el VAD frame a frame de 10 ms amputa consonantes iniciales. **Corrección aplicada:** Explicitar mezcla mono + adaptación `44.1→48 kHz` y VAD con **ring-buffer pre-roll de 200 ms y hangover de 300 ms**.
- **[MEDIA] Promesa de "1–2 s" en frío y protección de permisos macOS/Windows/Linux — §0.2, §2.1, §2.5:** Se ajustó la expectativa en frío en CPU normal a **2–5 s**, se añadió **TTL opcional de 30 s** en Equilibrado/Intensivo (manteniendo cierre inmediato `0 MB` en Eco), detección automática de silencio plano (`RMS == 0` por > 1 s) con enlaces directos `ms-settings:privacy-microphone` y `x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone`, y regla de audio temporal exclusivamente vía `stdin` o `cache_dir/voice_tmp/` borrado al instante.

---

### EJE 4: Contradicciones UI vs CLIs externos y proveedores gratuitos
- **[ALTA] Proxy local (`127.0.0.1`) y montaje RO de OAuth rompen CLIs reales — §2.4, §2.6:**
  1. `claude` habla Anthropic Messages (`/v1/messages`), `codex` usa OpenAI Responses (`/v1/responses`), `gemini` usa Gemini API y `agy` usa autenticación Google/ADC propia. **Corrección aplicada:** Proxy `axum 0.8.9` multi-protocolo con rutas diferenciadas para CLIs compatibles con `BASE_URL` y aclaración de que `agy` usa flujo nativo.
  2. Montar OAuth en solo-lectura rompe la renovación del token (`EPERM`/`EROFS`). **Corrección aplicada:** Montar en **RW acotado exclusivamente** el archivo/subdirectorio de sesión del CLI seleccionado (nunca `$HOME`, `~/.ssh`, `~/.aws`).
- **[ALTA] El `Capability & Context Guard` ignoraba topes TPM/RPD como Groq 8K TPM y `/swarm` con OpenRouter 50 RPD — §1.3, §2.3:** **Corrección aplicada:** Añadir **`effective_tpm_cap`** al Guard (`min(max_context_tokens, effective_tpm_cap)`) y mostrar advertencia preventiva en Combos de Orquestación cuando se asignen proveedores de cuota baja (`< 100 RPD`, `<= 1 RPS`, `8K TPM`) a múltiples trabajadores paralelos.
- **[MEDIA] "Reversión idéntica" y Diffs (`gix`) en proyectos sin Git — §2.4, §2.7, §3.6:** **Corrección aplicada:** En carpetas sin `.git`, ARCcode inicializa un **repositorio shadow git externo en `data_local_dir/checkpoints/<project_hash>/`** (fuera del proyecto).
- **[MEDIA] "Corregir en vivo" y Cola de Aprobaciones sobre CLIs headless — §2.4, §3.3:** **Corrección aplicada:** En CLIs headless (`claude -p`, `codex exec`, `gemini -p`, `opencode run`), *Pausar/Corregir en vivo* cancela el turno actual y reanuda sesión con la corrección (`--resume`/nuevo turno), sin usar `SIGSTOP`.
- **[BAJA] Latencia de `/api/v1/generation` en OpenRouter — §1.3, §3.6:** Documentado el retardo asíncrono de ~500–1500 ms tras el fin del stream antes de consolidar el conteo `"Exacto"`.

---

### EJE 5: Vacíos y sintaxis en los 5 diagramas Mermaid
1. **[ALTA] Diagrama 1:** Se conectaron `R_PTY --> UI_VIEWS`, `UI_VIEWS/UI_QUEUE --> C_CMD`, `R_CLI --> R_SBX --> R_PTY`, `R_SEC --> R_HTTP/R_CLI`, se incluyeron `gix 0.70.0` y `notify-rust 4.19.0` y se añadió el subgrafo explícito `EXT` (*Puntos de Extensión*).
2. **[ALTA] Diagrama 2:** Se bifurcó explícitamente **Motor Propio ARCcode** vs **CLI Externo** (sin atribuir relevo mid-turn a CLIs), se añadió resample `48→16 kHz` y aviso de permiso de micrófono, se separó `400` de `401/402/403` y tras `EMERG` se mostró conservación de borrador + decisión del usuario.
3. **[MEDIA] Diagrama 3:** Se sustituyó la sintaxis `&` por aristas individuales portables, se añadieron recuperación offline (`Ollama`) y aprobaciones Modo Seguro/Turbo, y se añadió el bloque `SYS_EXT` (*Sistemas y Actores Externos*).
4. **[MEDIA] Diagrama 4:** Se reemplazaron aristas entre subgraphs por nodos de hito, se alineó la división `Fase 1`, `Fase 2a`, `Fase 2b`, `Fase 3`, `Fases 4–5` y se separó explícitamente `Post-v1.0`.
5. **[ALTA] Diagrama 5:** Se conectó el 6.º recurso (`WATCH` cambios externos) a `MED` y al bloqueo de `GIT_Q`, se envolvió `AG2 (CLI Externo)` con `Sandbox + Proxy`, se conectó `PKG_M` hacia `WT` (no `MAIN_REPO`), se reflejó *shadow git* sin `.git` y se añadió liberación de leases/locks en `Parada de Emergencia o Crash Recovery`.

---

### EJE 6: Modificabilidad / escalabilidad futura vs viabilidad del MVP
- **[ALTA] Emulador VT100 completo en MVP (`v0.1`) — §4.1 Fase 1:** Se trasladó la terminal PTY interactiva completa (`alacritty_terminal` + IME) a **Fase 2a (`v0.2a`)**, manteniendo en **Fase 1 (`v0.1`)** un visor ligero de salida ANSI en Modo Seguro.
- **[MEDIA] Proceso único vs daemon IPC — §1.3, §2.2:** Se fijó explícitamente **proceso único con canales `tokio::sync::mpsc` en memoria** para MVP–v1.0, reservando daemon IPC para Post-v1.0.
- **[BAJA] Alcance de `PanelSlot` — §2.2:** Se aclaró que en Rust/`iced` corresponde a extensibilidad modular en compilación y paneles declarativos JSON/MCP en Post-v1.0 (no `.dll`/`.so`).

---

### EJE 7: Dependencias faltantes en el orden de las fases y estrategia Git/Docs
- **[ALTA] `Cola de Aprobaciones` en Fase 3 mientras Modo Seguro estaba en F1 y Multi-Agente en F2 — §4.1:** Se movió aprobación inline/modal básica (250 ms) a **Fase 1 (`v0.1`)** y la Cola FIFO multi-agente completa a **Fase 2b (`v0.2b`)**.
- **[ALTA] `keyring 4.2.0` y `Secret Redactor` omitidos en Fase 1 — §4.1:** Se incluyeron obligatoriamente en **Fase 1 (`v0.1`)** (además de la auditoría formal en Fase 5).
- **[MEDIA] Fase 2 sobrecargada — §4.1:** Se dividió en **`Fase 2a (v0.2a)`** y **`Fase 2b (v0.2b)`**, ubicando las Skills base (`/grill-me`, `/swarm`) en `F2b`.
- **[MEDIA] DoD incompletos en Fases 1–4 — §4.1:** Se completaron las comprobaciones prácticas de cierre para todas las fases (0 archivos en carpeta del proyecto, mutex lockfiles, `< 2K` tokens MCP, SHA-256 voz, tema JSON sin recompilar).
- **[BAJA] Estrategia Git y Docs — §4.4:** Se añadió el tag `v0.0.0-foundation`, sincronización obligatoria de `STATUS.md`, checks CI (`cargo tree`, MSRV, lista cerrada) y Paso 0 en el Protocolo de Diagnóstico Rápido.

---

## 2. Aportes Complementarios de Coordinación (`Neon`) Integrados en la Auditoría

Durante la síntesis entre Fase 1 y la revisión conjunta con `auditor-high`, **Neon** aportó y validó adicionalmente estos ajustes clave que quedaron reflejados en el Plan Maestro:

1. **Dependencia crítica de seguridad en MVP (`v0.1`):** Inclusión de **Parada de Emergencia base** ya desde Fase 1 junto con la aprobación inline/modal (250 ms), `keyring 4.2.0` y `Secret Redactor`.
2. **Windows Sandbox pragmático (§0.2, §2.6):** Definición de **Job Objects + Restricted Token + ACL de worktree + Env Scrubbing + Proxy localhost** como default compatible en Windows, dejando **AppContainer** como perfil estricto opcional (para no romper toolchains locales ni loopback HTTP).
3. **MCP por defecto $0 USD sin claves obligatorias (§2.8):** Sustitución de `Exa` por **`Fetch` local ($0 USD, sin API key)** como tercer MCP preconfigurado (`Exa` disponible como opcional BYOK).
4. **Cobertura Tier 1 gratuita desde MVP (§1.3, §4.1):** Inclusión de **Cerebras** desde Fase 1 junto a Google AI Studio, OpenRouter `:free` y Ollama local para ofrecer un proveedor ultrarrápido de respaldo desde `v0.1`.
5. **Trazabilidad en Diagrama 1 y Tabla de Atajos:** Explicitación de las aristas `R_CLI -> R_SBX -> R_PTY` y `R_SEC -> R_HTTP/R_CLI` en el Diagrama 1, y verificación de prohibición de `Ctrl+Shift+Esc` (Administrador de Tareas en Windows) y `Alt+Shift+Space` (cambio de idioma en Windows).
