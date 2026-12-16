# Fase 0: Cimientos (`v0.0.0-foundation`)

> **Dependencias previas:** Ninguna (punto de arranque del desarrollo en código).  
> **Documento rector:** [`../plan_maestro_arccode.md`](../plan_maestro_arccode.md)  
> **Etiqueta Git de cierre:** `v0.0.0-foundation`

---

## 1. Objetivo
Establecer el workspace Rust `1.91+` con los 5 crates desacoplados, las fronteras estrictas de dependencia, el CI multiplataforma (Windows, macOS, Linux) y los contratos base (`schema_version`, traits de extensión y gobierno documental) sin inflar dependencias.

---

## 2. Alcance Completo
- Fijación de toolchain Rust **`1.91+`** en `rust-toolchain.toml` (MSRV requerido por `notify = "9.0.0"`).
- Creación de los esqueletos de los 5 crates:
  1. `arccode-core` (0 dependencias de UI, red, disco o SO)
  2. `arccode-runtime` (capa `src/platform/` aislada por target `cfg(windows)` / `cfg(unix)`)
  3. `arccode-storage`
  4. `arccode-voice` (feature opcional `voice`)
  5. `arccode-ui` (`iced 0.14.0`)
- Definición de contratos base y traits de extensión vacíos:
  - `ProviderAdapter`, `ExternalCliAdapter`, `ThemePack`, `InputTrigger`, `PanelSlot` (modularidad en compilación).
  - Cabecera estándar `"schema_version": 1` y estructura del migrador con copia `.bak` + preservación de `extra_fields`.
- Configuración de CI multi-SO (Windows 10/11, macOS 13+, Linux X11/Wayland) con verificación automática de fronteras (`cargo tree -e normal -p arccode-core`), `cargo clippy -- -D warnings`, MSRV `1.91+` y lista cerrada de crates según [`../../DECISIONS.md`](../../DECISIONS.md).
- Sincronización inicial de [`../../AGENTS.md`](../../AGENTS.md), [`../../STATUS.md`](../../STATUS.md) y [`../../DECISIONS.md`](../../DECISIONS.md).

---

## 3. Estructura y Módulos Esperados (solo referencia de planificación)
- `rust-toolchain.toml` y `Cargo.toml` (workspace con versiones exactas cerradas de `ADR-003`).
- `crates/arccode-core/src/{lib.rs, schema.rs, traits.rs}`
- `crates/arccode-runtime/src/{lib.rs, platform/mod.rs}`
- `crates/arccode-storage/src/lib.rs`
- `crates/arccode-voice/src/lib.rs`
- `crates/arccode-ui/src/lib.rs`
- `.github/workflows/ci.yml` (Win/macOS/Linux + checks de frontera y MSRV).

---

## 4. Espacios Listos para Crecer
- Fronteras unidireccionales estrictas entre crates.
- Traits base vacíos listos para implementarse en Fases 1–4 sin tocar el núcleo.
- Pipeline CI listo para bloquear dependencias no aprobadas o fugas de I/O en `arccode-core`.

---

## 5. Comprobaciones Prácticas de Cierre (DoD)
- [ ] `cargo check --workspace --all-targets` pasa en Windows, macOS y Linux.
- [ ] `cargo test --workspace` y `cargo clippy --workspace --all-targets -- -D warnings` pasan sin errores ni warnings.
- [ ] `cargo tree -e normal -p arccode-core` confirma **0 dependencias** de UI (`iced`), red, disco o `windows-sys`/`libc`.
- [ ] CI verifica MSRV `1.91+` y lista cerrada de crates contra `DECISIONS.md`.
- [ ] `STATUS.md` actualizado en el mismo commit de cierre y tag **`v0.0.0-foundation`** creado sobre `main` verde.
