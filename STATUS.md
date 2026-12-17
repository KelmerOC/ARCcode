# STATUS.md — Estado actual del proyecto

> **Actualizado:** Tras completar y verificar la **Etapa 4** (más doble `Esc` en `ARCapp` y concurrencia acotada en sonda) en Windows 11 x64.

## Etapas completadas
- [x] **Etapa 1 — Base limpia de ARCapp en Windows:** Compilación MSVC/Zig de `herdr-core v0.1.23` + `herdr-app v0.1.21` con `conpty\`, cero telemetría, actualizador externo desactivado, `win98` (`CC-BY-SA-3.0`) eliminado desde fuente, sin `frame-welcome`, canal `HC_SESSION=arcapp`, continuidad al cerrar/reabrir y compatibilidad comunitaria verificada (`patches/herdr-app-stage1.patch`).
- [x] **Etapa 2 — ArcCode aislado + arranque directo + red de seguridad:**
  - OpenCode `v2.5.1` compilado como `dist\arcapp\arccode-core.exe` (`opencode v2.5.1`) + wrapper de aislamiento `dist\arcapp\arccode.exe`.
  - Arranque automático y directo en **ArcCode** al abrir sin espacios previos o crear un espacio local.
  - Config y Shadow Git `/undo` aislados en `<ARCAPP_HOME>\arccode\` sin ensuciar el proyecto ni tocar `%USERPROFILE%\.config\opencode` / `.local\share\opencode`.
  - **Parada de Emergencia** (`arcapp.emergency_stop`, botón `Stop` y `Ctrl+Shift+Backspace`) verificada con `0` procesos huérfanos.
- [x] **Etapa 3 — Llavero seguro de Windows + Sonda 20 s + Refresco sin fantasmas + Motor Revólver (`tools/arccode-router/`):**
  - Ajuste de arranque y título: evitada la duplicación de espacios al cerrar/reabrir `ARCapp` y conservado el título `ArcCode` en pestaña y lista de agentes.
  - Guardado de claves API en **Windows Credential Manager** (una entrada individual <= 2,500 bytes por clave, cero texto plano en disco y redacción automática `[REDACTED]`).
  - Proveedores gratuitos 2026 verificados (`google`, `openrouter`, `cerebras`, `groq` + secundarios opcionales; `github-models`, `chutes` y `huggingface` excluidos) con aviso explícito de privacidad para planes gratuitos que entrenan con prompts.
  - Sonda rápida de **20 s** con ordenamiento favoritos/latencia verde arriba y descartados (`Sin respuesta (>20s)`) al fondo; refresco individual por proveedor sincronizado con `models.dev` y `opencode.json` (cero modelos fantasma).
  - Motor **Revólver** acoplado silenciosamente en `arccode.exe` con rotación multi-clave sobre el mismo modelo, salto al siguiente modelo del combo, detección de errores en `HTTP 200 OK`, cancelación `499` sin reintentos, separación `401/403` vs `429` (cooldown <= 900 s), keepalive SSE y caché de sesión estable.
- [x] **Etapa 4 — Catálogo visual de Proveedores y Combos + ajustes previos (`patches/herdr-app-stage4.patch`):**
  - **Doble `Esc` en `ARCapp`:** Corregido manejo de `CSI ?...9001 h/l`, liberación/repetición Kitty (`EVENT_TYPES`) y salida inmediata de `escape` en `upstream/herdr-app` sin afectar `AltGr` ni atajos; verificado en vivo interrumpiendo streaming de `ArcCode`.
  - **Concurrencia acotada en sonda (`tools/arccode-router/src/prober.rs`):** Límite e intervalo mínimo por proveedor para evitar falsos `429` al sondear claves gratuitas reales.
  - **Catálogo visual (`frame-catalog` + `catalog_bridge`):** Accesible con el botón `Catálogo` en barra de pestañas, paleta de comandos, atajo `Ctrl+Shift+M` y CLI `arccode catalog`. Cabecera (`Nombre del combo`, `Orquestador` / `Normal (Obreros)`, `Guardar Combo`), columnas horizontales por proveedor con refresco `↻` sin modelos fantasma, aviso de privacidad en planes gratuitos, desplegables por clave API + `+ Agregar API` protegido vía Windows Credential Manager (cero secretos en disco), favoritos `★` y latencias verdes arriba vs `>20s` atenuados abajo, alerta en línea de modelo repetido (`Agregar igual` / `Cancelar`) y pie con resumen en vivo + `Pensamiento` (`Bajo` / `Medio` / `Alto`) sincronizado bajo `ArcCode Revolver`.

## Etapas pendientes
- [ ] **Etapa 5:** Barra accesible con ratón en ArcCode (menú `+`, popover `/`, selector rápido, permisos en 1 clic y ventana de contexto).
- [ ] **Etapa 6:** Orquestación inteligente, paquetes reutilizables, reparto entre claves/proveedores, entorno seguro opcional y pensamiento.
- [ ] **Etapa 7:** Memoria persistente por proyecto fuera de la carpeta + flujo Gentle (`/grill-me`).
- [ ] **Etapa 8:** Entrada por voz local con consumo cero en reposo (`whisper.cpp`) + validación final integral.

## Comando exacto para abrir y probar ARCapp + ArcCode
```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File d:\Test-repos\LlmCode\scripts\run-arcapp.ps1
```
*(Opcional para abrir directamente en un proyecto: agregar `-ProjectDir "C:\ruta\a\tu\proyecto"`).*
