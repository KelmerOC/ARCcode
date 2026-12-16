# Investigación Técnica Fase 1: Proyectos de Referencia, Stack Desktop sobre Rust y Sistema de Personalización / Keybindings

> **Fecha de verificación:** 2026-12-15  
> **Alcance:** Solo investigación (sin escritura de código de aplicación). Datos y versiones verificadas mediante búsqueda web en registros vigentes (crates.io, npm, GitHub, documentación oficial).

---

## 1. Proyectos de Referencia y Verificación de Nombres

### 1.1 Tabla de verificación de nombres reales

| Nombre consultado | Nombre / Repositorio real verificado (2026) | Estado y Notas |
| :--- | :--- | :--- |
| **OpenCode** | **`anomalyco/opencode`** (antes **`sst/opencode`**) | Activo, open-source (**MIT**). Agente de coding CLI/TUI + app desktop. |
| **Gentle Shell** | **`Gentleman-Programming/gentle-shell`** (ecosistema Gentleman Programming / Alan Buscaglia) | Activo, open-source (**MIT**). Harness/orquestador Pi-native para agentes de coding bajo filosofía *Organic Driven Development (ODD)*. |
| **Gentle UI (desktop)** | **`Gentleman-Programming/gentle-shell-gpui`** (*Gentle Shell Desktop*) | **Variante de nombre:** No existe un repositorio separado llamado públicamente `gentle-ui`; el término refiere a la interfaz desktop nativa de Gentle Shell (`gentle-shell-gpui`), construida en **Rust + GPUI**. |
| **hrder / hrderm** | **`ogulcancelik/herdr`** / **`herdrdev/herdr`** (`herdr.dev`) | **Corrección ortográfica:** El nombre real es **Herdr** (frecuentemente mal escrito como `hrder` o `hrderm`). Clientes/forks comunitarios: `kcosr/herdr-web`, `motionharvest/herdr`. Licencia **Apache 2.0**. |
| **Agy / Antigravity** | **Google Antigravity** (`agy` CLI / Antigravity IDE) | Activo. Comandos nativos verificados: **`/swarm`**, **`/grill-me`**, **`/plan`**, entre otros. |

---

### 1.2 Análisis técnico de cada proyecto de referencia

#### A. OpenCode (`anomalyco/opencode`, ex `sst/opencode`)
- **Lenguajes y UI:** Backend/componentes nativos en **Rust** (y ecosistema inicial en Go) + CLI/Frontend en **TypeScript** (Bun/Node) con **SolidJS** (`@opencode/ui`).
- **Evolución Desktop:** Comenzó usando **Tauri v2** (`src-tauri/` + SolidJS lanzando `opencode serve` como sidecar), pero **migró su cliente desktop principal a Electron** debido a inconsistencias de renderizado y rendimiento entre WebKitGTK/WebKit y WebView2 frente a Chromium. Existen clientes alternativos experimentales en Rust (`opencode-rune`).
- **Arquitectura:** TUI + servidor local (`opencode serve`) agnóstico a proveedor (>70 proveedores cloud y locales), integración automática con servidores **LSP**, modos separados `build` (acceso completo) y `plan` (solo lectura).
- **Licencia:** **MIT**.
- **Fortalezas:** Amplio soporte de proveedores, integración LSP nativa, separación clara plan/build.
- **Debilidades:** La app desktop en Electron hereda el consumo de RAM/disco de Chromium; la fragmentación entre TUI, SolidJS y Electron añade complejidad multi-lenguaje.

#### B. Gentle Shell / Gentle UI Desktop (`Gentleman-Programming/gentle-shell-gpui`)
- **Lenguajes y UI:** **100% Rust + GPUI** (framework GPU de Zed) para macOS, Windows y Linux.
- **Arquitectura modular por crates (patrón clave):**
  - `crates/core/src/` (`gentle-core`): Lógica pura, parsers, reglas y formateo. **Regla estricta:** cero dependencias de GPUI, I/O o APIs del SO.
  - `crates/app/src/features/<name>/`: Módulos por pantalla/feature (`mod.rs`).
  - `crates/app/src/shared/` (`ui.rs`): Design tokens, tipografía y componentes atómicos reutilizables.
  - `crates/pi-rpc/src/`: Comunicación IPC por **JSONL** (`gentle-shell --mode rpc`) donde cada pestaña de agente corre como proceso aislado.
  - `crates/server/src/` (`gentle-shell-server`): Daemon headless para sesiones persistentes/remotas (SSH).
  - `crates/app/src/platform/`: Adaptadores específicos por SO.
- **Licencia:** **MIT**.
- **Fortalezas:** Estética *Zero-Chrome* (bordes mínimos de 1px, separación por contraste de superficie), perfiles de densidad (*Comfort*, *Compact*, *Split/Tiling*), **Generative UI** (renderizado de planes, diffs hunk-por-hunk, diagramas, tablas), inspector *Agents in Plain Sight* (`⌘⇧A` con modelo, tokens, costo y permisos), memoria persistente (*Engram*), y personalización visual/auditiva profunda.
- **Debilidades:** Dependencia de GPUI (madurez desigual en Windows frente a macOS/Linux) y complejidad de mantener Generative UI personalizada en GPUI sin HTML/CSS.

#### C. Herdr (`ogulcancelik/herdr` / `herdrdev/herdr`)
- **Lenguajes y UI:** **Rust** puro (binario ligero TUI + daemon; sin Electron). Clientes web opcionales vía WebSocket (`kcosr/herdr-web`).
- **Arquitectura:**
  - **Separación Daemon/Cliente:** Servidor local headless que mantiene PTYs reales (`PTY-backed panes`) vivos ante desconexiones/SSH, y clientes TUI ligeros que se adjuntan.
  - **Estados nativos de agente:** A diferencia de `tmux` (que trata panes como texto ciego), Herdr detecta patrones de salida / protocolos OSC y clasifica cada pane en **Working**, **Blocked** (esperando permiso o input humano) o **Idle/Done**.
  - **Roll-up jerárquico:** El estado de un pane bloqueado escala visualmente hacia su pestaña y workspace en el sidebar ("sala de control").
  - **Socket API & CLI:** Permite a un agente lanzar panes hermanos, pasar contexto y esperar finalización de pares.
- **Licencia:** **Apache 2.0**.
- **Fortalezas:** Cero abstracción sobre CLIs (PTY real), detección explícita de estado *Blocked* para intervención humana, persistencia de sesión.
- **Debilidades:** Al ser TUI-first, carece de superficies ricas (diffs visuales complejos, previews, formularios interactivos) salvo usando clientes web externos.

#### D. Google Antigravity (`agy` CLI / IDE)
- **Comandos clave verificados:**
  - **`/grill-me`:** Entrevista interactiva previa a la ejecución. Inspecciona primero el codebase para evitar preguntas redundantes, formula **una pregunta a la vez** y propone una **respuesta recomendada** para acelerar la alineación de requisitos antes de tocar código. Suele encadenarse con `/plan`.
  - **`/swarm`:** Orquestación multi-agente paralela sobre un tablero de mensajes compartido (*message board*). Despliega un **Coordinator**, **Workers nombrados** (en slices independientes o workspaces aislados) y un **Verifier** que ejecuta pruebas/checks. Permite fijar distintos modelos por rol y dirigir agentes con `@mención`.

---

### 1.3 Patrones concretos a adoptar (Molde Gentle UI + Vista Multi-Agente Herdr)

1. **Separación estricta de crates (`gentle-core`):** Núcleo de dominio en Rust puro (estado de agentes, parser de uso/cuotas, router, reglas de layout/keybindings) 100% desacoplado de la UI y del SO, facilitando tests unitarios rápidos y portabilidad entre TUI/Desktop/Headless.
2. **Daemon/RPC desacoplado (`pi-rpc` + `herdr server`):** Los agentes y sus PTYs viven en un proceso/daemon gestionado por el núcleo Rust, comunicándose con la UI por eventos estructurados (JSONL/IPC). Si la UI se cierra o reinicia, los agentes no mueren.
3. **Estética Zero-Chrome y densidad configurable (Gentle UI):** Eliminar líneas decorativas innecesarias; usar superficies tonales, bordes de 1px y modos *Comfort / Compact / Split*.
4. **Máquina de estados y Roll-up visual estilo Herdr:** Cada agente/pane reporta estado explícito (`Working`, `Blocked`, `Idle/Done`, `Error`). Si un agente queda `Blocked` (esperando aprobación de tool o input), el indicador sube hasta el tab y el sidebar para que el usuario actúe al instante sin revisar scrollbacks.
5. **Flujos `/grill-me` + `/swarm` integrados en UI:** Botón/comando rápido para entrevista de requisitos antes de lanzar tareas complejas, y vista de tablero/grafo ligero para enjambres paralelos con asignación de modelo por rol y `@mención` directa.

---

## 2. Stack de Interfaz de Escritorio sobre Núcleo en Rust

### 2.1 Versiones estables verificadas (crates.io / npm — Dic 2026)

- **Rust GUI Frameworks:**
  - `tauri`: **`2.13.0`** (runtime `2.13.1`)
  - `iced`: **`0.14.0`**
  - `slint`: **`1.19.0`** (runtime `1.19.1`)
  - `eframe` (`egui`): **`0.38.0`** (con `egui_dock`: **`0.23.0`**)
  - `dioxus`: **`0.7.10`** (`0.8.0-alpha` en pruebas)
  - `gpui`: **`0.3.0`** (crate oficial standalone de Zed Industries)
- **Terminal / PTY en Rust:**
  - `portable-pty`: **`0.9.0`**
  - `alacritty_terminal`: **`0.26.0`**
  - `vte`: **`0.15.0`**
- **Frontend Web ligero (para Tauri v2):**
  - `@tauri-apps/api`: **`2.13.0`**
  - `solid-js`: **`2.0.0`** (`@solidjs/web` `2.0.4`)
  - `preact`: **`11.3.0`**
  - `svelte`: **`5.61.0`**
  - `@xterm/xterm`: **`6.0.0`**

---

### 2.2 Comparativa técnica multi-criterio

| Criterio | **GPUI (`0.3.0`)** (100% Rust) | **Iced (`0.14.0`)** (100% Rust) | **egui / eframe (`0.38.0`)** (100% Rust) | **Slint (`1.19.0`)** (Rust + `.slint`) | **Dioxus Desktop (`0.7.10`)** (Rust + WebView) | **Tauri (`2.13.0`) + Solid/Preact/Vanilla TS** |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **Lenguajes / Deps** | 1 lenguaje (Rust). Sin Node/npm. | 1 lenguaje (Rust). Sin Node/npm. | 1 lenguaje (Rust). Sin Node/npm. | Rust + DSL `.slint`. | Rust (`rsx!`), usa WebView del SO. | Rust + TS/CSS + toolchain Node/Bun. |
| **RAM en reposo** | ~40 – 80+ MB | ~20 – 40 MB | ~15 – 30 MB | ~25 – 45 MB | ~30 – 70 MB | ~30 – 60 MB (escala con WebView2: 60–150 MB activo) |
| **RAM proyecto activo** | Muy baja/estable (sin GC JS) | Muy baja/estable | Muy baja/estable | Muy baja/estable | Media (DOM + WebView) | Media-Alta (DOM + `@xterm/xterm` + WebView2) |
| **Tamaño binario** | ~15 – 35 MB | ~8 – 20 MB | ~5 – 15 MB | ~10 – 25 MB | ~15 – 30 MB | ~10 – 20 MB (usa WebView del SO) |
| **Temas / Apariencias** | Muy bueno (design tokens en Rust, estilo Zed/Gentle) | Bueno (paletas/estilos propios, menos flexible que CSS) | Básico (requiere trabajo extra para estética moderna) | Bueno (`.slint` styling, aunque dual-license GPLv3/Comercial) | Excelente (CSS completo) | **Excelente** (CSS Variables / tokens intercambiables en caliente) |
| **Docking / Splits** | Nativo estilo Zed (`PaneGroup`) | Nativo con `pane_grid` | Excelente con `egui_dock` `0.23.0` | Manual / custom | CSS Grid / librerías web | Excelente (`dockview-core` o árbol binario TS en ~200 líneas) |
| **Terminal PTY embebida** | Nativo (`alacritty_terminal` + `portable-pty`) | Manual sobre canvas/shader + `alacritty_terminal` | Posible con `alacritty_terminal` / crates comunidad | Posible vía buffer/canvas custom | Vía JS (`xterm.js`) o canvas | **Madura** (`@xterm/xterm` `6.0.0` + `portable-pty` vía IPC/WS) |
| **Estabilidad Win / macOS / Linux** | macOS/Linux maduros; **Windows en maduración** | **Muy alta** en los 3 (`wgpu`: DX12/Metal/Vulkan) | **Muy alta** en los 3 | **Muy alta** en los 3 | Buena (depende de WebView SO) | Buena, pero **WebView2 vs WebKitGTK** tiene diferencias CSS/fuentes (razón por la que OpenCode migró a Electron) |

---

### 2.3 Recomendación de Stack

La elección depende de qué restricción pese más en el proyecto:

1. **Recomendación principal (Máxima simplicidad, estabilidad cross-platform y 1 solo lenguaje): `Iced 0.14.0` (100% Rust)**
   - **Por qué:** Compila a un binario único (~8–20 MB), consume ~20–40 MB de RAM sin GC ni WebView2/WebKitGTK, tiene **paridad sólida en Windows, macOS y Linux** vía `wgpu`, arquitectura Elm limpia y widget `pane_grid` integrado para splits reacomodables.
   - **Trade-off:** Requiere construir o adaptar un widget de terminal sobre `alacritty_terminal` `0.26.0` + `portable-pty` `0.9.0`, y sus temas son menos dinámicos que CSS.

2. **Alternativa si se adopta el molde exacto de `gentle-shell-gpui` y prioridad en terminal/código denso: `GPUI 0.3.0` (100% Rust)**
   - **Por qué:** Renderizado GPU a 120fps, tipografía superior y arquitectura probada en Zed y Gentle Shell Desktop.
   - **Trade-off:** Hay que validar tempranamente la estabilidad en **Windows** (DX12/DirectWrite), donde GPUI históricamente va detrás de macOS y Linux.

3. **Alternativa si se prioriza velocidad de UI, temas CSS intercambiables y Generative UI rica: `Tauri 2.13.0` + `Preact 11.3.0` (o `SolidJS 2.0.0`) + `@xterm/xterm 6.0.0`**
   - **Por qué:** Iteración visual rapidísima, temas por CSS Variables en tiempo real, docking trivial y `@xterm/xterm` listo para producción.
   - **Trade-off:** Introduce Node/TS en el build, mayor RAM activa por WebView2 en Windows (~80–150 MB) y posibles divergencias visuales en Linux (WebKitGTK).

---

## 3. Personalización, Apariencias y Control por Teclado (Tema 8)

### 3.1 Sistemas de temas y apariencias
- **Zed / Gentle UI:** Archivo JSON estructurado separado en **superficie UI** (`colors` / design tokens: `surface`, `elevated_surface`, `border`, `text.muted`) y **sintaxis** (`syntax` vía Tree-sitter + `semantic_tokens` de LSP). Permite cambiar apariencia completa sin recompilar y soporta modos de densidad (*Comfort / Compact*).
- **VS Code:** `tokenColors` (TextMate) + `semanticTokenColors` + `workbench.colorCustomizations`. Muy expresivo pero verboso.
- **Ghostty:** Archivos planos `key = value` en `~/.config/ghostty/themes/` (`background`, `foreground`, `palette = 0..15`). Minimalista y fácil de validar.
- **WezTerm:** Configuración programática en **Lua** (`wezterm.lua`) con tablas `config.colors`. Potente pero requiere runtime Lua.
- **Patrón recomendado para LlmCode:** Un único archivo **TOML o JSON de tema** dividido en 3 bloques: `ui` (superficies, bordes 1px, estados de agente `working`/`blocked`/`idle`/`error`), `ansi` (paleta 0–15 para terminal PTY) y `syntax` (tokens básicos), más un selector de densidad (`compact` | `comfort`).

### 3.2 Layout de paneles y Paleta de Comandos
- **Modelo de layout:** Árbol binario recursivo de splits (`Split { direction, ratio, left, right }` | `Leaf { tabs, active_tab }`) serializable a JSON/TOML por workspace. Así lo implementan Zed (`PaneGroup`), WezTerm, Gentle UI y `dockview`.
- **Paleta de Comandos:** Activada por **`Ctrl+Shift+P`** (Windows/Linux) / **`Cmd+Shift+P`** (macOS) como estándar transversal (Zed, Ghostty, WezTerm, VS Code), con fallback opcional a `Leader + Space` (Gentle UI usa `⌃Space` y `⌘K`). Debe indexar acciones con su contexto actual, mostrar el atajo asignado y permitir **descubribilidad cero-fricción** sin memorizar decenas de teclas.

### 3.3 Keybindings por contexto/zona sin colisiones (F1–F12, SO, Laptops, PTY)

El principal punto de fallo en apps con terminal integrada es el secuestro de teclas (*key stealing*). La solución estándar usada por Zed, VS Code, Ghostty y Helix combina **4 reglas de diseño**:

1. **Árbol de resolución por contexto (`when` / `context`):**
   - Cada keybinding declara su ámbito: `Global`, `Workspace`, `Editor`, `AgentPanel`, `Terminal` (PTY activo), `Modal`.
   - Orden de precedencia: `Modal` > `Zona enfocada` (`Terminal` o `Editor`) > `Workspace` > `Global`.

2. **Frontera estricta de Pass-Through para PTY / CLIs integrados:**
   - **Regla de oro (modelo VS Code `commandsToSkipShell` / Ghostty `ignore` & `text:`):** Cuando el foco está en un panel `Terminal` (ejecutando bash/zsh, Helix, Lazygit, Claude Code, etc.), **todas las teclas sin triple-modificador y todas las teclas simples (`:`, `?`, `j/k`, `Ctrl+C`, `Ctrl+Z`, `Ctrl+D`, `Ctrl+R`) pasan directo al PTY**.
   - Solo una lista explícita y configurable (*allowlist* tipo `commandsToSkipShell`) se intercepta en la app host (ej. `Ctrl+Shift+P` Paleta, `Ctrl+Shift+T` nuevo tab, cambio de panel).
   - **Evitar `F1`–`F4` como atajos globales:** Apps TUI (htop, mc, Lazygit, Vim) dependen de `F1–F4`, y en macOS/laptops requieren `Fn + F1..F12` si están mapeadas a brillo/volumen/Mission Control. Reservar `F1–F12` solo como opcionales del usuario o dentro de contextos no-terminal.

3. **Evitar atajos reservados del Sistema Operativo:**
   - **Windows:** Evitar `Win+*`, `Alt+Tab`, `Alt+F4`, `Ctrl+Alt+Del`, `Ctrl+Shift+Esc`. Cuidado con `AltGr` en teclados ES/LATAM (`Ctrl+Alt` equivale a `AltGr`, nunca usar `Ctrl+Alt+<letra>` como atajo obligatorio en layouts internacionales).
   - **macOS:** Evitar `Cmd+Q`, `Cmd+H`, `Cmd+M`, `Cmd+Tab`, `Cmd+Space`, `Ctrl+Up/Down`. Usar `Cmd` como modificador primario de app (`Cmd+Shift+P`, `Cmd+K`) dejando `Ctrl` libre para señales/readline de terminal (`Ctrl+C`, `Ctrl+A`, `Ctrl+E`).
   - **Linux (GNOME/KDE/Wayland):** Evitar `Super+*`, `Ctrl+Alt+L`, y tener presente que IBus/Fcitx en algunas distros intercepta `Ctrl+Shift+U` o `Ctrl+Shift+E`.

4. **Patrón Leader Key para navegación multi-panel sin choques:**
   - Adoptar el patrón de **Gentle UI / WezTerm / Helix**: una tecla líder dedicada (ej. `Ctrl+Space` o `Alt+Space` configurable) seguida de teclas simples (`h/j/k/l` para mover foco entre paneles, `s/v` para split, `z` para zoom). Esto elimina por completo las colisiones con atajos de edición (`Ctrl+C/V/F/S`) y con CLIs dentro del PTY.

---

## 4. Fuentes principales consultadas
- OpenCode (`anomalyco/opencode`): GitHub, DeepWiki (`packages/desktop` Tauri -> Electron, SolidJS).
- Gentle Shell / Gentle UI (`Gentleman-Programming/gentle-shell-gpui`): GitHub, `gentlemanprogramming.com` (arquitectura de crates `gentle-core`, `pi-rpc`, Zero-Chrome, Generative UI).
- Herdr (`ogulcancelik/herdr`, `herdr.dev`): GitHub, GitDiagram, documentación de arquitectura server/client y estados *Working / Blocked / Idle*.
- Google Antigravity (`agy`): `antigravity.google` (documentación de `/grill-me`, `/plan`, `/swarm`).
- Registros de versiones: `crates.io` (`tauri` 2.13.0, `iced` 0.14.0, `slint` 1.19.0, `eframe` 0.38.0, `dioxus` 0.7.10, `gpui` 0.3.0, `portable-pty` 0.9.0, `alacritty_terminal` 0.26.0, `vte` 0.15.0, `egui_dock` 0.23.0) y `npmjs.com` (`@tauri-apps/api` 2.13.0, `solid-js` 2.0.0, `preact` 11.3.0, `svelte` 5.61.0, `@xterm/xterm` 6.0.0).
- Guías de diseño de temas y keybindings: Zed (`zed.dev`), Ghostty (`ghostty.org`), WezTerm (`wezterm.org`), Helix (`helix-editor.com`), VS Code (`commandsToSkipShell` / `when` clauses).
