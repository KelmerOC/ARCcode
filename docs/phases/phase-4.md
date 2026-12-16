# Fase 4: Personalización Total, Teclado Avanzado y Portabilidad (`v0.4.0-custom`)

> **Dependencias previas:** [Fase 3 (`v0.3.0-mcp-voice`)](phase-3.md)  
> **Documento rector:** [`../plan_maestro_arccode.md`](../plan_maestro_arccode.md)  
> **Etiqueta Git de cierre:** `v0.4.0-custom`

---

## 1. Objetivo
Completar la personalización visual y de flujo de trabajo: editor interactivo y 3 perfiles completos de atajos con detector de colisiones SO/`AltGr`/`Fn`/IME, sistema extensible de temas JSON, layouts `pane_grid` persistidos, asistente de primer inicio, backup portátil sin secretos y limpieza automática de disco.

---

## 2. Alcance Completo
- **Control total por teclado (`F1`–`F12`, controles habituales y 3 perfiles):**
  - **Perfil 1: `Estándar Editor` (default)**, **Perfil 2: `Directo F1–F12`** (con supresión de *auto-repeat* en `F6` PTT y aviso de `Fn` en laptops), **Perfil 3: `Personalizado`** (edición tecla por tecla + *"Restablecer perfil"* + guía rápida `F1`/`Mod+Shift+H`).
  - **Validador en vivo de colisiones:** Bloquea duplicados en la misma zona o con `Global`; alerta en rojo sobre atajos reservados (`Alt+F4`, `Ctrl+Shift+Esc`, `Ctrl+Alt+Del`, `Win+*`, `Alt+Shift`, `Cmd+Q/H/M/Tab/Space/Backtick`, `Ctrl+Space`, `Ctrl+Alt+F1..F7`, `Ctrl+Alt+L`); prohíbe `Ctrl+Alt+<letra>` (`AltGr` ES/LATAM); advierte sobre `Ctrl+Shift+U/E` y `Ctrl+.` (IBus/GNOME), `F10`, `F11` y tecla `Fn`.
- **Apariencias, *Ink Nudge* WCAG AA, Generative UI nativa y `pane_grid`:**
  - Temas JSON (`themes/<id>.json`, `schema_version: 1`) con bloques `ui`, `ansi` 0–15 y `syntax`, `OLED Black` (`#000000` / `solid`), **validador y auto-contraste *Ink Nudge* WCAG AA (`4.5:1` texto / `3:1` UI)** con prueba de regresión visual, tamaño de letra (11–20 px), densidad (`Compacta` / `Amplia-Comfort`), duplicación, edición, exportación e importación en caliente sin recompilar.
  - Refinamiento de superficies **Generative UI nativas en `iced`** (tablas, checklists, formularios, revisión por hunks) sin añadir WebView.
  - Persistencia de distribución de paneles `iced::widget::pane_grid` por workspace conservando pestañas inactivas como **`TabState::Unbuilt`**.
- **Asistente de Primer Inicio (< 60 s, saltable):**
  - Escaneo automático de `git`, Ollama local, CLIs instalados y micrófonos; elección inicial de idioma (ES/EN), tema, modo (Limpio/Completo), preset de consumo y perfil de atajos; conexión de 1 proveedor Tier 1 o CLI detectado.
- **Portabilidad y limpieza de disco:**
  - Exportación/importación `arccode-backup.json` (`schema_version: 1`) de combos, favoritos, perfiles de atajos, temas propios, MCPs y manifiesto de skills (**excluyendo siempre API keys/tokens** y mostrando checklist de claves a reintroducir en `keyring`).
  - Política automática de retención (default `2 GB`, purga de worktrees cerrados, rotación de logs > 7 días, últimos 20 checkpoints por proyecto, desglose visual y botón de limpieza manual).

---

## 3. Tabla Maestra de Atajos a Validar (CERO Colisiones)

- **`Mod`** = `Ctrl` en Windows/Linux, `Cmd` en macOS.
- **Prohibidos globalmente:** `Alt+F4`, `Ctrl+Shift+Esc`, `Ctrl+Alt+Del`, `Win+*`, `Alt+Shift`, `Cmd+Q`, `Cmd+H`, `Cmd+M`, `Cmd+Tab`, `Cmd+Space`, ``Cmd+` ``, `Ctrl+Space`, `Ctrl+Alt+F1..F7`, `Ctrl+Alt+L`, `Ctrl+Alt+<letra>` (`AltGr`), `Ctrl+Shift+U`, `Ctrl+Shift+E`.

### A. Zona `Global`
| `CommandId` | Acción | Perfil 1: Estándar Editor | Perfil 2: Directo `F1`–`F12` | Diferencias SO / Notas |
| :--- | :--- | :--- | :--- | :--- |
| `help.shortcuts` | Guía rápida de atajos | `F1` / `Mod+Shift+H` | `F1` / `Mod+Shift+H` | Evita `Mod+/` (ES/LATAM) y `Cmd+H`. |
| `command.palette` | Paleta de Comandos | `Mod+Shift+P` | `F2` / `Mod+Shift+P` | En allowlist de terminal. |
| `model.picker` | Selector Modelo / Combo / Orquestador | `Mod+K` | `F3` / `Mod+K` | Libre `Ctrl+K` en PTY. |
| `skills.open` | Abrir gestor/selector de Skills | `Mod+Shift+K` | `F4` / `Mod+Shift+K` | Equivalente a `/skill`. |
| `voice.toggle` | Activar / pausar micrófono | `Mod+Shift+M` | `F5` / `Mod+Shift+M` | Evita `Cmd+M`. |
| `voice.ptt` | Pulsar para hablar (mantener) | `Mod+Shift+Space` | `F6` (mantener) | Evita `Alt+Shift` (Win) y `Cmd+Space`; sin auto-repeat. |
| `view.toggle_multiagent` | Vista Limpia ↔ Vista Multi-Agente | `Mod+Shift+A` | `F7` / `Mod+Shift+A` | Estilo Gentle/Herdr. |
| `approvals.focus` | Abrir / enfocar Cola de Aprobaciones | `Mod+Shift+J` | `F8` / `Mod+Shift+J` | Prioriza aprobaciones pendientes. |
| `diffs.toggle` | Mostrar / ocultar Diffs por agente | `Mod+Shift+D` | `F9` / `Mod+Shift+D` | Revisión y reversión selectiva. |
| *(reservada aviso)* | Tecla `F10` | *(Sin asignar)* | *(Sin asignar)* | Menú clásico Win/Linux (asignable en Custom). |
| `window.fullscreen` | Pantalla completa | `F11` (Win/Lin) / `Ctrl+Cmd+F` (macOS) | Igual | Convención nativa por SO. |
| `ui.toggle_density_mode` | Modo Limpio ↔ Modo Completo | `Mod+Shift+L` | `F12` / `Mod+Shift+L` | Evita `Ctrl+Alt+L`. |
| `sidebar.toggle` | Mostrar / ocultar panel lateral | `Mod+B` | `Mod+B` | Estándar de editores. |
| `project.switcher` | Buscador rápido de Proyectos | `Mod+P` | `Mod+P` | Sin choque con `Mod+Shift+P`. |
| `project.select_1..9` | Saltar a Proyecto 1..9 | `Mod+1` .. `Mod+9` | `Mod+1` .. `Mod+9` | Con indicador de estado. |
| `thread.new` | Nuevo hilo / tarea | `Mod+N` | `Mod+N` | Estándar de escritorio. |
| `thread.close` | Cerrar / archivar hilo actual | `Mod+W` | `Mod+W` | No cierra la ventana de la app. |
| `thread.next` / `thread.prev` | Hilo siguiente / anterior | `Ctrl+Tab` / `Ctrl+Shift+Tab` | Igual | `Ctrl` evita `Cmd+Tab` en macOS. |
| `chat.focus` | Enfocar cuadro de chat directo | `Mod+L` | `Mod+L` | Acceso inmediato sin ratón. |
| `search.history` | Buscar en historial (FTS5) | `Mod+F` | `Mod+F` | Estándar de escritorio. |
| `terminal.toggle` | Mostrar / ocultar Terminal | `Mod+J` *(alias US ``Ctrl+` ``)* | `Mod+J` *(alias US ``Ctrl+` ``)* | Coherente ES/LATAM (`Cmd+J` en allowlist macOS). |
| `pane.next` / `pane.prev` | Ciclar foco entre paneles | `Mod+Shift+]` / `Mod+Shift+[` | Igual | Alternativa ES/LATAM: `Alt+Flechas` o `Mod+E`. |
| `layout.leader` | Leader Key de paneles | `Mod+E` + `h/j/k/l`, `s/v`, `z`, `w` | Igual | Libre de choques con IME/macOS/PTY. |
| `mode.toggle_build_plan` | Alternar Modo `Build` ↔ Modo `Plan` (solo lectura) | **`Mod+Shift+B`** | **`Mod+Shift+B`** | 100% libre y sin colisión (deja `Mod+B` para sidebar). |
| `agent.toggle_mode` | Modo Seguro ↔ Modo Turbo | `Mod+Shift+T` | `Mod+Shift+T` | Pide confirmación breve al activar Turbo. |
| `agent.pause_resume` | Pausar / reanudar agente activo | `Mod+Shift+.` | `Mod+Shift+.` | Individual. |
| `agent.stop_current` | Detener agente individual | `Mod+.` | `Mod+.` | Nota GNOME/IBus `Ctrl+.` reasignable en 1 clic. |
| `agent.emergency_stop` | **Parada de Emergencia Global** | **`Mod+Shift+Backspace`** | **`Mod+Shift+Backspace`** | **En allowlist de terminal.** |
| `checkpoint.create` | Crear Checkpoint manual | `Mod+Shift+S` | `Mod+Shift+S` | Snapshot seguro fuera de Git visible. |
| `settings.open` | Ajustes / Temas / Voz / Atajos | `Mod+,` | `Mod+,` | Estándar universal. |

### B. Zonas Específicas
| Zona activa | Combinación | Acción | Notas de seguridad |
| :--- | :--- | :--- | :--- |
| `ChatInput` | `Enter` / `Shift+Enter` / `/` (`/undo`, `/redo`, `/explain`) `@` / `Up`/`Down` / `Esc` | Enviar / Salto / Autocompletado y comandos `/` / Historial | Aislado al editor; `/undo` y `/redo` no tocan `Mod+Z`/`Mod+Shift+Z` ni `Ctrl+Shift+U`. |
| `MultiAgentView` | `Alt+Flechas` (`Mod+E` + `h/j/k/l`) · `Enter` · `Space` · `Shift+I` · `Shift+X` · `Shift+D` | Navegar · Enfocar · Pausar · Corregir · Cancelar · Diffs | `Shift+I` cede foco a modal (desactiva teclas simples). |
| `ApprovalQueue` | `Up`/`Down` · `Space` · `a`/`Enter` · `r` · `Shift+A` · `Esc` | Navegar · Expandir · Aprobar · Rechazar · Lote RO · Salir | **Guarda 250 ms al aprobar y al rechazar**; bloqueado si hay input activo. |
| `EmbeddedTerminal` | **Pass-through total** (`Ctrl+C/D/Z/R/K/A/E/J`, `Ctrl+Space`, `Esc`, `Tab`, `F1–F10`) · Escape: **`Shift+Esc`** · Allowlist: `Mod+Shift+Backspace`, `Mod+Shift+P`, `Cmd+J` (macOS), Copy/Paste | Operar shells/TUIs/CLIs sin secuestro | Píldora fija visible en cabecera del PTY. |

---

## 4. Comprobaciones Prácticas de Cierre (DoD)
- [ ] **Tabla Maestra validada en 3 SOs:** Pruebas automáticas + manuales en Windows (con teclado ES/LATAM `AltGr`), macOS y Linux (Wayland/X11) confirman 0 colisiones (incluyendo **`Mod+Shift+B`** y `/undo`/`/redo`) y pass-through intacto en PTY.
- [ ] **Temas (*Ink Nudge* AA) y `pane_grid`:** Cambio completo de tema JSON importado sin recompilar verificando contraste WCAG AA (`4.5:1`/`3:1`) y modo `OLED Black`, más restauración exacta del layout `pane_grid` con pestañas *lazy* `TabState::Unbuilt` al reiniciar.
- [ ] **Portabilidad segura:** Exportación `arccode-backup.json` verificada con **0 secretos en texto plano** e importación limpia en entorno nuevo mostrando checklist de claves faltantes.
- [ ] **Retención de disco:** Limpieza automática respeta cuota configurada (`2 GB`) y mantiene intacta la carpeta del proyecto del usuario.
- [ ] `STATUS.md` actualizado y tag **`v0.4.0-custom`** en `main`.
