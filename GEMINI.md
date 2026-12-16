# GEMINI.md — Contexto Obligatorio de Espacio de Trabajo (ARCcode / LlmCode)

- **Carpeta oficial única del proyecto:** `D:\Test-repos\LlmCode`
- **Alcance obligatorio:** Todo el trabajo de **ARCcode / LlmCode** (sesión principal, sub-agentes y sesiones futuras) debe realizarse exclusivamente dentro de `D:\Test-repos\LlmCode` usando rutas relativas al repositorio (`docs/...`, `crates/...`).
- **Prohibición estricta:** Nunca guardes entregables definitivos ni resultados de sub-agentes fuera de `D:\Test-repos\LlmCode`, ni dependas de carpetas internas o temporales de sesión del entorno de IA.
- **Documentos rectores dentro del repositorio:**
  - Reglas de ingeniería, fronteras de crates y protocolo Git: [`AGENTS.md`](AGENTS.md)
  - Estado vivo de fases y métricas: [`STATUS.md`](STATUS.md)
  - Decisiones arquitectónicas (ADRs `ADR-001` a `ADR-010`): [`DECISIONS.md`](DECISIONS.md)
  - Plan Maestro auditado: [`docs/plan_maestro_arccode.md`](docs/plan_maestro_arccode.md)
