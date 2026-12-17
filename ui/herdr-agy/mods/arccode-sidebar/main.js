import { View, div } from "gpui-kit";
import { Input, InputState, h_flex, v_flex } from "gpui-base";
import { appHome, checking, readTextFile, setShared, shared, theme, window } from "herdr";

async function readSession() {
  try {
    const raw = await readTextFile(appHome() + "/arccode-session.json");
    if (!raw) return null;
    return JSON.parse(raw);
  } catch (_) {
    return null;
  }
}

export default class ArccodeSidebar extends View {
  init(_props, cx) {
    this.state = null;
    this.lastRev = "";
    this.selectedProvider = "openrouter";
    this.showKeys = true;
    this.keyInput = InputState.new({ placeholder: "Pegar clave API..." });
    this.keyInput.set_masked(true);
    this.keyInput.on("submit", (_ev, cx) => this.saveKey(cx));

    if (checking()) return;
    this.refresh(cx);
    cx.timer.every(2000, (cx) => {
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

  render(cx) {
    const rev = shared("arccode.rev") || "";
    if (!checking() && rev !== this.lastRev) {
      this.lastRev = rev;
      this.refresh(cx);
    }

    const t = theme();
    const s = this.state;
    const threads = s?.threads || [
      { id: "default", title: "Conversación principal", work_mode: "build" },
    ];
    const activeTid = s?.active_thread_id || "default";
    const providers = s?.providers || [];
    const activeProv = providers.find((p) => p.provider_id === this.selectedProvider);
    const clis = s?.installed_clis || [];

    return v_flex()
      .size_full()
      .bg(t.chrome)
      .p(10)
      .gap(10)
      .overflow_y_scrollbar()
      .child(
        h_flex()
          .justify_between()
          .items_center()
          .child(div().text_size(12).font_semibold().text_color(t.muted).child("CONVERSACIONES"))
          .child(
            div()
              .id("btn-new-thread")
              .px(8)
              .py(3)
              .rounded(5)
              .bg(t.solid)
              .text_color(t.solid_foreground)
              .text_size(11)
              .font_medium()
              .cursor_pointer()
              .on_click((_e, cx) => this.callApi(cx, "POST", "/api/threads", {}))
              .child("+ Nueva")
          )
      )
      .child(
        v_flex()
          .gap(4)
          .children(
            threads.map((th) =>
              h_flex()
                .id("th-" + th.id)
                .px(8)
                .py(6)
                .rounded(6)
                .bg(th.id === activeTid ? t.selected : t.surface)
                .border(1)
                .border_color(th.id === activeTid ? t.accent : t.border)
                .cursor_pointer()
                .justify_between()
                .on_click((_e, cx) =>
                  this.callApi(cx, "POST", "/api/threads/" + th.id + "/select", {})
                )
                .child(
                  div()
                    .text_size(12)
                    .text_color(th.id === activeTid ? t.foreground : t.muted)
                    .truncate()
                    .child(th.title)
                )
                .child(
                  div()
                    .text_size(10)
                    .text_color(t.dim)
                    .child(th.work_mode === "plan" ? "Plan" : "Build")
                )
            )
          )
      )
      .child(
        v_flex()
          .gap(6)
          .p(8)
          .rounded(8)
          .bg(t.surface)
          .border(1)
          .border_color(t.border)
          .child(
            h_flex()
              .justify_between()
              .items_center()
              .child(
                div().text_size(12).font_semibold().text_color(t.foreground).child("Proveedores Gratis")
              )
              .child(
                div()
                  .id("toggle-keys")
                  .text_size(11)
                  .text_color(t.accent)
                  .cursor_pointer()
                  .on_click((_e, cx) => {
                    this.showKeys = !this.showKeys;
                    cx.notify();
                  })
                  .child(this.showKeys ? "Ocultar" : "Abrir")
              )
          )
          .when(this.showKeys, (col) =>
            col
              .child(
                h_flex()
                  .gap(4)
                  .flex_wrap()
                  .children(
                    (providers.length
                      ? providers
                      : [
                          { provider_id: "openrouter", display_name: "OpenRouter", has_key: false },
                          { provider_id: "ai_studio", display_name: "AI Studio", has_key: false },
                          { provider_id: "cerebras", display_name: "Cerebras", has_key: false },
                          { provider_id: "ollama", display_name: "Ollama", has_key: true },
                        ]
                    ).map((p) => {
                      const sel = p.provider_id === this.selectedProvider;
                      return div()
                        .id("prov-" + p.provider_id)
                        .px(7)
                        .py(3)
                        .rounded(5)
                        .text_size(11)
                        .cursor_pointer()
                        .bg(sel ? t.selected : t.raised)
                        .border(1)
                        .border_color(sel ? t.accent : t.border)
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
                      .bg(t.input)
                      .border(1)
                      .border_color(t.border)
                      .rounded(6)
                      .p(2)
                      .child(Input.new(this.keyInput))
                  )
                  .child(
                    h_flex()
                      .gap(6)
                      .child(
                        div()
                          .id("btn-save-key")
                          .flex_1()
                          .px(8)
                          .py(5)
                          .rounded(6)
                          .bg(t.solid)
                          .text_color(t.solid_foreground)
                          .text_size(11)
                          .font_medium()
                          .cursor_pointer()
                          .on_click((_e, cx) => this.saveKey(cx))
                          .child("Guardar en llavero")
                      )
                      .child(
                        div()
                          .id("btn-del-key")
                          .px(8)
                          .py(5)
                          .rounded(6)
                          .bg(t.raised)
                          .border(1)
                          .border_color(t.border)
                          .text_color(t.muted)
                          .text_size(11)
                          .cursor_pointer()
                          .on_click((_e, cx) =>
                            this.callApi(
                              cx,
                              "DELETE",
                              "/api/providers/" + this.selectedProvider + "/key"
                            )
                          )
                          .child("Quitar")
                      )
                  )
              )
              .child(
                h_flex()
                  .gap(6)
                  .items_center()
                  .child(
                    div()
                      .id("btn-verify-20s")
                      .flex_1()
                      .px(8)
                      .py(5)
                      .rounded(6)
                      .bg(t.raised)
                      .border(1)
                      .border_color(t.border)
                      .text_color(t.foreground)
                      .text_size(11)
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
                          : "Verificar gratis (20s)"
                      )
                  )
              )
              .when(Boolean(activeProv), (info) =>
                info.child(
                  v_flex()
                    .gap(2)
                    .child(
                      div()
                        .text_size(11)
                        .text_color(t.done)
                        .child(
                          "✓ " +
                            activeProv.verified_free_count +
                            " activos · ✕ " +
                            activeProv.degraded_count +
                            " fallo · " +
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
      )
      .child(
        v_flex()
          .gap(4)
          .p(8)
          .rounded(8)
          .bg(t.surface)
          .border(1)
          .border_color(t.border)
          .child(
            div()
              .text_size(11)
              .font_semibold()
              .text_color(t.muted)
              .child("HERRAMIENTAS LOCALES")
          )
          .children(
            clis.map((c) =>
              h_flex()
                .justify_between()
                .text_size(11)
                .child(div().text_color(c.available ? t.foreground : t.dim).child(c.cli_id))
                .child(
                  div()
                    .text_color(c.available ? t.done : t.dim)
                    .child(c.available ? "Listo" : "No instalado")
                )
            )
          )
      );
  }
}
