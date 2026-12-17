# Investigación Factual: Voz Local y Matriz Multi-SO (Windows, macOS, Linux)

> **Fecha de verificación:** Diciembre de 2026  
> **Alcance:** Motores de dictado por voz offline, pipeline de audio/ruido/VAD, crates verificados en `crates.io` y matriz de diferencias técnicas entre Windows 10/11, macOS 13+ y Linux.

---

## 1. Dictado por Micrófono: Nativo del SO vs Motores Locales Open-Source

| Criterio | Windows (`SpeechRecognition` / Voice Access WinRT) | macOS (`SFSpeechRecognizer` / Speech Framework) | Linux | Motores Locales Open-Source (`whisper.cpp`, `Moonshine`, `sherpa-onnx`) |
| :--- | :--- | :--- | :--- | :--- |
| **Disponibilidad** | Integrado en Windows 10/11 (WinRT). | Integrado en macOS (requiere permiso de micrófono + reconocimiento). | Sin API STT estándar del SO (solo captura PulseAudio/PipeWire/ALSA). | Idéntica en Windows, macOS y Linux. |
| **Privacidad** | Offline parcial (Voice Access). | Puede enviar audio a Apple salvo forzar `requiresOnDeviceRecognition = true`. | N/A | 100% offline y local. |
| **Spanglish técnico** | **Bajo/Medio:** modelos en español suelen castellanizar o transcribir mal términos como `commit`, `trait`, `Cargo.toml`. | **Medio:** `SFSpeechRecognizer` queda atado a un `Locale` único (`es-ES` o `en-US`). | N/A | **Alto (Whisper `small` / `large-v3-turbo`):** corpus multilingüe que preserva términos en inglés dentro de frases en español. |
| **Liberación de RAM** | Gestionado por el SO. | Gestionado por el daemon `corespeechd`. | N/A | Ejecutado como subproceso (`whisper-cli`), el SO recupera el **100% de la RAM** (`0 MB` residuales) al finalizar; in-process (`whisper-rs`) retiene 400 MB–1.2 GB mientras viva el contexto. |

### 1.1 Comparativa de Modelos Locales (CPU normal, sin GPU dedicada)

| Motor / Modelo | Tamaño en disco | RAM en ejecución | Latencia CPU (5–10 s audio) | Precisión *Spanglish técnico* | Licencia |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **`whisper.cpp` `tiny` (`q5_0` / `q8_0`)** | ~32–42 MB | ~120–180 MB | < 0.3 s | **Baja:** pierde términos en inglés. | MIT |
| **`whisper.cpp` `base` (`q5_0` / `q8_0`)** | ~57–78 MB | ~180–260 MB | ~0.4–0.8 s | **Media-Baja:** falla con `trait`, `async`, `Cargo.toml`. | MIT |
| **`whisper.cpp` `small` (`q5_0` / `q8_0`)** | ~190–264 MB | ~400–550 MB | ~1.0–2.2 s *(2–5 s en frío)* | **Buena:** preserva términos técnicos mixtos en CPU de 8 GB RAM. | MIT |
| **`whisper.cpp` `large-v3-turbo` (`q5_0`)** | ~574 MB | ~750–900 MB | ~2.0–4.0 s | **Muy Alta.** | MIT |
| **`whisper.cpp` `large-v3-turbo` (`q8_0`)** | ~874–886 MB | ~1.0–1.2 GB | ~2.0–3.8 s | **Excelente** (casi idéntica a F16). | MIT |
| **Moonshine (Useful Sensors)** | ~50–150 MB | ~150–300 MB | < 0.2 s | **Media:** modelos separados por idioma. | **Community License** (restricción comercial >\$1M) |
| **Alibaba SenseVoice (Small)** | ~230 MB (ONNX) | ~350–450 MB | < 0.3 s | **Media-Baja:** enfocado en CJK e inglés. | Apache-2.0 |
| **NVIDIA Parakeet (TDT)** | ~600 MB+ | ~1.2+ GB | Lento en CPU | **Alta en español**, diseñado para GPU. | CC-BY-4.0 / NeMo |
| **Vosk** | ~50 MB (`small-es`) | ~150–300 MB | < 0.3 s | **Muy Baja:** Kaldi monolingüe. | Apache-2.0 |
| **`sherpa-onnx` (runtime)** | Según modelo | ~150–500 MB | Muy rápida (ONNX) | Soporta Whisper, SenseVoice, Paraformer, Silero VAD. | Apache-2.0 |

### 1.2 Detalles Técnicos de Audio, Ruido y Crates Verificados

- **Voces suaves y captura `cpal`:** micrófonos de portátiles capturan a menudo a `-30 dBFS` o menos (donde Whisper tiende a alucinar o devolver silencio), y `cpal` no garantiza abrir cualquier dispositivo directamente a 48 kHz mono (habitualmente 44.1/48 kHz estéreo), requiriendo mezcla mono + adaptación hacia 48 kHz y normalización/AGC `f32` hacia ~`-16 dBFS` (pico ~`0.85`).
- **Supresión de ruido (`nnnoiseless`):** puerto Rust de RNNoise (<1 MB RAM, sin C), opera estrictamente a **48 kHz en frames de 480 muestras (10 ms)**; requiere decimador 3:1 (`48 -> 16 kHz`) y cabecera WAV RIFF de 44 bytes para `whisper-cli`.
- **VAD (Voice Activity Detection):** frame a frame de 10 ms amputa consonantes iniciales, mitigado con buffer *pre-roll* de ~200 ms y *hangover* de ~300 ms. Silero VAD (~2 MB ONNX) ofrece mayor inmunidad que WebRTC VAD en entornos ruidosos.
- **Crates Rust verificados en `crates.io`:**
  - `cpal = "0.18.2"` (`2026-08-16`)
  - `nnnoiseless = "0.5.2"` (`2025-12-18`)
  - `whisper-rs = "0.16.0"` (`2026-03-12`)
  - `sherpa-onnx = "2.0.4"` (`2026-12-09`; reemplaza a `sherpa-rs`, deprecado)
  - `silero-vad-rs = "0.1.2"` (`2025-04-04`)
  - `webrtc-vad = "0.4.0"` (`2019-10-01`, FFI a `libfvad`, requiere compilador C)
  - `ort`: únicamente **pre-release `2.0.0-rc.x`** (`2026-10-19`, sin `2.0.0` estable publicada).

---

## 2. Matriz Factual entre Sistemas Operativos

| Área | Windows 10 (1809+) / 11 | macOS 13+ (Apple Silicon / Intel) | Linux (X11 / Wayland) | Crate Rust verificado |
| :--- | :--- | :--- | :--- | :--- |
| **PTY** | **ConPTY** (`CreatePseudoConsole`, Windows 10 1809+). | **POSIX PTY** (`openpty` / `forkpty`). | **POSIX PTY** (`openpty` / `forkpty`). | `portable-pty = "0.9.0"` |
| **Micrófono y permisos** | **WASAPI** (compartido). Privacidad bloqueada (`ms-settings:privacy-microphone`) devuelve `DeviceNotAvailable` o `RMS == 0`. | **CoreAudio**. Exige `NSMicrophoneUsageDescription` en `Info.plist` (bundle `.app`) o permiso TCC al terminal padre; sin permiso entrega ceros (`RMS == 0`). Enlace: `x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone`. | **PipeWire** / **PulseAudio** / **ALSA** (en Flatpak/Snap requiere portal de audio). | `cpal = "0.18.2"` |
| **Modificadores y teclado** | `Ctrl` primario. `Win` reservada. **`Ctrl+Alt` = `AltGr`** en ES/LATAM. **`Alt+Shift`** cambia idioma. `Fn` afecta `F1–F12` en laptops. | `Cmd` primario. `Option` (`Alt`) genera `@`, `#`, `~`. `Ctrl` libre para terminal (`Ctrl+C/A/E/J`). **`Ctrl+Space`** cambia fuente de entrada. `F1–F12` requieren `Fn` por defecto en portátiles. | `Ctrl` primario. `Super` reservada al WM/DE. **`Ctrl+Space`** activa IBus/Fcitx; IBus intercepta `Ctrl+Shift+U` / `Ctrl+Shift+E` (y `Ctrl+.` en algunos GNOME). | — |
| **Atajos reservados del SO** | `Alt+F4`, `Ctrl+Shift+Esc`, `Ctrl+Alt+Del`, `Win+*`, `Alt+Shift`, `F10`, `F11`. | `Cmd+Q`, `Cmd+H`, `Cmd+M`, `Cmd+Tab`, `Cmd+Space`, ``Cmd+` ``, `Ctrl+Up/Down`, `Ctrl+Space`, `Ctrl+Cmd+F`. | `Ctrl+Alt+F1..F7`, `Alt+F4`, `Ctrl+Alt+L`, `Super+*`, `Ctrl+Space`, `F10`, `F11`. | — |
| **Notificaciones** | Toast WinRT (`winrt-notification`): botones interactivos/callbacks limitados. | Notification Center (`UNUserNotificationCenter`; bundle firmado para acciones avanzadas). | D-Bus (`org.freedesktop.Notifications`). | `notify-rust = "4.19.0"` |
| **Almacén de secretos** | **Windows Credential Manager** (~2,560 bytes máx. por entrada). | **macOS Keychain** (puede pedir confirmación si cambia firma del binario). | **Secret Service API** (D-Bus: `gnome-keyring`, `kwallet`) o `keyutils`. | `keyring = "4.2.0"` |
| **Rutas estándar** | `%APPDATA%\<app>\` y `%LOCALAPPDATA%\<app>\`. | `~/Library/Application Support/<app>/` y `~/Library/Caches/<app>/`. | XDG: `~/.config/<app>/`, `~/.local/share/<app>/`, `~/.cache/<app>/`. | `directories = "6.0.0"` |
| **Sandbox sin Docker** | **Job Objects** (`KILL_ON_JOB_CLOSE`), **Restricted Tokens**, ACLs NTFS, **AppContainer** (aisla FS/registro/red; rompe toolchains/ACLs si no se conceden permisos explícitos). | **Seatbelt (`sandbox-exec -f profile.sb`)** (deprecado por Apple pero estándar de facto, devuelve `EPERM` en `~/.ssh`/`~/.aws`); **Apple Containerization Framework** (`container` CLI en macOS Tahoe+ Apple Silicon). | **Bubblewrap (`bwrap`)** (mount/user namespaces sin root) + **Landlock LSM** (+ `seccomp-bpf` / Sandlock ~5 ms arranque). | `windows-sys = "0.101.0"`, `libc = "0.2.191"` |
