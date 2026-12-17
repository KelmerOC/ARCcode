# Investigación Factual: Proveedores Gratuitos y Enrutadores Open-Source (2026)

> **Fecha de verificación:** Diciembre de 2026  
> **Alcance:** Estado real de proveedores LLM con tier gratuito, fiabilidad en *tool calling*, lectura de cuotas/tokens y verificación de enrutadores/proxies open-source.

---

## 1. Proveedores Gratuitos y Descartados (Estado Verificado 2026)

| Proveedor | Estado 2026 | Límites reales (Free Tier) | Velocidad | Contexto | Tool Calling (Agentes/MCP) |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **Google AI Studio** (Gemini API) | **Activo** | Por proyecto GCP. Flash/Flash-Lite: ~10–15 RPM, ~250K TPM. Pro/Exp: ~5 RPM, 25–100 RPD, ~250K TPM. Reset `00:00 PT`. *(Prompts usados para mejora de producto en free tier).* | Alta (80–150+ tok/s en Flash) | 128K – 1M+ | **Muy fiable** en esquemas complejos y multi-turn. |
| **OpenRouter** (`:free` / `openrouter/free`) | **Activo** | **20 RPM**. **50 RPD** (<\$10 comprados) o **1,000 RPD** (\$10+ lifetime). Reset `00:00 UTC`. Límite global por cuenta. | Variable según backend | 32K – 256K+ | **Bueno según modelo** (`openrouter/free` filtra por soporte de `tools`). |
| **Cerebras** (Free Trial) | **Activo** | 5–30 RPM según modelo, techo hasta 14,400 RPD, 30K–60K TPM uncached (~90K cached), **1M TPD**. Sin tarjeta. | **Extrema** (1,850–3,000+ tok/s) | 32K – 128K | **Moderado-Bueno** (exige validación estricta de JSON/tipos en cliente). |
| **Groq** (Free Tier) | **Activo** | 30 RPM, ~100–1,000 RPD, **8,000 TPM** (cuello de botella en modelos principales), ~200K TPD. Sin tarjeta. | Muy alta (300–500+ tok/s) | 32K – 128K (limitado en la práctica a 8K TPM) | **Frágil en agentes** (system prompt + schemas MCP superan 8,000 TPM en 1–2 turnos provocando `429`). |
| **NVIDIA NIM** (`build.nvidia.com`) | **Activo** | **~40 RPM** dinámico (sin créditos fijos, sin expiración, uso de prototipado). | Media-Alta | 32K – 128K | Soportado, sensible a ráfagas (`429`). |
| **Mistral** (La Plateforme / Codestral) | **Activo con restricciones** | **1 RPS estricto**, ~30 RPM, 300K–500K TPM. Posible verificación telefónica o transición a prepago. *(Entrenamiento en plan Experiment).* | Media-Alta | 128K – 256K (Codestral) | Bueno en modelos recientes; `1 RPS` frena ejecuciones paralelas. |
| **SambaNova Cloud** | **Activo (restringido)** | 20 RPM, **20–200 RPD**, **200K TPD** por modelo. | Alta | 32K – 128K | Variable según modelo preview. |
| **Ollama / Local** | **Activo (local)** | Sin límites externos (limitado por VRAM/RAM). | Según GPU/CPU | 2K–4K por defecto (`num_ctx` ampliable) | **Fiable en ≥32B**; **frágil en 7B–8B** (*schema drift* en JSON/argumentos). |
| **OrcaRouter** (`api.orcarouter.ai`) | **Router/Gateway** | BYOK zero-markup + `OrcaRouter Lite` (MIT). No es proveedor gratuito de cómputo propio. | Depende del upstream | Depende del upstream | Incluye screening de *tool calls* y bandits adaptativos (LinUCB). |
| **GitHub Models** | **RETIRADO** | Cerrado oficialmente (migrado a Copilot / GitHub AI Credits / Azure AI Foundry). | — | — | — |
| **Chutes.ai** | **SOLO PAGO** | Free público descontinuado. Planes desde \$3/mes (300 RPD), \$10/mes (2k RPD), \$20/mes (5k RPD). Sus rutas `:free` en OpenRouter sufren `429` frecuentes. | — | — | — |
| **Hugging Face Inference Providers** | **SOLO PAGO** | Cuentas gratuitas tienen **\$0 créditos** (`HTTP 402`). PRO (\$9/mes) incluye ~\$2/mes de créditos (solo ZeroGPU Spaces tiene minutos limitados). | — | — | — |

---

## 2. Lectura Real de Uso, Cuotas y Conteo de Tokens

- **Payload OpenAI-compatible:** `usage.prompt_tokens`, `usage.completion_tokens`, `usage.total_tokens`. En streaming requiere `"stream_options": { "include_usage": true }` cuando el proveedor lo soporta.
- **Headers estándar de rate limit:** `retry-after`, `x-ratelimit-limit-requests`, `x-ratelimit-remaining-requests`, `x-ratelimit-limit-tokens-minute`, `x-ratelimit-remaining-tokens-minute` (Mistral), `x-ratelimit-limit` / `x-ratelimit-remaining` / `x-ratelimit-reset` (OpenRouter en `429`).
- **Endpoints dedicados de OpenRouter:**
  - `GET /api/v1/key`: devuelve `limit_remaining`, `usage_daily`, `is_free_tier` y `free_model_daily_requests` (`limit`, `usage`, `remaining`).
  - `GET /api/v1/generation?id=<gen_id>`: devuelve conteos normalizados y nativos exactos (`native_tokens_prompt`, `native_tokens_completion`, `native_tokens_reasoning`, `native_tokens_cached`, `total_cost`). Presenta un retardo asíncrono observado de **~500–1500 ms** tras finalizar el stream.
- **Crates Rust verificados para conteo local de tokens (`crates.io`, 2026):**
  - `tiktoken-rs = "0.12.1"` (MSRV `1.85.0`, alineado a `tiktoken 0.14.0`; `o200k_base` y `cl100k_base`, aproximación ±5–10% en modelos abiertos).
  - `bpe-openai = "0.3.3"` (alternativa BPE minimalista).
  - `tokenizers = "0.23.2"` (HuggingFace, conteo exacto cargando `tokenizer.json`, mayor peso nativo).

---

## 3. Enrutadores y Proxies Open-Source Verificados

| Proyecto | Repositorio real verificado | Lenguaje / Licencia | Capacidades y trampas reales observadas en producción |
| :--- | :--- | :--- | :--- |
| **OmniRoute** | [`cheaper-inference/OmniRoute`](https://github.com/cheaper-inference/OmniRoute) *(antes `diegosouzapw/OmniRoute`; distinto de `omnilabs-ai/OmniRouter`)* | TypeScript / Node (**MIT**) | Gateway local (`http://localhost:20128/v1`), combos/fallbacks, **MCP** y **A2A** (JSON-RPC 2.0), cifrado AES-256-GCM en SQLite. **Trampas observadas:** desincronizaciones de caché dejan modelos fantasma tras eliminar un proveedor; trataba **`HTTP 499`** (aborto del cliente) como fallo transitorio disparando peticiones fantasma hasta `MAX_GLOBAL_ATTEMPTS`; clasificar `429` como fallo de credencial bloqueaba pools OAuth sanos. |
| **free-claude-code** *(equivalente real a "claucodeFree")* | [`Rishurajgautam24/free-claude-code`](https://github.com/Rishurajgautam24/free-claude-code) *(también `Alishahryar1/free-claude-code`)* | Python | Wrapper/proxy de Anthropic Messages API hacia backends gratuitos (NVIDIA NIM, OpenRouter `:free`, LM Studio). Traduce SSE + `<think>` + `tool_use`, emite **pings SSE keepalive** durante `<think>` para evitar timeouts y mapea alias (`/model` Opus/Sonnet/Haiku). |
| **CLIProxyAPI** | [`router-for-me/CLIProxyAPI`](https://github.com/router-for-me/CLIProxyAPI) *(+ `Cli-Proxy-API-Management-Center`, `EasyCLIProxyAPI`)* | Go (**MIT**) | Puente de suscripciones/CLIs (Claude Code, Codex, Antigravity, Grok) hacia endpoints locales con pooling OAuth multi-cuenta. **Trampas observadas:** `antigravity_executor.go` generaba un `session_id` aleatorio por petición en round-robin rompiendo el *prompt caching*; ciertos rechazos devuelven **`HTTP 200 OK` con error en el body**; resets semanales de hasta **166 h (7 días)** bloqueaban pools enteros y modelos hermanos al no acotar el cooldown máximo. |
| **Free-LLM** *(equivalente real a "llmfree")* | [`nejib1/Free-LLM`](https://github.com/nejib1/Free-LLM) | Python | Router local (`http://localhost:4000`) que agrupa APIs gratuitas con catálogo verificado periódicamente y failover ante `429`. |
| **FreeLLMAPI** *(equivalente real a "llmfree")* | [`tashfeenahmed/freellmapi`](https://github.com/tashfeenahmed/freellmapi) | TypeScript | Router local OpenAI/Anthropic-compatible con balanceo, backoff y cifrado AES-256-GCM en SQLite. |
| **LiteLLM** | [`BerriAI/litellm`](https://github.com/BerriAI/litellm) | Python (**MIT**) | Proxy/SDK (>100 proveedores). Referencia de `router_settings`: `stream_timeout`, `allowed_fails`, cooldowns, Redis distribuido y *Safety Valve* (Half-Open sobre el candidato cuyo cooldown expire antes si todo el pool está en cooldown). |
| **Bifrost** | [`maximhq/bifrost`](https://github.com/maximhq/bifrost) | Go (**Apache-2.0**) | Gateway de baja latencia (~11 µs de overhead a 5k RPS), incluye MCP gateway, caché semántica, virtual keys y guardrails. |
| **RouteLLM** | [`lm-sys/RouteLLM`](https://github.com/lm-sys/RouteLLM) | Python (**Apache-2.0**) | Enrutamiento semántico por matrix factorization (*modelo barato vs fuerte*). No es un gateway de failover ni gestiona `429`/keys. |
| **One-API / New-API** | [`songquanpeng/one-api`](https://github.com/songquanpeng/one-api), [`QuantumNous/new-api`](https://github.com/QuantumNous/new-api) | Go (**MIT**) | Relays multi-canal con **Prioridad** y **Peso**, pooling de keys y (en `new-api`) prevención de re-entrada a canales muertos en el mismo ciclo. |
