# Investigación Factual: Ecosistema Gentle (`gentle-shell`, `gentle-shell-gpui`, `gentle-ai`, `Gentleman-Skills`)

> **Fecha de verificación:** Diciembre de 2026  
> **Repositorios verificados:**
> - [`Gentleman-Programming/gentle-shell`](https://github.com/Gentleman-Programming/gentle-shell) (TypeScript, ~3,450 ★, paquete `gentle-pi` `v5.3.0`)
> - [`Gentleman-Programming/gentle-shell-gpui`](https://github.com/Gentleman-Programming/gentle-shell-gpui) (Rust Edition 2024, ~701 ★, `v0.1.36`) — *Nota: no existe un repositorio público separado llamado `gentle-ui`; el término refiere a esta app desktop.*
> - `gentle-ai` y `Gentleman-Skills`  
> **Licencia:** **MIT** *(marcas Gentle AI™, Gentle Shell™, gentle-pi™ y Engram™ reservadas)*

---

## 1. Flujo de Trabajo `ODD -> SDD`, Skills y Clarificación

- **Escalamiento `ODD -> SDD`:**
  - **ODD (*Organic-Driven Development*):** cambios claros y acotados se ejecutan directamente sin pasos burocráticos intermedios.
  - **SDD (*Spec-Driven Development*, en `gentle-ai`):** escalado bajo demanda para tareas complejas mediante fases discretas: `sdd-init` -> `sdd-explore` -> `sdd-propose` / `sdd-spec` -> `sdd-design` -> `sdd-tasks` -> `sdd-apply` -> `sdd-verify` (con evidencia de tests) -> `sdd-archive`.
- **Skills bajo demanda (*Zero-Bloat*):** carga archivos `SKILL.md` estrictamente bajo demanda y acotados por presupuesto de tokens, evitando inyección automática en proyectos ajenos.
- **`/grill-me` y `ask_user_question`:** entrevista interactiva previa a la ejecución (una pregunta a la vez con opción recomendada, inspeccionando antes el código para evitar preguntas redundantes). El comando `/grill-me` también está presente de forma nativa en Google Antigravity (`agy`).
- **Congelación de perfil por sesión (`lib/session-profile-freeze.ts`):** congela modelo, flujo y permisos heredados al iniciar cada sesión para que modificaciones globales posteriores no alteren sesiones en curso.
- **Perfiles visuales (`lib/visual-profiles.ts`):** esquema `gentle-pi.visual-profiles/v1` (límite de 64 perfiles / 256 KB) para validar tema, animaciones y banner.

---

## 2. Arquitectura de `gentle-shell-gpui` (Rust + GPUI)

Workspace de 4 crates en Rust Edition 2024 sobre **GPUI** (framework GPU de Zed) para macOS, Windows y Linux:

1. **`crates/core/` (`gentle-core`):** lógica pura, parsers, reglas, `list_nav`, `keymap`, estimaciones de scroll y `vim_keys` opt-in. Cero dependencias de GPUI, I/O o APIs del sistema operativo.
2. **`crates/pi-rpc/`:** comunicación IPC por **JSONL** (`gentle-shell --mode rpc`, `GENTLE_SHELL_INTERACTIVE_HOST=1`), lanzando cada pestaña de agente como un proceso aislado (con Job Objects en Windows).
3. **`crates/server/` (`gentle-shell-server`):** daemon headless para sesiones persistentes y acceso remoto (SSH / TLS 1.3 + Web Push).
4. **`crates/app/` (`gentle-shell-gpui`):** interfaz desktop dividida en `features/<name>/` (`mod.rs`), `shared/ui.rs` y `platform/` por sistema operativo.

---

## 3. Estética, Superficies Interactivas y Trade-offs Observados

- **Estética *Zero-Chrome* (`docs/design-system.md`):** separación tonal jerárquica (`panel -> surface -> well`) y bordes *hairline* de `1 px` (14% blanco en oscuro; acento `petal` al 45% solo en el panel enfocado), sin sombras ni ruido decorativo.
- **Sistema de temas JSON y auto-contraste *Ink Nudge*:** lee `themes/*.json` (`Gentle.json`, `Gentleman-Cute.json`, `Gentleman-Sexy.json`), ajusta luminancia automáticamente (`INK_COVERAGE = 0.92`) para garantizar contraste **WCAG AA** (`4.5:1` texto, `3:1` UI), soporta `OLED Black` (`#000000`) y `solid: true`, y ejecuta tests de regresión (`design-tokens.svg`).
- **Densidad y pestañas *Lazy*:** modos *Comfort*, *Compact* y *Split/Tiling* (divisor `6 px` + handle `2×40 px`), además de pestañas inactivas representadas como `TabState::Unbuilt` hasta que el usuario las activa.
- **Generative UI (`crates/app/src/features/genui/`):** extensión `gentle-ui.ts` renderiza dentro del chat o panel lateral diagramas, tablas, formularios, checklists, kanban, gráficos y revisión de cambios por hunk persistiendo estado en el transcript (event-sourcing).
- **Supervisión multi-agente:** inspector *Agents in Plain Sight* (`⌘⇧A` con modelo, tokens, costo y permisos), `gentle-agents.ts` / `agents_dock/` y cola de permisos (`Normal`, `Auto`, `YOLO`, `Super YOLO`).
- **PTY y extras:** PTY nativo (`rio-vt`), CLI `gsd`, navegador embebido (`gentle-browser` vía `wry`), canvas de diseño (`gentle-design`), visor de emuladores (`devices/`).
- **Limitaciones / trade-offs verificados:**
  - Lanzar un subproceso Node.js (`gentle-shell --mode rpc`) por cada pestaña multiplica el consumo de RAM.
  - Embeber `wry` acopla WebView2/WebKitGTK y `gtk 0.18` en Linux, además de componentes opcionales pesados como reproductor de música Python (~150 MB).
  - La madurez de GPUI en Windows va históricamente por detrás de macOS y Linux, y mantener Generative UI personalizada en GPUI sin HTML/CSS añade complejidad de renderizado.
