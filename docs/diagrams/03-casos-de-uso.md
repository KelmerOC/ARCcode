# Diagrama 3: Casos de Uso

> **Fuente:** [`../plan_maestro_arccode.md`](../plan_maestro_arccode.md#L562-L625) (sincronizado con Plan Maestro).

## Diagrama Mermaid

```mermaid
flowchart LR
    subgraph ACTORES["Actores Humanos"]
        U_DEV["Desarrollador (Uso Diario)"]
        U_ORCH["Desarrollador (Orquestacion Multi-Agente)"]
        U_ACC["Usuario Teclado / Voz / Personalizacion"]
    end

    subgraph UC_DIARIO["Flujo Diario y Productividad"]
        UC1["Chatear y programar en Vista Limpia"]
        UC2["Usar Modelos Sueltos o Combos con Relevo Automatico"]
        UC3["Consultar Contexto Exacto vs Estimado y Cuotas"]
        UC4["Gestionar Multiples Proyectos e Hilos con Busqueda FTS5"]
        UC5["Activar Skills Explicitamente (/skill) sin Contaminar Contexto"]
        UC6["Recuperar Sesion ante Corte de Red (Ollama Offline)"]
    end

    subgraph UC_MULTI["Orquestacion, Seguridad y Control"]
        UC7["Lanzar /grill-me y /swarm con Combos de Orquestacion"]
        UC8["Supervisar Estados (Working/Blocked/Error) en Vista Herdr"]
        UC9["Pausar, Corregir en Vivo o Cancelar un Agente Individual"]
        UC10["Aprobar o Rechazar Acciones en Modo Seguro/Turbo y Parada Emergencia"]
        UC11["Revisar Diffs y Revertir Cambios de un Solo Agente"]
    end

    subgraph UC_UX["Accesibilidad, Voz y Portabilidad"]
        UC12["Dictar por Microfono Offline (Spanglish Tecnico, 0 MB Residual)"]
        UC13["Operar 100% con Teclado (F1-F12, Perfiles y Shift+Esc)"]
        UC14["Cambiar Temas JSON, Idioma ES/EN y Paneles pane_grid"]
        UC15["Exportar e Importar Configuracion Portatil (Sin Secretos)"]
    end

    subgraph SYS_EXT["Sistemas y Actores Externos"]
        EXT_LLM["Proveedores LLM Gratis/BYOK y Ollama Local"]
        EXT_CLI["CLIs Externos (claude, codex, agy, gemini, opencode, cline, kimi)"]
        EXT_OS["Sistema Operativo (Llavero, Sandbox, PTY, Audio, Avisos)"]
    end

    U_DEV --> UC1
    U_DEV --> UC2
    U_DEV --> UC3
    U_DEV --> UC4
    U_DEV --> UC5
    U_DEV --> UC6

    U_ORCH --> UC7
    U_ORCH --> UC8
    U_ORCH --> UC9
    U_ORCH --> UC10
    U_ORCH --> UC11

    U_ACC --> UC12
    U_ACC --> UC13
    U_ACC --> UC14
    U_ACC --> UC15

    UC2 --> EXT_LLM
    UC6 --> EXT_LLM
    UC7 --> EXT_CLI
    UC10 --> EXT_OS
    UC12 --> EXT_OS
    UC15 --> EXT_OS
```

## Notas Técnicas Clave
- Separa claramente los flujos de **Uso Diario**, **Orquestación Multi-Agente**, **Accesibilidad/Personalización** y la interacción con **Sistemas Externos** (Proveedores LLM/Ollama, los 7 CLIs externos y el Sistema Operativo).
- Incluye explícitamente la recuperación ante cortes de red (`UC6` -> Ollama local) y la regla estricta de no contaminación de skills (`UC5`).
