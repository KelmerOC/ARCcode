# AGENTS.md — Guía Operativa de Ingeniería para ARCcode

> **Proyecto:** **ARCcode** (binario `arccode`, espacio de crates `arccode-*`)  
> **Carpeta oficial del proyecto:** `D:\Test-repos\LlmCode`  
> **Estado actual:** Planificación y Auditoría Fase 5 (`High` + `Neon`) completadas; repositorio en estado documental previo a **Fase 0 (`v0.0.0-foundation`)**.  
> **Documento rector:** [`docs/plan_maestro_arccode.md`](docs/plan_maestro_arccode.md)

---

## 0. Regla Obligatoria de Espacio de Trabajo (Única Fuente de Verdad)

- **Carpeta oficial única:** Toda operación del proyecto **ARCcode / LlmCode** (realizada por el asistente principal, cualquier sub-agente o cualquier sesión futura) debe ejecutarse exclusivamente dentro de **`D:\Test-repos\LlmCode`**.
- **Rutas relativas obligatorias:** Todo archivo nuevo o editado —código fuente, documentación, planes, diagramas, auditorías, pruebas y resultados de sub-agentes— debe guardarse y leerse dentro de `D:\Test-repos\LlmCode` utilizando **rutas relativas al repositorio** (por ejemplo: `docs/...`, `crates/...`).
- **Prohibición de entregables externos:** Queda **estrictamente prohibido** guardar entregables definitivos fuera de `D:\Test-repos\LlmCode` o depender de carpetas internas/temporales de sesión, directorios de artefactos del entorno de IA o carpetas temporales del usuario.
- **Regla de delegación a sub-agentes:** Todo *brief* o instrucción enviada a sub-agentes o trabajadores en sesiones presentes y futuras debe indicar explícitamente rutas relativas dentro de `D:\Test-repos\LlmCode`.

---

## 1. Identidad, Lenguaje y MSRV Obligatorio

- **Nombre oficial del proyecto:** `ARCcode` (binario CLI/desktop: `arccode`; crates: `arccode-*`).
- **Lenguaje único:** **100% Rust**, con **MSRV `1.91+`** (exigido por `notify = "9.0.0"` y fijado en `rust-toolchain.toml`).
- **Prohibición de saturación:** Cero runtimes JS/Node/Python embebidos, cero Electron/WebView, cero crates de TOML/YAML (toda configuración se serializa en JSON con `"schema_version": 1` vía `serde_json`), cero OpenSSL del sistema (`reqwest` usa `rustls-tls`) y cero dependencias pre-release (`alpha`/`rc`).
- **Sistemas operativos de primera clase:** Windows 10 (1809+) / 11, macOS 13+ (Apple Silicon e Intel) y Linux (X11 y Wayland).

---

## 2. Mapa de los 5 Crates y Regla Estricta de Fronteras

El workspace sigue una arquitectura modular con fronteras unidireccionales estrictas:

1. **`arccode-core`** *(100% Rust puro — CERO dependencias de UI, red, disco o sistema operativo)*
   - Tipos de dominio, Historial Interno Común (`CIR`), máquina de estados de agentes (`Working`, `Blocked`, `Idle`, `Done`, `Error`), reglas de router/combos/circuit-breaker/`effective_tpm_cap`, `CommandRegistry`, mapa/validador de atajos (5 zonas, 3 perfiles), políticas de recorte *Head+Tail* / compactación y esquemas JSON con `schema_version`.
   - **Regla inviolable:** `arccode-core` jamás importa `iced`, `tokio`, `reqwest`, `rusqlite`, `std::fs`, `windows-sys` ni `libc`.
2. **`arccode-runtime`** *(motor de ejecución en proceso único `tokio::sync::mpsc` en MVP–v1.0; preparado para daemon IPC en Post-v1.0)*
   - Orquestación y ejecución de combos, cliente HTTP/SSE (`reqwest` + parser SSE propio), proxy local multi-protocolo (`axum 0.8.9` en `127.0.0.1`), `Secret Redactor`, cliente/servidor MCP (`rmcp 3.15.0` con *Deferred Tool Search*), adaptadores de CLIs externos (`src/cli_adapters/<cli>.rs`), mediador de paralelismo de 6 recursos, PTYs (`portable-pty` + `alacritty_terminal`) y primitivas OS/sandbox aisladas exclusivamente en `src/platform/`.
3. **`arccode-storage`** *(persistencia exclusivamente externa al proyecto del usuario)*
   - SQLite WAL + FTS5 (`rusqlite 0.44.0` con `features = ["bundled"]`), memoria persistente (Global y Por Proyecto), shadow checkpoints / shadow git externo para carpetas sin `.git` (`gix 0.70.0` + `git` CLI para escrituras), registro de puertos (`port_leases`), migradores de `schema_version` con copia `.bak`, retención/limpieza de disco y exportación/importación portátil sin secretos.
4. **`arccode-voice`** *(feature opcional `voice`, carga lazy)*
   - Captura `cpal 0.18.2`, pipeline DSP en Rust puro (mezcla mono, adaptación `44.1→48 kHz`, AGC `f32`, `nnnoiseless 0.5.2` denoise + VAD pre-roll 200 ms / hangover 300 ms, decimador FIR 3:1 `48→16 kHz`, cabecera WAV RIFF 44 bytes en `std`) y ciclo de vida del subproceso `whisper-cli` (descarga bajo demanda verificada con SHA-256; retorno a `0 MB` RAM residual).
5. **`arccode-ui`** *(`iced 0.14.0`, capa visual intercambiable)*
   - Renderizado `wgpu` (DX12/Metal/Vulkan) + fallback software `tiny-skia`, manejo explícito de IME (`Preedit`/`Commit`), temas JSON (`ui`/`ansi`/`syntax`), `pane_grid`, vista limpia, vista multi-agente estilo Herdr, cola de aprobaciones FIFO, paleta de comandos e i18n (ES/EN). Solo envía `CommandInvocation` y consume `UiEvent`.

---

## 3. Lista Cerrada de Dependencias Aprobadas

- La lista mínima exacta de crates y sus versiones estables verificadas reside en [`DECISIONS.md`](DECISIONS.md) (`ADR-003`).
- **Regla estricta:** Está **prohibido** añadir crates nuevos o cambiar versiones mayores/pre-release sin aprobar primero un ADR en `DECISIONS.md`.
- Toda funcionalidad nueva debe integrarse mediante los puntos de extensión previstos (`ProviderAdapter`, `ExternalCliAdapter`, `ThemePack`, `InputTrigger`, `PanelSlot`) y registrarse en `CommandRegistry` como única fuente de verdad.

---

## 4. Reglas de Privacidad, Almacenamiento y Seguridad

1. **Cero contaminación de proyectos del usuario:** ARCcode **nunca** crea ni modifica archivos propios (ni ocultos, ni configuraciones, ni `.db`, ni `.git` extra) dentro de la carpeta del proyecto del usuario. Toda persistencia vive en rutas estándar del SO vía `directories 6.0.0` (`config_dir`, `data_local_dir`, `cache_dir`).
2. **Cero secretos en texto plano:** API keys y tokens MCP se guardan exclusivamente en el llavero nativo del SO mediante `keyring 4.2.0`. Nunca se escriben en `settings.json`, `combos.json`, `arccode-backup.json` ni en `logs/`.
3. **Secret Redactor obligatorio:** Activo desde Fase 1 en `arccode-runtime` para enmascarar cualquier secreto conocido antes de persistir logs o enviar salidas al LLM.
4. **Cero escucha pasiva:** El stream de `cpal` no existe hasta que el usuario activa explícitamente el micrófono; el audio temporal nunca toca la carpeta del proyecto.
5. **Cero contaminación de Skills del usuario:** Ninguna skill instalada entra al contexto del chat de un proyecto ni consume tokens salvo activación explícita en ese proyecto, invocación directa (`/skill <nombre>`) o instalación explícita en el perfil del proyecto.

---

## 5. Regla de Sincronización Documental

- **Obligatorio en todo commit/PR de cierre:** Todo commit o Pull Request que cierre un hito, tarea de fase o cambio de métrica **debe actualizar `STATUS.md` en el mismo cambio** para evitar desfases entre `git log` y el tablero de estado.
- Ningún documento en `docs/phases/` puede marcarse como completado si falta alguna comprobación práctica (DoD) en Windows, macOS y Linux.

---

## 6. Checks Obligatorios en CI

Todo cambio en ramas o PR hacia `main` debe superar las siguientes comprobaciones:

```bash
# 1. Verificación de compilación y pruebas en Windows, macOS y Linux
cargo check --workspace --all-targets
cargo test --workspace

# 2. Linting estricto sin warnings pendientes
cargo clippy --workspace --all-targets -- -D warnings

# 3. Frontera estricta de arccode-core (0 dependencias de UI, runtime, I/O o SO)
cargo tree -e normal -p arccode-core

# 4. Validación de MSRV 1.91+ (fijado en rust-toolchain.toml) y lista cerrada de crates vs DECISIONS.md
cargo metadata --format-version 1 --locked

# 5. Test unitario de cero colisiones de la Tabla Maestra de Atajos (5 zonas, 3 perfiles, SOs y AltGr)
cargo test -p arccode-core keymap_no_collisions
```

---

## 7. Estrategia Git y Protocolo de Diagnóstico Rápido

### 7.1 Ramas, Commits y Etiquetas
- **Rama principal:** `main` siempre compilable y verde.
- **Ramas de trabajo:** ramas cortas por unidad lógica (`feat/f1-cir-router`, `fix/f2a-conpty-ime`, `docs/adr-proxy-axum`).
- **Commits atómicos (Conventional Commits con ámbito de crate):**
  - Formato: `<tipo>(<crate>): <resumen imperativo>` (ej. `feat(runtime): add axum multi-protocol localhost proxy`, `fix(ui): suppress key auto-repeat on F6 push-to-talk`).
  - Trailers opcionales recomendados: `Phase: F2a`, `Checks: win+linux+macos`.
- **Etiquetas por cierre de fase:**
  - `v0.0.0-foundation` (Fase 0)
  - `v0.1.0-mvp` (Fase 1)
  - `v0.2a.0-sandbox-pty` (Fase 2a)
  - `v0.2b.0-multiagent` (Fase 2b)
  - `v0.3.0-mcp-voice` (Fase 3)
  - `v0.4.0-custom` (Fase 4)
  - `v1.0.0` (Fase 5)

### 7.2 Protocolo de Diagnóstico Rápido (Paso 0 + 4 Pasos)
Ante cualquier error, bug o regresión, todo agente o desarrollador debe seguir exactamente este orden:

1. **Paso 0 — Correlación de build y logs:** Revisar los logs redactados en `cache_dir/logs/` y el hash de commit embebido en el binario (`git rev-parse --short HEAD` visible en *Acerca de* / `arccode --version`) para confirmar exactamente qué compilación falló.
2. **Paso 1 — Revisar primero el historial Git:** Ejecutar `git log --oneline -n 15`, `git show <commit>` o `git bisect` (viable gracias a commits atómicos compilables) para aislar el cambio exacto que introdujo el fallo.
3. **Paso 2 — Contrastar con [`STATUS.md`](STATUS.md):** Confirmar si corresponde a un bloqueo conocido, una métrica degradada o una regresión en una fase ya cerrada.
4. **Paso 3 — Contrastar con [`DECISIONS.md`](DECISIONS.md):** Verificar que la solución propuesta respeta los ADRs vigentes (lista cerrada de crates, fronteras de `arccode-core`, seguridad del sandbox y política de atajos).
5. **Paso 4 — Contrastar con [`docs/phases/phase-X.md`](docs/phases/phase-0.md):** Identificar qué criterio DoD se incumplió y añadir una prueba de regresión antes de cerrar la corrección.
