# Plan Maestro de ARCapp y ArcCode (Windows)

> **Estado actual:** **Plan aprobado — Preparación de Etapa 1 en curso** (instalación de `D:\VSBuildTools` por el usuario + Zig `0.16.0` portátil en `.local-tools\zig-0.16.0` y repositorios oficiales clonados en `upstream/`, **sin compilar todavía**). Este documento recoge la arquitectura, las decisiones aprobadas, las etapas comprobables y los riesgos preventivos.

---

## 0. Resumen ejecutivo y reglas innegociables

El objetivo es construir un entorno de trabajo inteligente en Windows formado por dos piezas que encajan como un guante:

- **ARCapp**: la aplicación principal de escritorio que aloja, organiza y mantiene vivas tus sesiones y terminales de IA, construida sobre la base oficial de **Herdr Gen 2** (`herdr-app` + `herdr-core`).
- **ArcCode**: nuestra terminal inteligente que arranca automáticamente dentro de ARCapp, construida sobre la versión oficial más reciente de **OpenCode** (`v2.5.1`), enriquecida con catálogo visual de proveedores gratuitos y rotación tipo revólver, barra accesible con ratón, orquestación inteligente, flujos guiados paso a paso y memoria persistente por proyecto.

Todo el desarrollo respetará **cuatro reglas estrictas e innegociables** desde el minuto uno:

1. **No rehacer interfaces ni cambiar la apariencia oficial:** Conservaremos el diseño visual y el funcionamiento base de **Herdr Gen 2** (para **ARCapp**) y de **OpenCode oficial** (para **ArcCode**). Solo aplicaremos ajustes puntuales y ordenados para integrar nuestras funciones sin romper lo que ya funciona bien.
2. **Compatibilidad 100% con la comunidad de Herdr:** **ARCapp** mantendrá intactas las puertas de extensión oficiales de Herdr para que todos los plugins (`2,370+`), mods (`1,460+`), distribuciones de pantalla (`876+`) y temas visuales (`35+`) creados por la comunidad sigan funcionando igual y con recarga en caliente.
3. **Aprovechar la investigación verificada sin tocarla:** Todo este plan se basa exclusivamente en las fichas técnicas ya comprobadas en `docs/research/`, que permanecerán intactas durante todo el proceso *(manteniendo también `gemini-code-1797374567333.md` intacto y sin rastrear si estuviera presente; en la comprobación actual no figura dentro del repositorio)*.
4. **Respeto absoluto a tu Windows, privacidad real y cumplimiento legal desde el inicio:**
   - **Cero interferencia con tu equipo:** Jamás borraremos, ocultaremos ni sobrescribiremos tu OpenCode personal, tu configuración de PowerShell (`$PROFILE`), tus cuentas OAuth ni tus otros agentes instalados en Windows (`claude`, `codex`, `gemini`, `agy`, `cline`, `kimi`, etc.).
   - **Aislamiento completo:** **ArcCode** guardará su configuración, claves y datos en su propio espacio aislado; **ARCapp** usará su propio canal de comunicación interno en Windows para jamás chocar si tienes Herdr oficial instalado.
   - **Cero telemetría y sin actualizadores de terceros:** Desactivaremos cualquier envío de telemetría en los tres niveles posibles (compilación desde código fuente, entorno y configuración) y anularemos el auto-actualizador externo.
   - **Arranque limpio sin bloqueos:** Eliminaremos de raíz la pantalla bloqueante de bienvenida inicial y los errores de arranque por falta de motor.
   - **Licencias y marcas limpias:** Excluiremos directamente desde el código fuente las fuentes pixeladas `win98` (con licencia incompatible `CC-BY-SA-3.0`) para que no puedan regenerarse al iniciar, y respetaremos estrictamente las marcas registradas de terceros presentando todo al usuario únicamente como **ARCapp** y **ArcCode**.

---

## 1. Cómo trabajaremos con Herdr (ARCapp) y OpenCode (ArcCode) en Windows

### 1.1 Visión general del sistema

```mermaid
flowchart TD
    U["Usuario en Windows 10/11 (x64)"] --> APP["ARCapp (Base oficial Herdr Gen 2)"]
    APP --> CORE["Motor en segundo plano de ARCapp (Mantiene sesiones vivas)"]
    CORE --> TAB1["Panel principal: ArcCode (OpenCode oficial + capas puntuales)"]
    CORE --> TAB2["Otras pestañas: Tu PowerShell o CLIs externos sin alterar"]

    TAB1 --> BAR["Barra accesible con ratón + Voz local (0% uso en reposo)"]
    TAB1 --> ROUTER["Motor ligero de enrutamiento (Efecto Revólver + Combos)"]
    TAB1 --> MEM["Memoria persistente por proyecto (Fuera de tu carpeta)"]
    TAB1 --> GENTLE["Flujos guiados (/grill-me, planificación y habilidades bajo demanda)"]

    ROUTER --> KEY["Llavero seguro de Windows (1 entrada por clave API)"]
    ROUTER --> PROV["Proveedores gratuitos 2026 (Google AI Studio, OpenRouter, Cerebras, Groq...)"]
```

### 1.2 Por qué usamos Herdr Gen 2 (y no Gen 1) con una estrategia de capas mínimas

Existen dos generaciones de Herdr: **Gen 1** (`v0.9.5`) no tiene soporte estable en Windows y arrastra bloqueos abiertos; **Gen 2** (`herdr-app v0.1.21` + `herdr-core v0.1.23`, ambos con licencia abierta Apache-2.0) sí es una versión oficial para **Windows 10/11 x64**, muy ligera (~150–160 MB de RAM para la ventana principal) y con soporte nativo para mantener las sesiones vivas.

En lugar de reescribir el programa o crear una bifurcación difícil de actualizar, trabajaremos con **parches mínimos y capas separadas**:

| Componente | Base oficial | Qué modificamos (mínimo indispensable) | Qué dejamos 100% intacto |
| --- | --- | --- | --- |
| **ARCapp** (escritorio y motor) | Herdr Gen 2 (`herdr-app v0.1.21` + `herdr-core v0.1.23`) | Marca **ARCapp**, eliminación desde código fuente de las fuentes `win98` (`CC-BY-SA-3.0`), cero telemetría (`DO_NOT_TRACK=1`, `"telemetry": false` y desactivado en compilación), sin auto-actualizador (`"updates": "off"`), supresión de la pantalla inicial `frame-welcome`, canal interno propio de Windows, empaquetado automático de `herdr-core` y arranque directo en **ArcCode**. Los botones nuevos de ARCapp (como **Parada de Emergencia**) irán como módulos nativos (`mods`). | Apariencia base oficial, sistema de plugins/mods/layouts/temas comunitarios (`api/released/`, `schema/released.openrpc.json`, recarga en caliente en `HERDR_APP_HOME` / `~/.config/herdr-app/`, esquemas exactos de `layouts/*.json`, `mods/`, `themes/`, `keys.json` con `ctrl-alt-shift-escape` y `RECIPE.md`). |
| **ArcCode** (terminal inteligente) | OpenCode oficial (`anomalyco/opencode v2.5.1`, MIT) | Variables de aislamiento exclusivo de **ArcCode**, motor ligero de enrutamiento tipo revólver por debajo, catálogo visual de proveedores y combos, controles accesibles con ratón en la barra inferior, conexión a memoria por proyecto y comandos guiados (`/grill-me`, planificación). | Interfaz oficial de OpenCode (`@opentui/solid`), todos sus atajos de teclado originales, herramientas (`read`, `edit`, `shell`, `subagent`, etc.), conexiones MCP, verificación automática de errores de código (LSP), catálogo `models.dev` y sistema de deshacer sombra. |

### 1.3 Compilación y pruebas en Windows sin fricciones

Para que cada versión nueva se compile y abra en Windows con un doble clic y sin sorpresas:

- **Cadena de compilación oficial verificada:** **Herdr Gen 2** se compila con **Rust `1.95.0` (Edition 2024)** y **Zig `0.16.0`**, mientras que **ArcCode** (OpenCode) usa **Bun + Turborepo**. Antes de aplicar cambios grandes, validaremos en la Etapa 1 que la compilación completa funcione limpia en Windows x64.
- **Empaquetado completo en la misma carpeta:** **ARCapp** localizará automáticamente su motor `herdr-core.exe` acompañado de su propia carpeta **`conpty\`** (`conpty.dll` + `OpenConsole.exe`). Esto es fundamental en Windows porque la consola tradicional del sistema recorta atajos de teclado modernos y provoca bloqueos visuales en terminales interactivas.
- **Utilidades y cero parpadeos negros:** Verificaremos que `sh` esté disponible en el sistema (por ejemplo el que incluye Git for Windows, necesario para comandos entrecomillados de `herdr-core` en Windows) y nos aseguraremos de que todos los comandos auxiliares en segundo plano (como `git.exe`) se ejecuten en modo oculto (`CREATE_NO_WINDOW`) para que nunca parpadeen ventanas negras en tu pantalla.
- **Respeto a tu PowerShell y tus cuentas:** Las pestañas normales de terminal seguirán abriendo tu PowerShell habitual (`pwsh.exe` si lo tienes instalado, o `powershell.exe`, nunca `cmd.exe`), conservando tu `$PROFILE` y tu entorno tal como están. Jamás vaciaremos las variables del sistema ni inyectaremos claves o redirecciones de API en tus terminales normales ni en otros agentes (`claude`, `codex`, `gemini`, `agy`), de modo que tus inicios de sesión personales nunca sufran errores `401`.

### 1.4 Continuidad total, arranque directo y red de seguridad

1. **Continuidad al cerrar y reabrir (cero pérdidas):** Herdr Gen 2 separa la ventana visual del proceso que sostiene las terminales en segundo plano. Si cierras **ARCapp** —incluso por accidente— tus agentes y terminales siguen funcionando en segundo plano; al volver a abrirla (~1 segundo), todo reaparece exactamente donde lo dejaste, sin recargar ni perder el hilo. Además, mientras haya agentes trabajando, **ARCapp** avisará a Windows (`SetThreadExecutionState`) para que el equipo no se suspenda a mitad de una tarea.
2. **Arranque directo en ArcCode:** La primera vez que entras, o cada vez que abres o inicias un proyecto, **ARCapp** abre directamente **ArcCode** en la carpeta elegida con su configuración aislada, sin pantallas bloqueantes ni configuraciones manuales previas.
3. **Entorno seguro opcional (sandbox práctico en Windows):** Al iniciar un proyecto, podrás elegir si trabajar directamente o en un **entorno seguro**. Para lograrlo sin romper las herramientas de Windows, **ARCapp** creará una **copia de trabajo aislada** (mediante ramas/carpetas de trabajo `worktree` separadas de tus archivos reales) combinada con reglas claras de permiso y revisión antes de aplicar cambios. *(Descartamos deliberadamente `AppContainer` de Windows porque bloquea las herramientas de desarrollo del usuario y rompe el acceso al llavero seguro).*
4. **Deshacer seguro en cualquier momento:** **ArcCode** utiliza el historial sombra de OpenCode, que guarda puntos de restauración en una carpeta aparte **fuera de tu proyecto** (con protección automática para nunca intentar respaldar todo el disco ni tu carpeta personal). Así podrás volver atrás (`/undo`) o rehacer (`/redo`) de forma limpia sin ensuciar tus archivos.
5. **Parada de Emergencia inmediata:** Tendrás siempre a la vista un botón de **Parada de Emergencia** (y un atajo seguro) que detiene al instante todos los agentes activos y sus procesos hijos usando grupos de procesos nativos de Windows (`Job Objects`) más una limpieza adicional del árbol de procesos y cierre inmediato de cualquier solicitud de permiso pendiente, evitando que queden tareas colgadas en segundo plano.

---

## 2. Cómo encajarán todas las funciones dentro de ArcCode sin rehacer la interfaz

### 2.1 Catálogo visual de proveedores y combos (fiel a tu boceto)

El catálogo se abrirá desde **ArcCode** como una vista dedicada con el diseño exacto de tu boceto **`Catálogo de Proveedores y Combos — ArcCode`**:

- **Barra superior:**
  - Campo de texto **`Nombre del combo`** (por ejemplo, `Mi Combo Orquestador`).
  - Selector de rol entre **`Orquestador`** (quien planifica, coordina y decide) y **`Normal (Obreros)`** (quienes ejecutan las tareas en paralelo).
  - Subtítulo con indicador de **`Rotación revólver activa`** y botón principal **`Guardar Combo`**.
- **Columnas por proveedor (desplazables horizontalmente):**
  - Cada proveedor conectado aparece en su propia columna ordenada (`Google AI Studio`, `OpenRouter`, `Cerebras`, `Groq`, etc.) con su punto verde de estado y su botón individual de **refresco (`↻`)**.
- **Claves desplegables en cada columna:**
  - La clave activa aparece desplegada (por ejemplo, `1ra API · Activa (Revólver 1/3)`), mientras que las claves adicionales aparecen plegadas debajo (`2da API · Respaldo`, `3ra API · Respaldo`) mostrando una insignia verde con el número de modelos operativos (`3 ✓`, `2 ✓`, `1 ✓`) para mantener la vista limpia.
  - Al pie de cada columna figura el botón **`+ Agregar API`** para añadir más claves del mismo proveedor.
- **Lista de modelos dentro de cada clave:**
  - Cada fila muestra una **casilla de verificación**, una **estrella de favorito (`★`)**, el nombre del modelo y, a la derecha, un punto verde con el tiempo de respuesta medido (`1.1s`, `0.7s`, `0.4s`).
  - Los modelos que no contestaron a tiempo bajan automáticamente al final en gris atenuado con la etiqueta **`· Sin respuesta (>20s)`**.
- **Aviso automático de modelo repetido:**
  - Si marcas un modelo que ya forma parte de otro combo (como `qwen-3-coder:free` en el boceto), aparece inmediatamente una alerta ámbar en línea indicando en qué combo ya está: **`"Modelo repetido: ya está en el combo Obreros Rápidos"`**, con dos botones claros: **`Agregar igual`** y **`Cancelar`**.
- **Barra inferior de resumen y guardado:**
  - A la izquierda, el contador en vivo (`4 modelos seleccionados · 3 proveedores · Rotación revólver activa`).
  - A la derecha, el selector **`Pensamiento: Medio ▾`** junto a los botones **`Cancelar`** y **`Guardar Combo`**.

### 2.2 Proveedores gratuitos 2026 seguros, claves protegidas y efecto "cartucho de revólver"

#### Catálogo verificado de proveedores gratuitos 2026

En lugar de incluir servicios caídos o que ahora exigen pago, **ArcCode** priorizará únicamente proveedores gratuitos verificados y estables:

| Prioridad | Proveedor | Qué aporta y límites verificados | Uso recomendado en ArcCode |
| --- | --- | --- | --- |
| **Principal** | **Google AI Studio (Gemini API)** | Muy fiable con herramientas complejas; contexto amplio (128K–1M+); Flash ~10–15 req/min y ~250K tok/min; Pro ~5 req/min y 25–100 req/día *(aviso: el plan gratuito usa los textos para mejorar sus productos)*. | Excelente para **Orquestador** y tareas que requieren mucho contexto. |
| **Principal** | **OpenRouter (`:free`)** | 20 req/min; 50 req/día en cuentas nuevas (<$10) o 1,000 req/día con $10+ acumulados (límite global por cuenta); ofrece consulta oficial de cuota restante y tokens exactos. | Gran variedad de modelos gratuitos (`deepseek-r1:free`, `qwen-3-coder:free`, `openrouter/free`). |
| **Principal** | **Cerebras (Free Trial)** | Sin tarjeta; altísima velocidad (1,850–3,000+ tok/s); hasta 14,400 req/día y 1M tokens/día. | Ideal para **Obreros rápidos** (con validación estricta del formato de herramientas). |
| **Principal (tareas ligeras)** | **Groq (Free Tier)** | Sin tarjeta; muy rápido (300–500+ tok/s), pero con **tope de 8,000 tokens/min** que se llena enseguida en chats largos. | Reservado para **tareas cortas y ligeras** para evitar bloqueos por límite. |
| **Secundario opcional** | **NVIDIA NIM, Mistral / Codestral, SambaNova, Ollama local** | Activos con restricciones específicas: Mistral exige **1 petición por segundo** (limita paralelismo y su plan Experiment entrena con datos); NIM es sensible a ráfagas; Ollama depende de tu equipo (fiable con herramientas desde modelos ≥32B). | Respaldo adicional o trabajo 100% sin conexión (Ollama). |
| **Excluidos** | **GitHub Models, Chutes.ai, Hugging Face Inference** | **Retirados o solo de pago** en 2026 (GitHub Models migró a planes de pago; Chutes.ai exige suscripción y sus rutas `:free` fallan mucho; Hugging Face devuelve error `402` sin créditos). | **No se incluyen** como gratuitos para evitar frustraciones. |

#### Seguridad de claves, prueba de 20 segundos y refresco por proveedor

- **Claves blindadas en Windows:** Todas las claves API se guardarán exclusivamente en el **llavero seguro de Windows (Windows Credential Manager)** —usando **una entrada separada por clave** para no superar el límite de ~2,560 bytes por registro en Windows—. Nunca habrá claves en texto plano en disco, nunca se escribirán en el archivo `docs.json` de Herdr (que no va cifrado) y cualquier clave se ocultará automáticamente en pantalla y registros.
- **Prueba rápida de 20 segundos al agregar clave:** Al conectar una clave nueva, **ArcCode** envía una comprobación ligera con un tope estricto de **20 segundos** por modelo. Los modelos que responden pasan a **verde** con su latencia y suben al principio; los que superan los 20 segundos se atenúan al fondo como `Sin respuesta (>20s)`.
- **Refresco individual (`↻`):** Al pulsar el botón de refrescar de una columna, se vuelven a comprobar **todas las claves de ese proveedor a la vez** y se sincronizan los modelos recién publicados desde el catálogo oficial de OpenCode (`models.dev`), eliminando automáticamente modelos obsoletos para que nunca queden "modelos fantasma".

#### Cómo encaja el efecto "cartucho de revólver" sin romper OpenCode

Ni OpenCode ni las demás herramientas de terminal permiten cambiar de clave o de modelo en mitad de una respuesta por sí solos. Para resolverlo sin tocar el núcleo visual de OpenCode, colocaremos un **motor ligero de enrutamiento local justo debajo de ArcCode** (tomando únicamente las funciones selectas de rotación, cuota y recuperación, sin copiar todo OmniRoute):

```mermaid
flowchart TD
    A["ArcCode envía un turno al modelo elegido"] --> B["Motor Revólver: intenta 1ra clave del proveedor"]
    B -->|"Responde bien"| OK["Respuesta entregada sin interrupción"]
    B -->|"Límite 429 o tiempo agotado"| C["Gira el tambor: intenta 2da y 3ra clave del MISMO proveedor y MISMO modelo"]
    C -->|"Una clave responde"| OK
    C -->|"Todas las claves de ese modelo fallan o enfrían"| D["Salta al siguiente modelo disponible del Combo"]
    D -->|"Responde bien"| OK
    D -->|"Todo el combo agotado"| E["Aviso claro en pantalla sin perder la conversación"]
```

Este enrutador incluirá **protecciones probadas** para evitar los fallos más habituales de otros enrutadores:
- **Nunca reintentar si tú cancelaste** (distingue cancelación `HTTP 499` de un fallo real del proveedor).
- **Separar cuota llena (`429`) de clave inválida (`401/403`):** Una clave agotada entra en un enfriamiento corto con tope (nunca bloqueos eternos de días) y se reabre gradualmente; una clave inválida se marca para revisión sin desperdiciar intentos.
- **Detectar errores escondidos en respuestas aparentemente correctas (`200 OK`)** y evitar volver a intentar una clave ya marcada como caída dentro del mismo ciclo.
- **Mantener viva la conexión mientras el modelo piensa** (pulsos ligeros durante el razonamiento) y **mantener estable el identificador de sesión** para no romper la caché de contexto ni encarecer/ralentizar el turno.

### 2.3 Orquestación inteligente, paquetes reutilizables y nivel de pensamiento

- **Paquetes de trabajo reutilizables:** Para no elegir modelos en cada sesión, podrás guardar **paquetes** con nombre propio que agrupan: **1 combo Orquestador** + **tus combos de Obreros** + el **nivel de pensamiento** preferido.
- **Reparto inteligente entre claves y proveedores (sin choques) sobre servidor compartido:** Por defecto, cuando el orquestador lance varios agentes obreros en paralelo, usará un **servidor compartido de ArcCode con subagentes aislados** para cuidar la RAM (~760 MB por proceso separado), garantizando dos condiciones obligatorias:
  1. Todos los obreros en paralelo siguen siendo **visibles y controlables dentro de ARCapp/Herdr** (panel de agentes, estado en vivo y Parada de Emergencia).
  2. Cada obrero paralelo recibe **claves y proveedores distintos** según las reglas del orquestador (priorizando calidad sin quemar la misma cuota por minuto a la vez) y coordina el acceso a los archivos para que dos obreros no modifiquen el mismo archivo al mismo tiempo.
- **Colaboración con tus otros agentes:** Si ya tienes instalados agentes externos en tu Windows (`claude`, `codex`, `gemini`, `agy`, etc.), **ARCapp** y el orquestador pueden convivir y colaborar con ellos usando sus modos estándar, sin modificar jamás sus ajustes ni credenciales.
- **Nivel de pensamiento ajustable con degradación silenciosa:** Tú eliges el nivel base de pensamiento (por ejemplo *Bajo*, *Medio* o *Alto*) y el orquestador puede subirlo o bajarlo para cada obrero según la dificultad de su subtarea. Si a un obrero le toca un modelo gratuito que no soporta ajuste de pensamiento, **ArcCode** simplemente omite ese parámetro y sigue trabajando con normalidad, sin errores.

### 2.4 Barra accesible con ratón en ArcCode (pensada para no programadores)

Añadiremos una barra clara e interactiva en la parte inferior de **ArcCode** (sobre la interfaz oficial de OpenCode), manteniendo intactos **todos los atajos de teclado originales** y evitando cualquier combinación reservada por Windows o que choque con `AltGr` en teclados en español/LATAM.

Mostrará **únicamente controles conectados a funciones reales de ARCapp/ArcCode** siguiendo la disposición de tus 5 capturas de referencia *(excluyendo explícitamente opciones ajenas como Drive y cualquier aviso de planes de pago o mejora tipo "Upgrade to AI Ultra")*:

1. **Botón `+` (*Añadir contexto*) y ventana rápida `/` de comandos:**
   - **Menú `+` (*Añadir contexto*):** lista vertical con `Archivos`, `Carpeta`, `Menciones (@)` y `Acciones (/)` (únicamente opciones locales reales).
   - **Menú `/` de comandos:** lista vertical con icono, nombre del comando y descripción breve (`compact`, `plan`, `grill-me`, prompts MCP activos, etc.), sin alterar el flujo con teclado.
2. **Selector rápido de Modelo / Combo / Paquete (izquierda de la barra):** Despliega la lista de modelos, combos y paquetes con botón superior de refresco (`↻`), flecha lateral (`>`) para ajustar el **nivel de pensamiento** y marca de verificación (`✓`) en la opción activa, además de acceso directo al Catálogo y vista de uso real.
3. **Selector de escudo (*Permisos locales*, 3 modos en 1 clic):**
   - **Solicitar revisión:** ejecuta en entorno seguro y pide confirmación antes de operaciones sensibles.
   - **Automático:** decide y ejecuta automáticamente manteniendo respaldos `/undo` y la Parada de Emergencia.
   - **Sin restricciones:** ejecuta comandos sin restricciones cuando ya apruebas la tarea.
4. **Anillo de contexto (*Ventana de contexto* y uso):** Despliega el porcentaje usado (`% usado`), barra visual de progreso y desglose exacto (`Instrucciones y herramientas`, `Conversación`, `Libre`), protegido con reserva automática de seguridad y compactación en dos pasos que guarda salidas muy largas fuera de la memoria activa para evitar fugas de RAM y sin perder el nivel de pensamiento al compactar; debajo muestra el uso/cuota real y gasto aproximado (`$0` en modelos gratuitos) de tus proveedores gratuitos conectados.
5. **Botón de micrófono a la derecha (voz local con consumo CERO en reposo):**
   - Mientras no estés hablando, **no hay ningún proceso de voz ni grabación en marcha**: **0% CPU, 0 MB RAM y 0% GPU**.
   - Al pulsar el micrófono, se abre la captura de Windows bajo demanda, se nivela el volumen automáticamente (evitando silencios o alucinaciones en micrófonos bajos de portátil), se filtra el ruido ambiental (`RNNoise`), se detecta tu voz con margen inicial y final para no cortar las primeras palabras, y un subproceso local **`whisper.cpp`** (modelo `small` optimizado de ~190–264 MB en disco, excelente con español mezclado con términos técnicos en inglés, con opción de modelo `large-v3-turbo` para mayor precisión) convierte tu voz en texto y se cierra al instante, devolviendo a Windows el **100% de la RAM**. Si Windows tiene bloqueado el permiso de micrófono, **ArcCode** te avisará con un enlace directo al ajuste de privacidad.

### 2.5 Memoria persistente por proyecto (estilo Engram) y flujo Gentle dentro de ArcCode

- **Memoria propia por proyecto, separada del chat y fuera de tu carpeta:**
  - Cada proyecto dispondrá de su propia base de memoria rápida (motor local ligero SQLite con búsqueda de texto completo, conectado a **ArcCode** vía MCP), totalmente separada del historial temporal de conversación para que los chats sigan siendo rápidos y ahorren tokens.
  - Se guardará **exclusivamente fuera de la carpeta del proyecto** (dentro del directorio de datos propio de **ArcCode**, con su propia carpeta temporal de SQLite en Windows) y **nunca ejecutará `engram sync`**, garantizando **cero archivos `.engram/`** dentro de tus proyectos.
  - **Actualización con criterio:** No guardará cada mensaje sin filtro. Solo el **orquestador** guardará recuerdos útiles y estructurados (decisiones, arquitectura, errores resueltos y preferencias), actualizando las fichas existentes por tema para evitar duplicados. Al recordar, consultará primero un índice muy ligero (~100 tokens por ficha) y solo abrirá el detalle completo si realmente lo necesita.
- **Flujo de trabajo guiado estilo Gentle dentro de ArcCode:**
  - **De directo a estructurado según la tarea:** Para cambios claros y acotados actúa directamente; para tareas complejas escala automáticamente a fases ordenadas (explorar -> proponer/especificar -> diseñar -> dividir en tareas -> aplicar -> verificar con pruebas reales).
  - **`/grill-me` paso a paso:** Antes de un cambio importante, puedes pedirle que te haga una entrevista breve **de una pregunta a la vez** (siempre con una opción recomendada y revisando primero tu proyecto para no preguntar obviedades).
  - **Habilidades bajo demanda sin relleno:** Las guías especializadas solo se cargan cuando la tarea las pide, sin saturar la memoria del modelo.
  - **Perfil congelado por sesión:** Una vez iniciada una sesión, sus reglas, modelo y permisos quedan fijos para esa sesión aunque cambies tus preferencias globales en otra ventana.

---

## 3. Plan de trabajo por etapas cortas y comprobables

Cada etapa está pensada para ser corta, segura y verificable por ti mismo abriendo **ARCapp** en Windows antes de pasar a la siguiente.

| Etapa | Enfoque principal | Dependencias |
| --- | --- | --- |
| **Etapa 1** | Base **ARCapp** limpia en Windows (compilación oficial, cero telemetría, sin `win98`, continuidad y compatibilidad comunitaria) | Ninguna |
| **Etapa 2** | Arranque directo en **ArcCode** aislado (sin tocar tu OpenCode/PowerShell) + Deshacer y Parada de Emergencia | Etapa 1 |
| **Etapa 3** | Llavero seguro de Windows + Motor **Revólver** + Prueba rápida de 20 s y refresco por proveedor | Etapa 2 |
| **Etapa 4** | **Catálogo visual de Proveedores y Combos** (fiel al boceto, alerta de repetidos y roles Orquestador/Normal) | Etapa 3 |
| **Etapa 5** | **Barra accesible con ratón** en ArcCode (acciones `/` y `@`, selector rápido, permisos en 1 clic y barra de contexto/tokens) | Etapas 2 y 4 |
| **Etapa 6** | **Orquestación inteligente**, paquetes reutilizables, reparto entre claves/proveedores, entorno seguro opcional y nivel de pensamiento | Etapas 4 y 5 |
| **Etapa 7** | **Memoria persistente por proyecto** (fuera de tu carpeta) y **flujo Gentle** (`/grill-me`, planificación y habilidades bajo demanda) | Etapas 2 y 6 |
| **Etapa 8** | **Entrada por voz local (consumo cero en reposo)** + verificación final integral en Windows | Etapa 5 |

---

### Etapa 1 — Base limpia de ARCapp en Windows (Herdr Gen 2 oficial)
- **Qué se construye:** Preparación de la cadena de compilación en Windows x64 (`Rust 1.95` + `Zig 0.16`), compilación limpia de **ARCapp** (`herdr-app` + `herdr-core` + `conpty\`), eliminación desde código fuente de las fuentes `win98` (`CC-BY-SA-3.0`), desactivación triple de telemetría y actualizador de terceros, supresión de la pantalla inicial de bienvenida, y canal interno propio de Windows para no chocar con Herdr normal.
- **Piezas que se tocan:** Únicamente la capa mínima de arranque, marca y empaquetado de **ARCapp** (dejando intacta la interfaz y el sistema de plugins/mods/layouts/temas comunitarios).
- **Cómo lo compruebas tú mismo abriendo ARCapp en Windows:**
  1. Haces doble clic en **ARCapp** y abre directo en ~1–2 segundos **sin pantalla de bienvenida ni errores**.
  2. Compruebas que tu PowerShell en una pestaña normal conserva tu `$PROFILE` habitual y que no existe ninguna carpeta `win98` ni tráfico de telemetría.
  3. Dejas un comando corriendo en una pestaña, cierras la ventana de **ARCapp** y la vuelves a abrir: **la sesión sigue exactamente donde la dejaste**.
  4. Cargas un tema o layout comunitario de Herdr y confirmas que se aplica sin errores.

### Etapa 2 — Arranque directo en ArcCode aislado + Red de seguridad básica
- **Qué se construye:** Integración de **OpenCode oficial (`v2.5.1`)** como **ArcCode** con aislamiento total de configuración y datos, arranque directo en **ArcCode** al abrir **ARCapp** o iniciar un proyecto, eliminación de parpadeos negros de `git.exe`, verificación del deshacer sombra (`/undo`) y botón de **Parada de Emergencia** en **ARCapp**.
- **Piezas que se tocan:** Lanzador inicial de proyectos de **ARCapp**, variables de aislamiento exclusivas de los paneles de **ArcCode**, y módulo nativo de **Parada de Emergencia** con limpieza de procesos hijos y permisos pendientes.
- **Cómo lo compruebas tú mismo abriendo ARCapp en Windows:**
  1. Abres **ARCapp** (o seleccionas una carpeta de proyecto) y entra **directamente a ArcCode**.
  2. Abres tu terminal habitual de Windows fuera de ARCapp y compruebas que tu **OpenCode personal**, tus cuentas y tus otros CLIs siguen intactos.
  3. Pruebas un cambio pequeño y ejecutas `/undo` para confirmar que se revierte limpiamente sin dejar archivos extra dentro de tu proyecto.
  4. Lanzas una tarea larga y pulsas **Parada de Emergencia**: todos los agentes y procesos hijos se detienen al instante sin dejar procesos huérfanos en el Administrador de Tareas.

### Etapa 3 — Claves blindadas en Windows, prueba rápida de 20 s y motor Revólver
- **Qué se construye:** Guardado de claves API en el **llavero seguro de Windows** (una entrada por clave, cero texto plano, ocultación automática en registros), prueba rápida de 20 segundos al añadir clave, botón de refresco individual por proveedor con actualización del catálogo oficial (sin modelos fantasma) y el **motor ligero de enrutamiento Revólver** debajo de ArcCode con todas las protecciones anti-errores (`499`, `429`, `401/403`, errores en `200 OK`, caché estable).
- **Piezas que se tocan:** Servicio local de credenciales y enrutador ligero de proveedores acoplado a **ArcCode**.
- **Cómo lo compruebas tú mismo abriendo ARCapp en Windows:**
  1. Conectas 2 o más claves gratuitas de un proveedor (por ejemplo Google AI Studio u OpenRouter): ves en menos de 20 s qué modelos pasan a **verde** con su latencia y cuáles quedan abajo sin respuesta.
  2. Compruebas en la carpeta de datos de **ARCapp/ArcCode** que no existe ninguna clave escrita en texto plano.
  3. Simulas que la 1ra clave alcanza límite o falla a mitad de una consulta: **ArcCode** rota automáticamente a la 2da clave con el **mismo modelo** y, si todas las claves fallan, salta al siguiente modelo del combo sin cortar tu conversación.

### Etapa 4 — Catálogo visual de Proveedores y Combos (fiel al boceto)
- **Qué se construye:** Pantalla visual **`Catálogo de Proveedores y Combos — ArcCode`** idéntica al boceto: barra superior con nombre del combo y selector `Orquestador` / `Normal (Obreros)`, columnas por proveedor con botón `↻` y listas desplegables de claves (`1ra API · Activa`, `2da API · Respaldo`, `+ Agregar API`), estrellas de favoritos (`★`), latencias en verde, modelos `>20s` atenuados al final, **alerta en línea de modelo repetido** con `Agregar igual` y `Cancelar`, y pie con resumen y selector de `Pensamiento`.
- **Piezas que se tocan:** Vista de catálogo integrada en **ArcCode** conectada directamente al servicio de la Etapa 3.
- **Cómo lo compruebas tú mismo abriendo ARCapp en Windows:**
  1. Abres el catálogo desde **ArcCode** y navegas libremente entre columnas de proveedores, desplegando claves y marcando favoritos.
  2. Creas un combo **Orquestador** y un combo **Normal (Obreros)** mezclando modelos de distintos proveedores y claves.
  3. Intentas marcar en el segundo combo un modelo que ya usaste en el primero: aparece el **aviso ámbar en línea** indicando el nombre del otro combo y te permite elegir **Agregar igual** o **Cancelar**.

### Etapa 5 — Barra accesible con ratón en ArcCode (para no programadores)
- **Qué se construye:** Incorporación de los controles accesibles con ratón en la barra de **ArcCode** (manteniendo 100% intactos los atajos de teclado): ventana rápida de comandos y acciones (`/` y `@`), selector rápido de modelo/combo/paquete con pensamiento y refresco, selector de 3 modos de permisos en 1 clic, y barra de contexto/tokens/gasto aproximado con compactación segura protegida contra fugas de memoria.
- **Piezas que se tocan:** Barra interactiva en la interfaz oficial de **ArcCode** (`packages/tui`) conectada a los comandos, permisos y métricas reales de OpenCode.
- **Cómo lo compruebas tú mismo abriendo ARCapp en Windows:**
  1. Sin escribir ningún comando en el teclado, usas solo el ratón para adjuntar un archivo, abrir la ventana de acciones, cambiar el modo de permisos en 1 clic y elegir otro combo o nivel de pensamiento.
  2. Compruebas que la barra de contexto muestra en vivo los tokens usados, el espacio libre y el gasto aproximado (`$0` en modelos gratuitos), y que no aparece ninguna opción inventada ni avisos de suscripción.
  3. Verificas que los atajos de teclado originales de OpenCode (`/`, `@`, `Tab`, `Ctrl+X`, etc.) y las teclas de tu teclado en español (`AltGr`) siguen funcionando sin conflictos.

### Etapa 6 — Orquestación inteligente, paquetes reutilizables y entorno seguro opcional
- **Qué se construye:** Creación y carga de **paquetes de trabajo** (Orquestador + Obreros + Pensamiento), reparto inteligente de obreros en paralelo usando **claves y proveedores distintos** sin pisarse archivos, ajuste dinámico del nivel de pensamiento por tarea con degradación silenciosa en modelos que no lo admiten, opción de **entorno seguro (copia de trabajo aislada)** al abrir proyecto, y convivencia verificada con agentes externos instalados en tu Windows.
- **Piezas que se tocan:** Capa de coordinación de subagentes y paquetes en **ArcCode**, y diálogo de apertura de proyecto (modo directo vs entorno seguro) en **ARCapp**.
- **Cómo lo compruebas tú mismo abriendo ARCapp en Windows:**
  1. Guardas un paquete de trabajo y lo activas con 1 clic en un proyecto nuevo eligiendo **Entorno seguro**.
  2. Pides una tarea que divida trabajo en varios obreros en paralelo: observas que cada obrero usa claves/proveedores distintos, no se sobrescriben archivos entre sí, y si un modelo gratuito no soporta pensamiento, trabaja normalmente sin errores.
  3. Compruebas que tus archivos reales permanecen protegidos hasta que revisas y apruebas los cambios del entorno seguro.

### Etapa 7 — Memoria persistente por proyecto y flujo Gentle (`/grill-me`)
- **Qué se construye:** Integración de la memoria persistente individual por proyecto (motor local SQLite+FTS5 vía MCP, guardado **fuera de la carpeta del proyecto** y con `engram sync` deshabilitado), curación exclusiva por el orquestador con consulta progresiva en 3 pasos, flujo guiado estilo Gentle (directo en tareas simples / estructurado en tareas complejas), entrevista interactiva **`/grill-me`** (una pregunta a la vez con recomendación), habilidades bajo demanda sin relleno y congelación de perfil por sesión.
- **Piezas que se tocan:** Conector MCP de memoria aislada, reglas del orquestador y comandos/habilidades guiadas dentro de **ArcCode**.
- **Cómo lo compruebas tú mismo abriendo ARCapp en Windows:**
  1. Inicias `/grill-me` desde el menú con ratón o teclado y respondes paso a paso a preguntas concretas sobre tu proyecto antes de que se ejecute ningún cambio.
  2. Cierras la conversación y abres un chat nuevo en el mismo proyecto: el agente recuerda las decisiones clave de arquitectura sin tener que repetir el historial del chat.
  3. Revisas la carpeta de tu proyecto en el Explorador de Windows y confirmas que **no existe ninguna carpeta `.engram/` ni archivos basura** dentro de tu proyecto.

### Etapa 8 — Voz local con consumo cero en reposo y validación final en Windows
- **Qué se construye:** Botón de micrófono en la barra de **ArcCode** conectado a captura WASAPI bajo demanda, normalización automática de volumen, limpieza de ruido (`RNNoise`), detección de voz con margen anti-cortes y transcripción local mediante subproceso `whisper.cpp` (descarga guiada única del modelo `small` cuantizado, con opción de `large-v3-turbo`), aviso claro si falta permiso de micrófono en Windows, y batería final de pruebas de estabilidad en Windows 11.
- **Piezas que se tocan:** Módulo de voz local bajo demanda acoplado al botón de micrófono de **ArcCode**.
- **Cómo lo compruebas tú mismo abriendo ARCapp en Windows:**
  1. Con el micrófono apagado, miras el Administrador de Tareas: **0% CPU, 0 MB RAM y 0% GPU** usados por voz.
  2. Pulsas el micrófono, dictas una instrucción en español mezclando términos técnicos en inglés y sueltas: el texto aparece limpio en la entrada de **ArcCode** y el proceso de voz desaparece al instante liberando el 100% de su RAM.
  3. Si desactivas temporalmente el permiso de micrófono en Windows, compruebas que aparece un aviso amigable que te lleva directo a la configuración para habilitarlo.

---

## 4. Riesgos importantes y medidas preventivas antes de la Etapa 1

Antes de escribir la primera línea de código, dejamos identificados todos los riesgos reales verificados en `docs/research/` junto con la solución concreta que aplicaremos:

| Riesgo identificado | Por qué importa en Windows | Medida preventiva obligatoria |
| --- | --- | --- |
| **1. Cadena de compilación compleja en Windows** | Herdr Gen 2 requiere **Rust `1.95.0` (Edition 2024)** + **Zig `0.16.0`**, 8 adaptaciones internas de interfaz GPU, `conpty\` y `sh` en `PATH`. Un desajuste de compilador (MinGW vs MSVC) puede frenar el arranque. | Validar el compilado completo end-to-end como **primer paso de la Etapa 1**, empaquetar `conpty\` junto a `herdr-core.exe` y verificar `sh` (Git for Windows) automáticamente. |
| **2. Colisión con Herdr normal y regeneración de `win98`** | Herdr oficial usa por defecto la tubería `herdr-core-<usuario>-default.sock` y vuelve a extraer las fuentes `win98` (`CC-BY-SA-3.0`) en cada arranque aunque se borren del disco. | Asignar a **ARCapp** un nombre de canal interno propio y **eliminar las fuentes `win98` desde el código fuente/compilación**, nunca solo borrándolas tras instalar. |
| **3. Fallos conocidos en Windows de Herdr y OpenCode** | Existen errores documentados: `git.exe` puede parpadear ventanas negras; saltos de línea `CRLF`/`LF` afectan ediciones; algunos hijos de Git Bash pueden escapar de `Job Objects` (`#638`); permisos pendientes al cancelar pueden colgar subagentes (`#64073`); pegado multilínea falla en Codex (`#661`). | Forzar `CREATE_NO_WINDOW` en procesos auxiliares; normalizar `CRLF`/`LF` al editar; añadir limpieza explícita del árbol de procesos y cancelación determinista de permisos en la **Parada de Emergencia**; usar pausas seguras al enviar texto multilínea a otros CLIs. |
| **4. Consumo de RAM al lanzar varios agentes en paralelo** | **ARCapp** es muy ligera (~150–160 MB), pero cada PowerShell usa ~113 MB y cada instancia completa de OpenCode usa **~760 MB** en Windows (un equipo de 8–16 GB se saturaría si abrimos 6 copias independientes); además, errores antiguos de compactación llegaron a filtrar 20–70 GB de RAM. | Usar un **servidor compartido de ArcCode con subagentes aislados** para los obreros en paralelo en lugar de clonar procesos completos, mantener intactas las correcciones de liberación de memoria de OpenCode (`#14650`/`#16697`) y volcar salidas muy largas a disco temporal. |
| **5. Límites reales y privacidad de los planes gratuitos 2026** | Groq tiene techo de **8,000 tokens/min** (se bloquea en chats pesados); Mistral limita a **1 petición/seg**; OpenRouter limita a **50 req/día** globales en cuentas nuevas; y **Google AI Studio gratuito + Mistral Experiment** usan los textos enviados para mejorar sus modelos. | Clasificar Groq para obreros ligeros, respetar el ritmo de Mistral, leer cuotas reales donde existan, aplicar las defensas anti-fallos del motor Revólver y mostrar un **aviso claro de privacidad** en el catálogo para los proveedores gratuitos que entrenan con prompts. |
| **6. Límite del llavero de Windows y archivos sin cifrar** | Windows Credential Manager tiene un límite práctico de **~2,560 bytes por entrada**; además, `docs.json` de Herdr se guarda sin cifrar y los mods JS de Herdr no tienen aislamiento de seguridad. | Guardar **una entrada independiente en el llavero por cada clave API** (nunca todas juntas) y prohibir estrictamente que pase cualquier secreto por `docs.json`, textos de terminal o mods visuales. |
| **7. Micrófono, arranque en frío y descarga de modelo de voz** | Si Windows niega el permiso de micrófono, la captura falla o entrega silencio; el subproceso `whisper.cpp` (para garantizar 0 MB en reposo) tarda ~2–5 s en arrancar en frío y requiere descargar una sola vez ~200 MB de modelo. | Detectar permiso denegado o silencio total y mostrar acceso directo a `Privacidad del micrófono` de Windows; descargar el modelo solo la primera vez que el usuario activa la voz con barra de progreso clara. |
| **8. Contaminación del proyecto, fugas de perfil, atajos y marcas** | Ejecutar `engram sync` crea una carpeta `.engram/` dentro del proyecto del usuario; un mal manejo de entorno alteraría su OpenCode/CLIs personales; atajos como `Ctrl+Alt+letra` rompen `AltGr` en español; y las marcas Herdr/Gentle/Engram están reservadas. | Prohibir y deshabilitar `engram sync`; fijar rutas de datos de memoria y de **ArcCode** fuera del proyecto y aisladas del perfil personal del usuario; prohibir atajos reservados (`Win+*`, `Alt+Shift`, `Ctrl+Alt`, `Alt+F4`, `F10`, `F11`, `Ctrl+Shift+Esc`); y usar exclusivamente las marcas **ARCapp** y **ArcCode**. |

---

## 5. Decisiones aprobadas antes de la Etapa 1

1. **Cadena de compilación en Windows (Opción A):** Visual Studio 2022 Build Tools instalado en `D:\VSBuildTools` + **Zig `0.16.0`** portátil dentro del proyecto (`.local-tools\zig-0.16.0\`) + Rust `1.96.1` y `sh.exe` de Git for Windows.
2. **Barra accesible con ratón en ArcCode:** Diseño validado según las 5 capturas de referencia (menú `+` *Añadir contexto*, popover `/` de comandos, selector de modelo/combo/paquete con `↻` y nivel de pensamiento `>`, escudo de permisos de 3 modos, anillo de *Ventana de contexto* con uso real de proveedores gratuitos y micrófono a la derecha), mostrando **solo funciones reales de ARCapp/ArcCode** sin opciones externas ni avisos de planes de pago.
3. **Estrategia de obreros en paralelo:** Aprobado el **servidor compartido de ArcCode con subagentes aislados** por defecto para ahorrar RAM, garantizando visibilidad y control dentro de Herdr y reparto entre distintas claves y proveedores sin quemar la misma cuota a la vez.
4. **Control de ejecución:** Avance etapa por etapa con validación visual del usuario abriendo **ARCapp** en Windows al cierre de cada etapa, manteniendo intactos `docs/research/`, `gemini-code-*.md` y toda configuración personal de OpenCode, PowerShell y Herdr.
