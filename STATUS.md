# STATUS.md — Estado actual del proyecto

> **Actualizado:** Tras completar y verificar la **Etapa 2** en Windows 11 x64.

## Etapas completadas
- [x] **Etapa 1 — Base limpia de ARCapp en Windows:** Compilación MSVC/Zig de `herdr-core v0.1.23` + `herdr-app v0.1.21` con `conpty\`, cero telemetría, actualizador externo desactivado, `win98` (`CC-BY-SA-3.0`) eliminado desde fuente, sin `frame-welcome`, canal `HC_SESSION=arcapp`, continuidad al cerrar/reabrir y compatibilidad comunitaria verificada (`patches/herdr-app-stage1.patch`).
- [x] **Etapa 2 — ArcCode aislado + arranque directo + red de seguridad:**
  - OpenCode `v2.5.1` compilado como `dist\arcapp\arccode-core.exe` (`opencode v2.5.1`) + wrapper de aislamiento `dist\arcapp\arccode.exe`.
  - Arranque automático y directo en **ArcCode** al abrir sin espacios previos o crear un espacio local (sin duplicados al reabrir).
  - Config y Shadow Git `/undo` aislados en `<ARCAPP_HOME>\arccode\` sin ensuciar el proyecto ni tocar `%USERPROFILE%\.config\opencode` / `.local\share\opencode`.
  - **Parada de Emergencia** (`arcapp.emergency_stop`, botón `Stop` y `Ctrl+Shift+Backspace`) verificada con `0` procesos huérfanos.

## Etapas pendientes
- [ ] **Etapa 3:** Llavero seguro de Windows + prueba rápida de 20 s + refresco por proveedor + motor Revólver.
- [ ] **Etapa 4:** Catálogo visual de Proveedores y Combos (fiel al boceto, alerta de repetidos y roles).
- [ ] **Etapa 5:** Barra accesible con ratón en ArcCode (menú `+`, popover `/`, selector rápido, permisos en 1 clic y ventana de contexto).
- [ ] **Etapa 6:** Orquestación inteligente, paquetes reutilizables, reparto entre claves/proveedores, entorno seguro opcional y pensamiento.
- [ ] **Etapa 7:** Memoria persistente por proyecto fuera de la carpeta + flujo Gentle (`/grill-me`).
- [ ] **Etapa 8:** Entrada por voz local con consumo cero en reposo (`whisper.cpp`) + validación final integral.

## Comando exacto para abrir y probar ARCapp + ArcCode
```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File d:\Test-repos\LlmCode\scripts\run-arcapp.ps1
```
*(Opcional para abrir directamente en un proyecto: agregar `-ProjectDir "C:\ruta\a\tu\proyecto"`).*
