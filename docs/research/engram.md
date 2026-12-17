# Investigación Factual: Engram (`Gentleman-Programming/engram`)

> **Fecha de verificación:** Diciembre de 2026  
> **Repositorio verificado:** [`Gentleman-Programming/engram`](https://github.com/Gentleman-Programming/engram) (licencia **MIT**; marca *Engram™* reservada; implementado en **Go** como binario único sobre SQLite + FTS5)

---

## 1. Esquema de Almacenamiento (SQLite + FTS5)

Definido en `internal/store/store.go`:
- **`observations`:** almacena memorias tipadas con `project`, `scope` (`project` | `personal` | `global`), `type` (`decision` | `bugfix` | `architecture` | `preference`), `title`, `content` y `topic_key` (permite *upsert* atómico y contador de revisiones).
- **`observations_fts`:** tabla virtual FTS5 para búsqueda de texto completo.
- **Tablas auxiliares:** `sessions`, `prompts`, `memory_relations`, `sync_mutations`, `session_finalizations`.
- **Higiene temporal:** clasifica registros entre `active` y `needs_review`.

---

## 2. Modelo de Recuperación Progresiva en 3 Capas

Diseñado para minimizar el consumo de tokens en la ventana de contexto del modelo:

1. **`mem_search` (~100 tokens por elemento):** devuelve un índice compacto con identificadores y metadatos mínimos.
2. **`mem_timeline`:** recupera el contexto cronológico alrededor de un ID concreto.
3. **`mem_get_observation`:** obtiene el registro completo únicamente cuando se solicita bajo demanda.

Se complementa con `mem_save` (con `scope` y `topic_key`) y `mem_context`.

---

## 3. Protocolo MCP y Comportamiento en Disco / Windows

- **Modos de exposición MCP:**
  - `engram mcp` (transporte stdio).
  - `engram serve` (transporte HTTP + MCP).
- **Aislamiento vs contaminación del proyecto:**
  - En ejecución normal (`engram mcp` y `engram serve`), persiste únicamente fuera de la carpeta del proyecto del usuario, en `~/.engram/engram.db` (o la ruta configurada en `ENGRAM_DATA_DIR`).
  - **Excepción verificada:** el subcomando **`engram sync`** sí crea una carpeta `.engram/` dentro del repositorio del usuario.
- **Particularidad en Windows:** pre-crea `<data-dir>/tmp/sqlite` y acota `TEMP`/`TMP` exclusivamente al proceso para evitar fallos de archivos temporales de SQLite.
