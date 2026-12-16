# Investigación Técnica Fase 1: Dictado por Micrófono Ligero y Matriz de Diferencias entre Sistemas Operativos

> **Fecha de verificación:** Diciembre 2026  
> **Alcance:** Solo investigación técnica (sin modificación de código en `d:\Test-repos\LlmCode`).  
> **Objetivo:** Evaluar motores de dictado local/nativo integrables con Rust bajo demanda (carga *lazy* y liberación total de RAM) con soporte para **"Spanglish técnico"**, y documentar la matriz de diferencias entre **Windows, macOS y Linux** con versiones estables verificadas en `crates.io`.

---

## 1. Dictado por Micrófono Ligero y Gratuito Integrable con Rust (Tema 7)

### 1.1 Dictado Nativo del SO vs. Motores Locales Open-Source

| Criterio | Windows (`SpeechRecognition` / Voice Access WinRT) | macOS (`SFSpeechRecognizer` / Speech Framework) | Linux (Sin estándar único) | Motores Locales Open-Source (`whisper.cpp`, `Moonshine`, `sherpa-onnx`) |
| :--- | :--- | :--- | :--- | :--- |
| **Disponibilidad** | Integrado en Windows 10/11 (WinRT). | Integrado en macOS (requiere permiso explícito de micrófono + reconocimiento). | Fragmentado (PulseAudio/PipeWire para audio; sin API STT nativa del SO). | Multiplataforma idéntica (Windows, macOS, Linux). |
| **Costo y Privacidad** | Gratuito, offline parcial (Voice Access). | Gratuito; puede enviar audio a servidores de Apple si no se fuerza `requiresOnDeviceRecognition = true`. | N/A | 100% gratuito, 100% offline y privado. |
| **Spanglish Técnico** | **Bajo/Medio:** Los modelos nativos de Windows en español suelen transcribir mal términos en inglés (`commit`, `trait`, `Cargo.toml`) o los castellanizan fonéticamente. | **Medio:** Mejor que Windows, pero `SFSpeechRecognizer` está atado a un `Locale` único (es-ES o en-US), sufriendo en cambios rápidos de idioma. | N/A | **Alto (Whisper `small` / `large-v3-turbo`):** Entrenado en corpus multilingüe masivo; preserva `commit`, `merge`, `async`, `endpoint`, `Cargo.toml` dentro de frases en español. |
| **Control de RAM (Lazy Load)** | Gestionado por el SO (no controlable). | Gestionado por el SO (daemon `corespeechd`). | N/A | **Total:** Al ejecutar vía subproceso (`whisper-cli`) o liberar el contexto `whisper-rs`, se devuelve el **100% de la RAM** al SO al terminar. |
| **Integración Rust** | Compleja (`windows` crate + WinRT COM async). | Compleja (`objc2` / `block2` + Info.plist entitlements). | N/A | Directa (`whisper-rs`, `sherpa-onnx`, o `std::process::Command` hacia `whisper-cli`). |

---

### 1.2 Comparativa de Motores Locales Open-Source (CPU normal, sin GPU dedicada)

| Motor / Modelo | Tamaño en Disco | RAM en Ejecución | Latencia CPU (audio 5-10s) | Precisión "Spanglish Técnico" | Licencia | Veredicto |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **`whisper.cpp` `tiny` (`q5_0` / `q8_0`)** | ~32–42 MB | ~120–180 MB | < 0.3 s | **Baja:** Pierde términos técnicos en inglés y mezcla palabras. | MIT | Solo para comandos muy simples; insuficiente para código. |
| **`whisper.cpp` `base` (`q5_0` / `q8_0`)** | ~57–78 MB | ~180–260 MB | ~0.4–0.8 s | **Media-Baja:** Mejora en español, pero aún falla con `trait`, `async`, `Cargo.toml`. | MIT | Aceptable en equipos muy limitados. |
| **`whisper.cpp` `small` (`q5_0` / `q8_0`)** | ~190–264 MB | ~400–550 MB | ~1.0–2.2 s | **Buena:** Excelente equilibrio para Spanglish técnico en CPU normal. | MIT | **Recomendado por defecto** para equipos con 8 GB RAM. |
| **`whisper.cpp` `large-v3-turbo` (`q5_0`)** | ~574 MB | ~750–900 MB | ~2.0–4.0 s | **Muy Alta:** Preserva términos de programación en inglés con alta fidelidad. | MIT | Ideal si el equipo tiene 16+ GB RAM y tolera 2-4s de espera. |
| **`whisper.cpp` `large-v3-turbo` (`q8_0`)** | ~874–886 MB | ~1.0–1.2 GB | ~2.0–3.8 s | **Excelente (casi idéntica a F16):** El *sweet spot* de precisión/velocidad en CPU. | MIT | Mejor opción de máxima calidad en CPU moderna. |
| **Moonshine (Useful Sensors)** | ~50–150 MB | ~150–300 MB | **< 0.2 s (ultra baja)** | **Media:** Modelos específicos por idioma (español separado de inglés), lo que reduce precisión en Spanglish mixto. | **Community License** (restricción comercial >$1M) | Excelente para streaming ultra rápido monolingüe, peor para Spanglish y licencia restrictiva. |
| **Alibaba SenseVoice (Small)** | ~230 MB (ONNX) | ~350–450 MB | **< 0.3 s (no autoregresivo)** | **Media-Baja:** Enfocado en CJK (chino/japonés/coreano) e inglés; español es secundario. | Apache 2.0 | Muy rápido, pero inferior a Whisper en español técnico. |
| **NVIDIA Parakeet (TDT)** | ~600 MB+ | ~1.2+ GB | Lento en CPU (diseñado para GPU) | **Alta en español**, pero pesado sin GPU. | CC-BY-4.0 / NeMo | Descartado para CPU ligera bajo demanda. |
| **Vosk** | ~50 MB (small-es) | ~150–300 MB | < 0.3 s | **Muy Baja:** Modelos Kaldi monolingües; incapaz de transcribir términos en inglés dentro de español. | Apache 2.0 | Descartado para Spanglish técnico. |
| **`sherpa-onnx` (runtime)** | Depende del modelo | ~150–500 MB | Muy rápida (ONNX Runtime) | Depende del modelo cargado (soporta Whisper, SenseVoice, Paraformer, Silero VAD). | Apache 2.0 | Excelente runtime unificado si se usa ONNX. |

---

### 1.3 Manejo de Voces Suaves, Ruido Ambiente y Arquitectura de Liberación de RAM

1. **Voces suaves (AGC / Normalización):**
   - Los micrófonos de laptops o auriculares económicos suelen capturar voces suaves a -30 dBFS o menos, donde Whisper tiende a alucinar o devolver silencio.
   - **Solución recomendada en Rust:** Aplicar normalización de pico o RMS (*Automatic Gain Control* simple en DSP puro sobre el buffer `f32` capturado por `cpal`) antes de pasar el audio al supresor de ruido y al STT, apuntando a un nivel objetivo de ~ -16 dBFS / pico ~0.85 sin clipping.
2. **Ruido ambiente:**
   - **`nnnoiseless` (puerto Rust de RNNoise):** Red neuronal recurrente ultra ligera (< 1 MB RAM, sin dependencias C) que opera a 48 kHz en frames de 480 muestras (10 ms). Elimina ruido de ventiladores, teclado mecánico y estática antes de hacer *resampling* a 16 kHz para Whisper.
   - **VAD (Voice Activity Detection):**
     - **WebRTC VAD (`webrtc-vad`):** Ultraligero (DSP puro), ideal para detectar inicio/fin de habla en tiempo real y recortar silencios.
     - **Silero VAD (`silero-vad-rs`):** Red neuronal ONNX (~2 MB), mucho más preciso que WebRTC VAD en entornos ruidosos para evitar falsos positivos que disparen alucinaciones de Whisper.
3. **Liberación del 100% de RAM (Carga *Lazy*):**
   - **Estrategia Subproceso (`whisper-cli`):** Al pulsar el botón de micrófono, la app graba en memoria (`cpal` -> `nnnoiseless` -> WAV/PCM 16 kHz) y al soltar/terminar lanza `whisper-cli` (binario de `whisper.cpp`) pasándole el buffer/archivo. Al finalizar la transcripción, el proceso `whisper-cli` muere y **el SO recupera el 100% de la RAM (0 MB residuales)**, evitando fragmentación de memoria o fugas en la app principal.
   - **Alternativa In-Process (`whisper-rs`):** Útil si se quiere mantener el modelo pre-cargado para latencia cero en dictados continuos, pero retiene 400 MB–1.2 GB en RAM mientras el `WhisperContext` viva.

---

### 1.4 Versiones Estables Verificadas en `crates.io` (Audio, VAD, Denoise, STT)

| Crate | Versión Estable Verificada | Última Actualización | Propósito |
| :--- | :--- | :--- | :--- |
| **`cpal`** | `0.18.2` | 2026-08-16 | Captura de audio multiplataforma en tiempo real (WASAPI, CoreAudio, ALSA/PulseAudio/PipeWire). |
| **`nnnoiseless`** | `0.5.2` | 2025-12-18 | Supresión de ruido neuronal (RNNoise en Rust puro). |
| **`whisper-rs`** | `0.16.0` | 2026-03-12 | Bindings seguros de Rust para `whisper.cpp` (alternativa in-process a `whisper-cli`). |
| **`sherpa-onnx`** | `2.0.4` | 2026-12-09 | Bindings oficiales de Rust para `sherpa-onnx` (reemplaza a `sherpa-rs`, que está **deprecado**). |
| **`silero-vad-rs`** | `0.1.2` | 2025-04-04 | Wrapper Rust para Silero VAD (vía ONNX Runtime). |
| **`webrtc-vad`** | `0.4.0` | 2019-10-01 | Wrapper FFI para `libfvad` (requiere compilador C). |
| **`ort`** | *(pre-release `2.0.0-rc.x`)* | 2026-10-19 | Bindings de ONNX Runtime para Rust (sin versión estable `2.0.0` publicada aún en crates.io). |

---

## 2. Matriz de Diferencias entre Sistemas Operativos (Windows, macOS, Linux)

| Área | Windows (10 / 11) | macOS (Apple Silicon / Intel) | Linux (X11 / Wayland) | Crate Rust Recomendado (Versión Estable) |
| :--- | :--- | :--- | :--- | :--- |
| **Terminales Integradas (PTY)** | **ConPTY** (`CreatePseudoConsole`). Requiere Windows 10 1809+. Manejo de secuencias ANSI/VT100 y redimensionado vía API Win32. | **POSIX PTY** (`openpty` / `forkpty`). Comportamiento Unix estándar. | **POSIX PTY** (`openpty` / `forkpty`). Comportamiento Unix estándar. | **`portable-pty` `0.9.0`** (de WezTerm; abstrae ConPTY y POSIX PTY bajo una API única). |
| **Permisos y Captura de Micrófono** | Acceso vía **WASAPI** (por defecto compartido). El usuario puede desactivar el acceso global en *Configuración > Privacidad > Micrófono*, lo que hace fallar `cpal` silenciosamente o con `DeviceNotAvailable`. | Acceso vía **CoreAudio**. **Crítico:** Requiere `NSMicrophoneUsageDescription` en `Info.plist` (si es `.app` bundle) o permiso explícito al terminal padre en TCC (`tccutil`). Sin permiso, macOS devuelve silencio (ceros) o aborta. | Acceso vía **PipeWire** (estándar actual en distros modernas) o **PulseAudio** / **ALSA**. En Flatpak/Snap requiere portal de audio; en uso nativo suele ser inmediato. | **`cpal` `0.18.2`** |
| **Teclas del Sistema y Modificadores** | Modificador principal: **`Ctrl`** (`Control`). **`Alt`** para menús/accesos. **`Win`** reservada por el SO. Teclas **`F1–F12`** directas (en laptops puede requerir `Fn` según BIOS/Fn-Lock). | Modificador principal: **`Cmd`** (`Super` / `Meta`). **`Option`** (`Alt`) genera caracteres especiales (ej. `@`, `#`, `~`), no es un `Alt` clásico. **`F1–F12`** en laptops suelen estar mapeadas a brillo/volumen por defecto (requieren `Fn` salvo ajuste en Preferencias). | Modificador principal: **`Ctrl`**. **`Super`** reservada por el WM/DE (GNOME/KDE/Hyprland). **`Alt`** usada por WM para mover ventanas o menús. | Gestionado por el framework TUI/GUI (ej. `crossterm` / `winit`), mapeando `Cmd` en macOS a `Ctrl` lógico en Win/Linux. |
| **Atajos Reservados del SO (No interceptables o peligrosos)** | `Alt+F4` (cerrar ventana), `Win+L` (bloquear), `Ctrl+Alt+Del`, `F11` (pantalla completa en terminales/navegadores). | `Cmd+Q` (cerrar app), `Cmd+H` (ocultar app), `Cmd+Space` (Spotlight), `Ctrl+Cmd+F` (pantalla completa). | `Ctrl+Alt+F1..F7` (cambio de TTY), `Alt+F4` (cerrar en muchos DE), `Super` (overview/launcher). | Evitar asignar `F11`, `Alt+F4`, `Cmd+Q`, `Cmd+H` como atajos de la app. |
| **Notificaciones Nativas del SO** | Toast Notifications vía WinRT (`Windows.UI.Notifications`). | Notification Center vía `NSUserNotification` / `UNUserNotificationCenter` (requiere app bundle firmado para iconos/acciones avanzadas). | D-Bus (`org.freedesktop.Notifications`) implementado por GNOME, KDE, `dunst`, `mako`, etc. | **`notify-rust` `4.19.0`** |
| **Almacenamiento Seguro de API Keys** | **Windows Credential Manager** (límite práctico de ~2560 bytes por secreto). | **macOS Keychain** (puede mostrar diálogo de confirmación al usuario si cambia la firma del binario). | **Secret Service API** vía D-Bus (`gnome-keyring`, `kwallet`) o `keyutils` en kernel. | **`keyring` `4.2.0`** |
| **Rutas Estándar de Config / Datos** | `%APPDATA%\<app>\` (Roaming) y `%LOCALAPPDATA%\<app>\` (Local/Cache). | `~/Library/Application Support/<app>/` y `~/Library/Caches/<app>/`. | **XDG Base Directory:** `~/.config/<app>/`, `~/.local/share/<app>/`, `~/.cache/<app>/`. | **`directories` `6.0.0`** |

---

## 3. Resumen de Recomendaciones Técnicas para Implementación

1. **Motor STT:** Usar **`whisper.cpp`** ejecutado bajo demanda como subproceso (**`whisper-cli`**) con el modelo **`small` (`q5_0` o `q8_0`)** por defecto (o `large-v3-turbo` `q8_0` opcional para equipos con ≥16 GB RAM). Garantiza **0 MB de RAM residual** al terminar el dictado y la mejor precisión del mercado en **Spanglish técnico**.
2. **Pipeline de Audio en Rust:** `cpal` (`0.18.2`) → Normalización/AGC suave en `f32` → `nnnoiseless` (`0.5.2`) → VAD (`silero-vad-rs` `0.1.2` o `webrtc-vad` `0.4.0`) → `whisper-cli`.
3. **Capa OS Cross-Platform:** `portable-pty` (`0.9.0`), `notify-rust` (`4.19.0`), `keyring` (`4.2.0`) y `directories` (`6.0.0`), evitando atajos reservados (`Alt+F4`, `Cmd+Q`, `Cmd+H`, `F11`) y contemplando permisos de micrófono en macOS/Windows.
