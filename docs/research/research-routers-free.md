# Investigación Técnica Fase 1: Enrutadores, Proveedores Gratuitos y Medición de Contexto/Cuotas (2026)

> **Alcance:** Solo investigación verificada (año 2026) para el diseño del núcleo en Rust de `LlmCode`. Sin modificaciones al repositorio de aplicación.

---

## 1. Enrutadores y Sistemas de Combos Gratuitos (Tema 2)

### 1.1 Verificación de Nombres Reales y Equivalentes Open-Source

| Nombre consultado | Estado real (2026) | Repositorio / Identidad real | Lenguaje / Licencia | Rol y características clave |
| :--- | :--- | :--- | :--- | :--- |
| **Omniroute** | **Existe** (`OmniRoute`) | [`cheaper-inference/OmniRoute`](https://github.com/cheaper-inference/OmniRoute) *(antes `diegosouzapw/OmniRoute`)* | TypeScript / Node (MIT) | Gateway local OpenAI-compatible (`http://localhost:20128/v1`). Soporta combos/fallbacks, múltiples proveedores, servidor **MCP** y **A2A** (JSON-RPC 2.0). *(Nota: distinto de `omnilabs-ai/OmniRouter`, enfocado en shadow-replay).* |
| **claucodeFree** | **Variación / No existe con ese nombre exacto** | Equivalentes reales: [`Rishurajgautam24/free-claude-code`](https://github.com/Rishurajgautam24/free-claude-code), `Alishahryar1/free-claude-code` y [`router-for-me/CLIProxyAPI`](https://github.com/router-for-me/CLIProxyAPI) | Python / Go | Proxies y wrappers para conectar Claude Code y otros CLIs a backends gratuitos (NVIDIA NIM, OpenRouter `:free`, LM Studio) o para exponer suscripciones/OAuth como API local. |
| **llmfree** | **Variación / No existe con ese nombre exacto** | Equivalentes reales: [`nejib1/Free-LLM`](https://github.com/nejib1/Free-LLM) (*Free-LLM Router*) y [`tashfeenahmed/freellmapi`](https://github.com/tashfeenahmed/freellmapi) (*FreeLLMAPI*) | Python / TS | Routers locales (`http://localhost:4000`) que agrupan decenas de APIs gratuitas bajo un endpoint OpenAI/Anthropic-compatible con failover y balanceo de carga. |
| **LiteLLM** | **Existe** (referencia estándar) | [`BerriAI/litellm`](https://github.com/BerriAI/litellm) | Python (MIT) | Proxy y SDK unificado (>100 proveedores). Referencia madura en `router_settings`: cooldowns, `stream_timeout`, `allowed_fails`, Redis distribuido y fallbacks cross-group. |
| **Bifrost** | **Existe** (alto rendimiento) | [`maximhq/bifrost`](https://github.com/maximhq/bifrost) | Go (Apache-2.0) | Gateway empresarial de ultra baja latencia (~11 µs de overhead a 5k RPS). Incluye **MCP gateway**, caché semántica, virtual keys, guardrails y failover atómico. |
| **RouteLLM** | **Existe** (solo enrutamiento semántico) | [`lm-sys/RouteLLM`](https://github.com/lm-sys/RouteLLM) | Python (Apache-2.0) | Framework de LMSYS basado en preferencias/matrix factorization para decidir *modelo barato vs fuerte*. **No es un gateway de failover**: no gestiona `429`, retries ni rotación de keys. |
| **One-API / New-API** | **Existe** | [`songquanpeng/one-api`](https://github.com/songquanpeng/one-api) y fork activo [`QuantumNous/new-api`](https://github.com/QuantumNous/new-api) | Go (MIT) | Relays multi-canal con **Prioridad** y **Peso** por canal, pooling de API keys, reintentos automáticos y (en `new-api`) prevención de re-entrada a canales muertos en el mismo ciclo. |
| **OpenRouter Auto / Fallback** | **Existe** (servicio gestionado) | `openrouter/free`, `openrouter/auto`, `openrouter/auto-code` + array `models` (`route: "fallback"`) | SaaS | `openrouter/free` filtra automáticamente modelos `:free` que soporten las capacidades del payload (`tools`, `vision`, `json_schema`). |
| **CLIProxyAPI** | **Existe** | [`router-for-me/CLIProxyAPI`](https://github.com/router-for-me/CLIProxyAPI) | Go (MIT) | Puente de suscripciones/CLIs (Claude Code, Codex, Antigravity, Grok, etc.) hacia endpoints locales unificados, con ecosistema de tray apps para cuotas y pooling OAuth multi-cuenta. |

### 1.2 Mecánicas de Failover Automático Recomendadas para el Núcleo Rust

1. **Detección de Timeout / TTFT (Pensando lento vs. Colgado):**
   - **Time-To-First-Token (`ttft_timeout` / `stream_timeout`, ej. 8–12 s):** En streaming SSE, si el proveedor acepta la conexión HTTP (`200 OK`) pero no emite el primer chunk/token dentro del umbral, se corta el stream, se marca el nodo como degradado y se hace failover inmediato.
   - **Idle-Chunk Timeout (`chunk_idle_timeout`, ej. 15–20 s) vs. Total Request Timeout (`request_timeout`, ej. 90–180 s):** Permite distinguir un modelo *reasoning* que emite tokens de pensamiento lentamente (el reloj de inactividad se reinicia con cada chunk) de una conexión TCP colgada a mitad de respuesta.
2. **Clasificación estricta de códigos HTTP:**
   - **Reintentables / Failover seguro (si 0 tokens emitidos al usuario):**
     - `429 Too Many Requests`: Leer y respetar `Retry-After` y `X-RateLimit-Reset` antes de reintentar ese mismo proveedor; mientras tanto, rotar inmediatamente al siguiente proveedor sano. Aplicar *exponential backoff + full jitter*.
     - `502 Bad Gateway`, `503 Service Unavailable`, `529 Overloaded`: Errores transitorios de infraestructura/saturación. Failover inmediato.
   - **Terminales (NO hacer failover ciego):**
     - `400 Bad Request` (esquema inválido o contexto excedido: requiere compactar historial o corregir payload, no reintentar igual en otro proveedor), `401 Unauthorized` (key inválida), `402 Payment Required` / `403 Forbidden` (saldo/política: desactivar la key específica, solo rotar si hay otra cuenta/proveedor).
3. **Circuit Breakers y Cooldowns:**
   - Patrón **Closed → Open → Half-Open** por par `(proveedor, modelo, key)`.
   - Al alcanzar `allowed_fails` (ej. 2–3 fallos consecutivos en ventana corta), pasar a `Open` durante `cooldown_time` (ej. 15–60 s, o hasta `X-RateLimit-Reset` si fue `429`).
   - *Safety Valve* (patrón LiteLLM): si **todos** los candidatos del pool están en cooldown, permitir un intento controlado (Half-Open) sobre el candidato cuyo cooldown expire antes, evitando devolver un bloqueo total artificial.
4. **Rotación de Cuentas / Modelos:**
   - Agrupar por **niveles de prioridad (tiers)** y **pesos** dentro de cada tier (estilo `new-api`).
   - *Advertencia crítica:* En servicios con límite global por cuenta (como OpenRouter `:free`), rotar múltiples API keys de la **misma cuenta** no multiplica la cuota; el enrutador debe rastrear el límite a nivel de `account_id`, no solo de `api_key`.
5. **Downgrade de Capacidades (Capability & Context Guard):**
   - Antes de seleccionar un fallback, filtrar candidatos por matriz de capacidades requeridas por el turno actual: `supports_tools`, `supports_strict_json_schema`, `supports_vision`, y `max_context_tokens >= estimated_prompt_tokens`.
   - **Regla de oro:** Si la petición incluye `tools` (agentes/MCP), **nunca** hacer downgrade silencioso a un modelo sin soporte nativo de tool calling; degradar solo hacia otro modelo con `tools` o abortar informando al usuario.
6. **Preservación de Historial Agnóstico al Proveedor (Canonical Intermediate Representation - CIR):**
   - Almacenar el historial interno en un formato canónico neutral (roles `system`, `user`, `assistant`, `tool`, con bloques estructurados `text`, `reasoning`, `tool_call { id, name, arguments }`, `tool_result { call_id, content, is_error }`).
   - **Adaptadores por proveedor al vuelo:**
     - *OpenAI:* `assistant.tool_calls[]` + mensajes separados `role: "tool"`.
     - *Anthropic:* `assistant.content[{type: "tool_use"}]` + `user.content[{type: "tool_result"}]`, garantizando alternancia estricta `user`/`assistant`.
     - *Gemini:* `function_call` seguido inmediatamente de `function_response`.
   - **Atomicidad en streaming:** Si un stream cae a mitad de un `tool_call` (JSON parcial), descartar el acumulador parcial corrupto y reenviar el estado limpio previo al proveedor de respaldo. Si una herramienta ya se ejecutó externamente, usar `call_id` como clave de idempotencia.

---

## 2. Proveedores Gratuitos Confiables Hoy (Tema 3)

### 2.1 Tabla Comparativa de Estado Real (2026)

| Proveedor | Estado 2026 | Límites reales (Free Tier) | Velocidad | Contexto | Tool Calling (Agentes/MCP) | Veredicto de fiabilidad |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **Google AI Studio** (Gemini API) | **Activo y muy sólido** | Por proyecto GCP. Flash/Flash-Lite: ~10–15 RPM, ~250K TPM. Pro/Exp: ~5 RPM, 25–100 RPD, ~250K TPM. Reset 00:00 PT. | Alta (80–150+ tok/s en Flash) | 128K – 1M+ | **Muy fiable** (esquemas complejos y multi-turn estables) | **Tier 1 recomendado** para agentes gratuitos. *Caveat:* prompts usados para mejora de producto en free tier. |
| **OpenRouter** (`:free` / `openrouter/free`) | **Activo** | **20 RPM**. **50 RPD** (<$10 comprados) o **1,000 RPD** ($10+ lifetime all-time). Reset 00:00 UTC. Límite global por cuenta. | Variable (según backend) | 32K – 256K+ | **Bueno según modelo** (`openrouter/free` filtra por soporte de `tools`) | **Tier 1 recomendado** como agregador/fallback (especialmente con recarga única de $10 para 1,000 RPD). |
| **Cerebras** (Free Trial) | **Activo** | 5–30 RPM según modelo, hasta 14,400 RPD techo, 30K–60K TPM uncached (~90K con caché), **1M TPD**. Sin tarjeta. | **Extrema** (1,850 – 3,000+ tok/s) | 32K – 128K | **Moderado-Bueno** (requiere validación estricta de JSON/tipos en cliente) | **Tier 1 para velocidad**, útil como primario rápido con fallback si hay drift de esquema. |
| **Groq** (Free Tier) | **Activo** (con cuello de botella TPM) | 30 RPM, ~100–1,000 RPD, **8,000 TPM** (modelos principales), ~200K TPD. Sin tarjeta. | **Muy alta** (300 – 500+ tok/s) | 32K – 128K (limitado en práctica por 8K TPM) | **Rápido pero frágil en agentes** por cuantización y límite de 8K TPM | **Tier 2:** Falla frecuentemente con `429` en agentes MCP porque el historial + schemas superan 8,000 TPM en 1–2 turnos. |
| **NVIDIA NIM** (`build.nvidia.com`) | **Activo** (sin créditos, dinámico) | **~40 RPM** dinámico (no ampliable en free tier). Sin expiración, solo prototipado. | Media-Alta | 32K – 128K | **Soportado**, pero sensible a ráfagas | **Tier 2:** Bueno como respaldo secundario; loops agénticos disparan `429` rápidamente. |
| **Mistral** (La Plateforme / Codestral) | **Activo con restricciones** | **1 RPS estricto**, ~30 RPM, 300K–500K TPM. Posible verificación telefónica o transición a prepago para automatización. | Media-Alta | 128K – 256K (Codestral) | **Bueno** en modelos recientes, limitado por 1 RPS | **Tier 2:** Útil para completado/código puntual; el límite de 1 RPS frena agentes paralelos. *Caveat:* entrenamiento con datos en plan Experiment. |
| **SambaNova Cloud** | **Activo** (restringido) | 20 RPM, **20–200 RPD**, **200K TPD** por modelo. | Alta (cientos tok/s) | 32K – 128K | Variable según modelo preview | **Tier 3 (Respaldo):** Cuota diaria muy baja (20–200 RPD) para sesiones agénticas largas. |
| **Ollama / Local** | **Activo** (local) | Sin límites externos (limitado por VRAM/RAM). | Según GPU/CPU | 2K–4K por defecto (`num_ctx` ampliable) | **Fiable en ≥32B**; **frágil en 7B–8B** (alucina JSON/args) | **Tier 1 en privacidad/offline**, siempre ajustando `num_ctx` según VRAM del KV cache. |
| **OrcaRouter** (`api.orcarouter.ai`) | **Existe como router/gateway** | BYOK zero-markup + `OrcaRouter Lite` (MIT). No es proveedor gratuito de cómputo propio. | N/A (depende del upstream) | N/A | Gateway governance y screening de tool calls | Útil como referencia de routing adaptativo (bandits LinUCB), no como fuente de tokens gratuitos. |
| **GitHub Models** | **RETIRADO** | Cerrado oficialmente (migrado a Copilot / GitHub AI Credits / Azure AI Foundry). | — | — | — | **Descartar.** |
| **Chutes.ai** | **PAGO** (Free descontinuado) | Sin tier gratuito público. Planes desde $3/mes (300 RPD), $10/mes (2k RPD), $20/mes (5k RPD). | — | — | — | **Descartar como gratuito** (y sus rutas `:free` en OpenRouter sufren fuertes `429`). |
| **Hugging Face Inference Providers** | **PAGO** ($0 gratis) | Free accounts tienen **$0 créditos** (`HTTP 402`). PRO ($9/mes) incluye ~$2/mes de créditos. | — | — | — | **Descartar como gratuito** (solo ZeroGPU Spaces con minutos diarios limitados). |

### 2.2 Fiabilidad para Agentes con Tool Calling / MCP
- **Confiables para tool calling:** Google AI Studio (Gemini Flash/Pro), OpenRouter (`:free` filtrando modelos capaces como Qwen/DeepSeek/Llama grandes), Mistral Codestral/Large, y Ollama local con modelos ≥32B.
- **Propensos a fallar en agentes:**
  - **Groq (Free):** Su límite de **8,000 TPM** hace que enviar un system prompt + 10 definiciones de herramientas MCP + historial cause `429` casi de inmediato.
  - **NVIDIA NIM / SambaNova:** Cuotas RPS/RPD estrictas que cortan loops multi-paso sin backoff agresivo.
  - **Modelos pequeños locales (7B–8B) o cuantizaciones agresivas:** Producen *schema drift* (JSON válido pero tipos incorrectos o argumentos requeridos omitidos). Es obligatorio validar argumentos en Rust (`serde_json` + validación de esquema) antes de ejecutar cualquier herramienta.

---

## 3. Medición de Contexto y Cuotas (Tema 5)

### 3.1 Lectura de Usage Real y Headers de Cuota
1. **Payload estándar OpenAI-compatible:**
   - Leer `usage.prompt_tokens`, `usage.completion_tokens`, `usage.total_tokens`.
   - En **streaming**, incluir obligatoriamente `"stream_options": { "include_usage": true }` para recibir el chunk final con `usage` (cuando el proveedor lo soporta).
2. **Headers HTTP `x-ratelimit-*`:**
   - Capturar en cada respuesta headers estándar como `retry-after`, `x-ratelimit-limit-requests`, `x-ratelimit-remaining-requests`, `x-ratelimit-limit-tokens-minute`, `x-ratelimit-remaining-tokens-minute` (Mistral) y `x-ratelimit-limit` / `x-ratelimit-remaining` / `x-ratelimit-reset` (presentes en `429` de OpenRouter).
3. **Endpoints dedicados de OpenRouter:**
   - **`GET /api/v1/key`**: Devuelve saldo restante (`limit_remaining`), uso diario/semanal/mensual (`usage_daily`), `is_free_tier` y el objeto `free_model_daily_requests` (`limit`, `usage`, `remaining`) para monitorear el límite de 50 o 1,000 RPD sin esperar un `429`.
   - **`GET /api/v1/generation?id=<gen_id>`**: Devuelve conteos normalizados (`tokens_prompt`, `tokens_completion`) y **conteos nativos exactos del proveedor** (`native_tokens_prompt`, `native_tokens_completion`, `native_tokens_reasoning`, `native_tokens_cached`, `total_cost`). *Nota práctica:* esperar ~500–1500 ms tras finalizar el stream antes de consultarlo para evitar lecturas incompletas.

### 3.2 Estimación Local en Rust (Crates Estables y Heurísticas Calibradas)

Cuando un proveedor gratuito omite `usage` en streaming o se invoca un CLI externo sin métricas exactas:
1. **Tokenización BPE exacta / cercana (recomendada para núcleo ligero):**
   - **`tiktoken-rs = "0.12.1"`** *(MSRV 1.85.0, alineado a OpenAI `tiktoken 0.14.0`)*: Rápido, 100% Rust, soporta `o200k_base` y `cl100k_base`. Sirve como estimador preciso para OpenAI y aproximación muy fiable (±5–10%) para modelos abiertos modernos.
   - **`bpe-openai = "0.3.3"`**: Alternativa BPE minimalista si se busca menor huella.
   - **`tokenizers = "0.23.2"`** *(HuggingFace)*: Permite conteo exacto cargando `tokenizer.json` de Llama/Qwen/Mistral, pero añade dependencias nativas/peso innecesarios si no se descargan tokenizers por modelo.
2. **Heurística calibrada de respaldo (cero latencia / sin diccionarios):**
   - Conteo base: `ceil(chars / 3.5)` para código/JSON/MCP schemas y `ceil(chars / 4.0)` para texto natural, sumando overhead fijo por mensaje (`+4` a `+8` tokens) y margen de seguridad del **15%** antes de disparar compactación de contexto.
   - **Auto-calibración por EMA:** Si el proveedor devuelve `prompt_tokens` reales en la respuesta, actualizar un factor de escala por proveedor/modelo (`ratio = real_tokens / estimated_tokens`) mediante media móvil exponencial para afinar las estimaciones previas de los turnos siguientes.

### 3.3 Versiones Estables Verificadas de Crates Rust (crates.io, 2026)

| Crate | Versión estable verificada | Uso en el núcleo de `LlmCode` |
| :--- | :--- | :--- |
| `tokio` | `1.54.2` | Runtime asíncrono, timers de TTFT/idle timeout y concurrencia |
| `reqwest` | `0.13.5` | Cliente HTTP/SSE para proveedores y consulta de headers/usage |
| `serde` | `1.0.230` | Serialización/deserialización de CIR y configs |
| `serde_json` | `1.0.157` | Parseo de payloads, schemas MCP y validación de tool calls |
| `tiktoken-rs` | `0.12.1` | Estimación local rápida de tokens (BPE) |
| `tokenizers` | `0.23.2` | Opcional: tokenización exacta HuggingFace (`tokenizer.json`) |
| `bpe-openai` | `0.3.3` | Alternativa BPE ligera |

---

## 4. Fuentes Principales Consultadas
- OmniRoute (`cheaper-inference/OmniRoute`): https://github.com/cheaper-inference/OmniRoute
- Free-LLM Router (`nejib1/Free-LLM`): https://github.com/nejib1/Free-LLM
- FreeLLMAPI (`tashfeenahmed/freellmapi`): https://github.com/tashfeenahmed/freellmapi
- Free Claude Code (`Rishurajgautam24/free-claude-code`): https://github.com/Rishurajgautam24/free-claude-code
- CLIProxyAPI (`router-for-me/CLIProxyAPI`): https://github.com/router-for-me/CLIProxyAPI
- Bifrost (`maximhq/bifrost`): https://github.com/maximhq/bifrost
- One-API / New-API: https://github.com/songquanpeng/one-api y https://github.com/QuantumNous/new-api
- RouteLLM (`lm-sys/RouteLLM`): https://github.com/lm-sys/RouteLLM
- LiteLLM Router & Stream Timeouts: https://docs.litellm.ai/
- OpenRouter Docs (Free Router, Fallbacks, `/api/v1/key`, `/api/v1/generation`): https://openrouter.ai/docs
- NVIDIA NIM API (`build.nvidia.com`) & Google AI Studio Rate Limits (`ai.google.dev`)
- Crates.io (`tiktoken-rs` 0.12.1, `reqwest` 0.13.5, `tokio` 1.54.2, `serde` 1.0.230, `serde_json` 1.0.157, `tokenizers` 0.23.2, `bpe-openai` 0.3.3)
