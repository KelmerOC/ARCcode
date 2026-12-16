# Diagrama 5: Mediación en Paralelo (Los 6 Recursos, Sandbox de CLIs y Recuperación)

> **Fuente:** [`../plan_maestro_arccode.md`](../plan_maestro_arccode.md#L689-L715) (actualizado con hallazgos GitHub Top 10 y Multi-CLI Herdr).

## Diagrama Mermaid

```mermaid
flowchart TD
    AG1["Agente 1 (Motor ARCcode)"] --> MED["Mediador Central (arccode-runtime - 6 Recursos)"]
    AG2["Agente 2 (CLI Externo)"] --> SBX_CLI["Sandbox Multi-SO (CREATE_NO_WINDOW) + ARCCODE_ENV=1 + AgentJobTracker + Proxy/OAuth"] --> MED
    USER_EXT["Usuario editando fuera de ARCcode"] --> WATCH["6. Watcher notify 9.0.0 (Debounce 500-1000ms + FNV-1a/len/mtime)"]
    WATCH --> MED

    MED -->|"1. Archivos"| WT["Git Worktrees Externos (o Shadow Git Externo con Guarda tooBroad)"]
    MED -->|"2. Git index.lock"| GIT_Q["Cola Serializada de Integracion/Merge a Rama Principal"]
    MED -->|"3. Paquetes y Builds"| PKG_M["Mutex por Lockfile (Cargo.lock / pnpm-lock / package-lock) y Caches"]
    MED -->|"4. Puertos Locales"| PORT_R["Registro SQLite port_leases (PORT=0 o Rangos Dedicados)"]
    MED -->|"5. Comandos y Recursos"| RES_L["Semaforo Preset (Eco/Equilibrado/Intensivo) + Sandbox"]

    PKG_M -->|"Ejecuta aislado dentro del worktree"| WT
    WATCH -->|"Cambio Real Confirmado"| CONF{"Conflicto con ruta activa o merge"}
    CONF -->|"Si"| PAUSE_AG["Pausar agente y bloquear GIT_Q en esa ruta (Aceptar usuario / Diff / Fusionar)"]
    PAUSE_AG --> GIT_Q
    CONF -->|"No"| REFRESH["Actualizar indice/contexto sin interrumpir"]

    WT --> DIFF_OK["Diffs Lazy 2 Niveles (numstat tarjetas -> Hunk gix 0.70.0) + /undo /redo"] --> GIT_Q
    GIT_Q --> MAIN_REPO["Carpeta del Proyecto del Usuario (Limpia y Sin Corrupcion)"]

    EMERG_CR["Parada de Emergencia o Crash Recovery"] --> CLEAN_L["Cancelar oneshot, liberar port_leases, mutex de lockfiles y worktrees huerfanos"]
    CLEAN_L --> PORT_R
    CLEAN_L --> PKG_M
```

## Notas Técnicas Clave
- **Reemplazo de *advisory file locks* y guarda `tooBroad`:** Se elimina el riesgo de deadlocks usando aislamiento físico en **Git Worktrees externos** (con ramas slugificadas y limpieza segura validando `.git`) o **shadow git externo** en `data_local_dir/checkpoints/<project_hash>/` protegido por la **guarda `tooBroad`** (bloquea `/`, `$HOME` y `data_local_dir` en repos de *dotfiles*), habilitando `/undo`/`/redo` atómicos y **diffs lazy en 2 niveles (`numstat` -> hunk `gix`)**.
- **Aislamiento y ciclo de vida de CLIs externos:** Todo subproceso en Windows usa `CREATE_NO_WINDOW`; cada PTY exporta `ARCCODE_ENV=1` (anti-anidamiento `tmux`) y se supervisa con `AgentJobTracker (pid, start_token)` contra `Ctrl+Z` y reciclaje de PID.
- **Coordinación de los 6 recursos y recuperación:** (1) Archivos vía worktrees/shadow git; (2) `index.lock` vía cola serializada `GIT_Q`; (3) Paquetes/builds dentro de cada worktree bajo mutex por lockfile; (4) Puertos locales vía `port_leases` en SQLite; (5) Límites globales vía semáforo del Preset + Sandbox; (6) Ediciones externas del usuario detectadas con `notify 9.0.0` + `FNV-1a/len/mtime`. Ante emergencia o crash, se cancelan los `oneshot` pendientes y se liberan leases, mutex y worktrees huérfanos.
