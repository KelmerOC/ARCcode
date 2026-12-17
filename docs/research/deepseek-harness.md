# Investigación Factual: DeepSeek Harness (`deepseek-ai/deepseek-harness`)

> **Fecha de verificación:** Diciembre de 2026  
> **Repositorio verificado:** `deepseek-ai/deepseek-harness` (`@deepseek-ai/dsh`, licencia **MIT**)

---

## 1. Principio de Diseño y Bucle Agéntico

- **Principio `"Agent = Model + Harness"`:** arquitectura componible sin núcleo privilegiado.
- **Bucle mínimo:** *llamar modelo -> ejecutar herramientas -> devolver diagnósticos -> repetir*.
- El registro de herramientas, el log de sesión, el compactador de contexto y los sandboxes están desacoplados por contrato explícito con limpieza determinista al finalizar o cancelar.

---

## 2. Log de Sesión y Compactación

- **Log de sesión *append-only* (`SessionEvent`):**
  - Cada paso producido por el modelo o el entorno se registra como evento tipado (`turn/start`, llamadas a herramientas, compactaciones) sin mutación silenciosa del historial previo.
  - Permite *replay* exacto, bifurcación (*fork*) de trayectorias y reversión determinista.
- **Compactación en dos etapas + *spill storage*:**
  1. **Verificación previa al paso:** poda salidas verbosas de herramientas, vuelca resultados extensos a almacenamiento externo (*spill*) o resume turnos antiguos antes de construir la nueva petición al modelo.
  2. **Recuperación de emergencia:** compactación reactiva entre pasos cuando el proveedor devuelve error por límite de contexto.
- **Preservación de razonamiento y caché de prompts (Issue `#7588`):**
  - Documentó que la compactación no debe descartar `reasoningEffort` ni alterar prefijos de petición que invaliden la *prompt cache* del proveedor.

---

## 3. Ejecución de Herramientas y Sandbox en Windows

- **Bucle `edit -> verify -> rollback`:**
  - Los fallos de compilación o pruebas (`stdout` / `stderr`) se devuelven directamente como diagnóstico al siguiente paso del bucle.
  - Si la verificación falla o se aborta el turno, revierte al checkpoint registrado en el log de eventos.
- **Sandbox Windows ACL (`@deepseek-ai/dsh-sandbox-windows-acl`):**
  - Utiliza tokens restringidos de Windows (`WRITE_RESTRICTED`) junto a SIDs de capacidad de escritura para implementar perfiles `workspace-write` y `read-only` a nivel de sistema operativo.
