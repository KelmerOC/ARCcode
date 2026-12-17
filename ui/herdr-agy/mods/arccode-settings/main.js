import { View, div } from "gpui-kit";
import { Input, InputState, h_flex, v_flex } from "gpui-base";
import {
  appHome,
  checking,
  closeOverlay,
  readTextFile,
  run,
  setShared,
  shared,
  theme,
  window,
} from "herdr";

async function readSession() {
  try {
    const raw = await readTextFile(appHome() + "/arccode-session.json");
    if (!raw) return null;
    return JSON.parse(raw);
  } catch (_) {
    return null;
  }
}

export default class ArccodeSettings extends View {
  init(props, cx) {
    this.overlayId = props?.overlay || null;
    this.state = null;
    this.lastRev = "";
    this.section = "providers";
    this.selectedProvider = "openrouter";
    this.keyInput = InputState.new({ placeholder: "Pega tu clave API (se guarda en llavero del SO)..." });
    this.keyInput.set_masked(true);
    this.keyInput.on("submit", (_ev, cx) => this.saveKey(cx));

    if (checking()) return;
    this.refresh(cx);
    cx.timer.every(1500, (cx) => {
      if (checking() || window()?.visible === false) return;
      this.refresh(cx);
    });
  }

  async close(_cx) {
    if (this.keyInput) {
      this.keyInput.release();
    }
  }

  refresh(cx) {
    cx.spawn(async (cx) => {
      try {
        const sess = await readSession();
        if (!sess) return;
        const res = await fetch(sess.api_url + "/api/state", {
          headers: { Authorization: "Bearer " + sess.session_token },
        });
        if (res.ok) {
          this.state = await res.json();
          cx.notify();
        }
      } catch (_) {}
    });
  }

  callApi(cx, method, path, payload) {
    cx.spawn(async (cx) => {
      try {
        const sess = await readSession();
        if (!sess) return;
        const res = await fetch(sess.api_url + path, {
          method,
          headers: {
            Authorization: "Bearer " + sess.session_token,
            "Content-Type": "application/json",
          },
          body: payload !== undefined ? JSON.stringify(payload) : undefined,
        });
        if (res.ok) {
          this.state = await res.json();
          setShared("arccode.rev", String(Date.now()));
          cx.notify();
        }
      } catch (_) {}
    });
  }

  saveKey(cx) {
    const val = (this.keyInput.value() || "").trim();
    if (!val) return;
    this.keyInput.set_value("");
    this.keyInput.blur();
    this.callApi(cx, "POST", "/api/providers/" + this.selectedProvider + "/key", {
      api_key: val,
    });
  }

  secTab(id, label, key, t) {
    const active = this.section === key;
    return div()
      .id(id)
      .px(12)
      .py(6)
      .rounded(8)
      .text_size(12)
      .font_medium()
      .cursor_pointer()
      .bg(active ? t.selected : t.surface)
      .text_color(active ? t.foreground : t.muted)
      .hover((st) => st.bg(active ? t.selected : t.hover))
      .on_click((_e, cx) => {
        this.section = key;
        cx.notify();
      })
      .child(label);
  }

  render(cx) {
    const rev = shared("arccode.rev") || "";
    if (!checking() && rev !== this.lastRev) {
      this.lastRev = rev;
      this.refresh(cx);
    }

    const t = theme();
    const s = this.state;
    const providers = s?.providers || [];
    const activeProv = providers.find((p) => p.provider_id === this.selectedProvider);
    const clis = s?.installed_clis || [];
    const exp = s?.experience_mode || "simplified";
    const darkTheme = shared("arccode.theme_mode") !== "light";

    return v_flex()
      .size_full()
      .bg(t.surface)
      .rounded(14)
      .p(22)
      .gap(16)
      .child(
        h_flex()
          .justify_between()
          .items_center()
          .child(
            div()
              .text_size(16)
              .font_semibold()
              .text_color(t.foreground)
              .child("Ajustes de ARCcode")
          )
          .child(
            div()
              .id("btn-close-settings")
              .px(10)
              .py(5)
              .rounded(8)
              .bg(t.raised)
              .hover((st) => st.bg(t.hover))
              .text_size(12)
              .text_color(t.muted)
              .cursor_pointer()
              .on_click(() => {
                if (this.overlayId) closeOverlay(this.overlayId);
              })
              .child("Cerrar")
          )
      )
      .child(
        h_flex()
          .gap(6)
          .child(this.secTab("sec-prov", "Proveedores y Claves", "providers", t))
          .child(this.secTab("sec-tools", "Herramientas Locales", "tools", t))
          .child(this.secTab("sec-look", "Apariencia y Modo", "look", t))
      )
      .when(this.section === "providers", (col) =>
        col
          .child(
            h_flex()
              .gap(6)
              .flex_wrap()
              .children(
                (providers.length
                  ? providers
                  : [
                      { provider_id: "openrouter", display_name: "OpenRouter", has_key: false },
                      { provider_id: "ai_studio", display_name: "Google AI Studio", has_key: false },
                      { provider_id: "cerebras", display_name: "Cerebras", has_key: false },
                      { provider_id: "ollama", display_name: "Ollama Local", has_key: true },
                    ]
                ).map((p) => {
                  const sel = p.provider_id === this.selectedProvider;
                  return div()
                    .id("set-prov-" + p.provider_id)
                    .px(10)
                    .py(6)
                    .rounded(8)
                    .text_size(12)
                    .cursor_pointer()
                    .bg(sel ? t.selected : t.raised)
                    .hover((st) => st.bg(t.hover))
                    .text_color(sel ? t.foreground : t.muted)
                    .on_click((_e, cx) => {
                      this.selectedProvider = p.provider_id;
                      cx.notify();
                    })
                    .child((p.has_key ? "● " : "○ ") + p.display_name);
                })
              )
          )
          .when(this.selectedProvider !== "ollama", (box) =>
            box
              .child(
                div()
                  .bg(t.raised)
                  .rounded(10)
                  .px(10)
                  .py(6)
                  .child(Input.new(this.keyInput))
              )
              .child(
                h_flex()
                  .gap(8)
                  .child(
                    div()
                      .id("set-save-key")
                      .px(14)
                      .py(8)
                      .rounded(9)
                      .bg(t.solid)
                      .text_color(t.solid_foreground)
                      .text_size(12)
                      .font_semibold()
                      .cursor_pointer()
                      .on_click((_e, cx) => this.saveKey(cx))
                      .child("Guardar en llavero")
                  )
                  .child(
                    div()
                      .id("set-del-key")
                      .px(12)
                      .py(8)
                      .rounded(9)
                      .bg(t.raised)
                      .hover((st) => st.bg(t.hover))
                      .text_color(t.muted)
                      .text_size(12)
                      .cursor_pointer()
                      .on_click((_e, cx) =>
                        this.callApi(
                          cx,
                          "DELETE",
                          "/api/providers/" + this.selectedProvider + "/key"
                        )
                      )
                      .child("Quitar clave")
                  )
              )
          )
          .child(
            h_flex()
              .gap(10)
              .items_center()
              .child(
                div()
                  .id("set-verify-20s")
                  .px(14)
                  .py(8)
                  .rounded(9)
                  .bg(t.raised)
                  .hover((st) => st.bg(t.hover))
                  .text_color(t.foreground)
                  .text_size(12)
                  .font_medium()
                  .cursor_pointer()
                  .on_click((_e, cx) =>
                    this.callApi(
                      cx,
                      "POST",
                      "/api/providers/" + this.selectedProvider + "/verify",
                      {}
                    )
                  )
                  .child(
                    activeProv?.verification?.in_progress
                      ? "Verificando (" +
                          activeProv.verification.checked +
                          "/" +
                          activeProv.verification.total +
                          ")..."
                      : "Verificar modelos gratis (20s)"
                  )
              )
          )
          .when(Boolean(activeProv), (info) =>
            info.child(
              v_flex()
                .p(12)
                .gap(4)
                .rounded(10)
                .bg(t.chrome)
                .child(
                  div()
                    .text_size(12)
                    .text_color(t.done)
                    .child(
                      "✓ " +
                        activeProv.verified_free_count +
                        " modelos gratis activos · ✕ " +
                        activeProv.degraded_count +
                        " no disponibles · " +
                        activeProv.paid_count +
                        " de pago ocultos"
                    )
                )
                .when(Boolean(activeProv.last_error), (errCol) =>
                  errCol.child(
                    div().text_size(11).text_color(t.blocked).child(activeProv.last_error)
                  )
                )
            )
          )
      )
      .when(this.section === "tools", (col) =>
        col
          .child(
            div()
              .text_size(12)
              .text_color(t.muted)
              .child(
                "CLIs detectados en tu entorno real de Windows (ARCcode respeta tus credenciales y configuración existentes):"
              )
          )
          .child(
            v_flex()
              .gap(6)
              .children(
                clis.map((c) =>
                  h_flex()
                    .px(12)
                    .py(9)
                    .rounded(9)
                    .bg(t.chrome)
                    .justify_between()
                    .items_center()
                    .child(
                      div()
                        .text_size(12)
                        .text_color(c.available ? t.foreground : t.dim)
                        .child(c.cli_id)
                    )
                    .child(
                      div()
                        .text_size(12)
                        .text_color(c.available ? t.done : t.dim)
                        .child(c.available ? "Listo" : "No instalado")
                    )
                )
              )
          )
      )
      .when(this.section === "look", (col) =>
        col
          .child(
            v_flex()
              .gap(10)
              .child(
                h_flex()
                  .p(12)
                  .rounded(10)
                  .bg(t.chrome)
                  .justify_between()
                  .items_center()
                  .child(div().text_size(12).text_color(t.foreground).child("Tema visual"))
                  .child(
                    div()
                      .id("set-toggle-theme")
                      .px(12)
                      .py(6)
                      .rounded(8)
                      .bg(t.raised)
                      .hover((st) => st.bg(t.hover))
                      .text_size(12)
                      .text_color(t.foreground)
                      .cursor_pointer()
                      .on_click(() => {
                        const nextMode = darkTheme ? "light" : "dark";
                        setShared("arccode.theme_mode", nextMode);
                        run("app.theme", {
                          name: nextMode === "light" ? "arccode-light" : "arccode-dark",
                        });
                      })
                      .child(darkTheme ? "Oscuro (cambiar a Claro)" : "Claro (cambiar a Oscuro)")
                  )
              )
              .child(
                h_flex()
                  .p(12)
                  .rounded(10)
                  .bg(t.chrome)
                  .justify_between()
                  .items_center()
                  .child(
                    div()
                      .text_size(12)
                      .text_color(t.foreground)
                      .child("Nivel de experiencia")
                  )
                  .child(
                    div()
                      .id("set-toggle-exp")
                      .px(12)
                      .py(6)
                      .rounded(8)
                      .bg(t.raised)
                      .hover((st) => st.bg(t.hover))
                      .text_size(12)
                      .text_color(t.foreground)
                      .cursor_pointer()
                      .on_click((_e, cx) => {
                        const next = exp === "engineering" ? "simplified" : "engineering";
                        if (next === "simplified") {
                          run("layout.hide", { id: "agy_right" });
                        } else {
                          run("layout.show", { id: "agy_right" });
                        }
                        this.callApi(cx, "POST", "/api/preferences", {
                          experience_mode: next,
                        });
                      })
                      .child(exp === "engineering" ? "Modo Ingeniería" : "Modo Simplificado")
                  )
              )
          )
      );
  }
}
