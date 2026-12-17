import { View, div } from "gpui-kit";
import { Input, InputState, TextView, h_flex, v_flex } from "gpui-base";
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

export default class ArccodeChat extends View {
  init(_props, cx) {
    this.state = null;
    this.lastRev = "";
    this.showSteps = false;
    this.showModelPicker = false;
    this.promptInput = InputState.new({
      placeholder: "Escribe una instrucción o pregunta sobre tu proyecto...",
    });
    this.promptInput.on("submit", (_ev, cx) => this.sendPrompt(cx));

    if (checking()) return;
    this.refresh(cx);
    cx.timer.every(1200, (cx) => {
      if (checking() || window()?.visible === false) return;
      this.refresh(cx);
    });
  }

  async close(_cx) {
    if (this.promptInput) {
      this.promptInput.release();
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

  postApi(cx, path, payload) {
    cx.spawn(async (cx) => {
      try {
        const sess = await readSession();
        if (!sess) return;
        const res = await fetch(sess.api_url + path, {
          method: "POST",
          headers: {
            Authorization: "Bearer " + sess.session_token,
            "Content-Type": "application/json",
          },
          body: JSON.stringify(payload || {}),
        });
        if (res.ok) {
          this.state = await res.json();
          setShared("arccode.rev", String(Date.now()));
          cx.notify();
        }
      } catch (_) {}
    });
  }

  sendPrompt(cx) {
    const text = (this.promptInput.value() || "").trim();
    if (!text) return;
    this.promptInput.set_value("");
    this.postApi(cx, "/api/chat/send", { prompt: text });
  }

  render(cx) {
    const rev = shared("arccode.rev") || "";
    if (!checking() && rev !== this.lastRev) {
      this.lastRev = rev;
      this.refresh(cx);
    }

    const t = theme();
    const s = this.state;
    const messages = s?.messages || [];
    const steps = s?.steps || [];
    const approvals = s?.pending_approvals || [];
    const busy = Boolean(s?.busy);
    const streamingText = s?.streaming_text || "";
    const activeProvider = s?.active_provider || "openrouter";
    const activeModel = s?.active_model || null;
    const provObj = (s?.providers || []).find((p) => p.provider_id === activeProvider);
    const freeModels = (provObj?.models || [])
      .filter((m) => m.pricing !== "paid_only" && !m.probe_failure_reason)
      .slice(0, 12);

    return v_flex()
      .size_full()
      .bg(t.background)
      .p(14)
      .gap(10)
      .child(
        h_flex()
          .justify_between()
          .items_center()
          .child(
            h_flex()
              .gap(8)
              .items_center()
              .child(
                div()
                  .text_size(14)
                  .font_semibold()
                  .text_color(t.foreground)
                  .child(s?.work_mode === "plan" ? "Asistente (Modo Planificar)" : "Agente ARCcode")
              )
              .when(busy, (row) =>
                row
                  .child(div().text_size(12).text_color(t.accent).frames(["⠋", "⠙", "⠹", "⠸"], 110))
                  .child(div().text_size(12).text_color(t.accent).child("Trabajando..."))
              )
          )
          .child(
            h_flex()
              .gap(6)
              .items_center()
              .when(steps.length > 0, (r) =>
                r.child(
                  div()
                    .id("toggle-steps")
                    .px(8)
                    .py(4)
                    .rounded(6)
                    .bg(t.raised)
                    .border(1)
                    .border_color(t.border)
                    .text_size(11)
                    .text_color(t.muted)
                    .cursor_pointer()
                    .on_click((_e, cx) => {
                      this.showSteps = !this.showSteps;
                      cx.notify();
                    })
                    .child((this.showSteps ? "Ocultar pasos (" : "Ver pasos (") + steps.length + ")")
                )
              )
              .child(
                div()
                  .id("btn-model-picker")
                  .px(8)
                  .py(4)
                  .rounded(6)
                  .bg(t.raised)
                  .border(1)
                  .border_color(this.showModelPicker ? t.accent : t.border)
                  .text_size(11)
                  .text_color(t.foreground)
                  .cursor_pointer()
                  .on_click((_e, cx) => {
                    this.showModelPicker = !this.showModelPicker;
                    cx.notify();
                  })
                  .child(activeModel ? "Modelo: " + activeModel : "Elegir modelo gratis")
              )
          )
      )
      .when(this.showModelPicker, (box) =>
        box.child(
          v_flex()
            .p(8)
            .gap(6)
            .rounded(8)
            .bg(t.surface)
            .border(1)
            .border_color(t.border)
            .child(
              div()
                .text_size(11)
                .font_semibold()
                .text_color(t.muted)
                .child("Modelos gratuitos disponibles (" + activeProvider + ")")
            )
            .child(
              h_flex()
                .gap(6)
                .flex_wrap()
                .children(
                  freeModels.length > 0
                    ? freeModels.map((m) =>
                        div()
                          .id("pick-model-" + m.model_id)
                          .px(8)
                          .py(4)
                          .rounded(6)
                          .text_size(11)
                          .cursor_pointer()
                          .bg(m.model_id === activeModel ? t.selected : t.raised)
                          .border(1)
                          .border_color(m.model_id === activeModel ? t.accent : t.border)
                          .text_color(m.verified_free ? t.done : t.foreground)
                          .on_click((_e, cx) => {
                            this.showModelPicker = false;
                            this.postApi(cx, "/api/preferences", {
                              active_provider: activeProvider,
                              active_model: m.model_id,
                            });
                          })
                          .child((m.verified_free ? "✓ " : "") + m.model_id)
                      )
                    : [
                        div()
                          .text_size(11)
                          .text_color(t.muted)
                          .child("Configura una clave en la barra lateral y pulsa Verificar gratis (20s)."),
                      ]
                )
            )
        )
      )
      .when(this.showSteps && steps.length > 0, (box) =>
        box.child(
          v_flex()
            .p(8)
            .gap(4)
            .rounded(8)
            .bg(t.surface)
            .border(1)
            .border_color(t.border)
            .children(
              steps.slice(-10).map((st) =>
                h_flex()
                  .gap(8)
                  .text_size(11)
                  .child(div().text_color(t.accent).child("Paso " + st.step))
                  .child(div().text_color(t.foreground).truncate().child(st.title))
              )
            )
        )
      )
      .child(
        v_flex()
          .flex_1()
          .gap(10)
          .overflow_y_scrollbar()
          .children(
            messages.length > 0
              ? messages.map((m, idx) => {
                  const isUser = m.role === "user";
                  return v_flex()
                    .id("msg-" + idx)
                    .p(10)
                    .gap(4)
                    .rounded(8)
                    .bg(isUser ? t.raised : t.surface)
                    .border(1)
                    .border_color(isUser ? t.border : t.border)
                    .child(
                      div()
                        .text_size(11)
                        .font_semibold()
                        .text_color(isUser ? t.accent : t.done)
                        .child(isUser ? "Tú" : "ARCcode")
                    )
                    .when(Boolean(m.tool_summary), (c) =>
                      c.child(
                        div()
                          .text_size(11)
                          .text_color(t.muted)
                          .child("Herramientas: " + m.tool_summary)
                      )
                    )
                    .child(
                      TextView.markdown("md-msg-" + idx, m.text || "")
                        .raw_html(false)
                        .selectable(true)
                    );
                })
              : [
                  v_flex()
                    .p(20)
                    .gap(8)
                    .rounded(10)
                    .bg(t.surface)
                    .border(1)
                    .border_color(t.border)
                    .child(
                      div()
                        .text_size(15)
                        .font_semibold()
                        .text_color(t.foreground)
                        .child("Bienvenido a ARCcode")
                    )
                    .child(
                      div()
                        .text_size(12)
                        .text_color(t.muted)
                        .child(
                          "Tu agente de programación local y orquestador ligero sobre Herdr. Guarda una clave gratuita en el panel izquierdo, verifica los modelos activos en 20 segundos y escribe qué quieres construir o analizar."
                        )
                    ),
                ]
          )
          .when(Boolean(streamingText), (col) =>
            col.child(
              v_flex()
                .p(10)
                .gap(4)
                .rounded(8)
                .bg(t.surface)
                .border(1)
                .border_color(t.accent)
                .child(div().text_size(11).font_semibold().text_color(t.accent).child("Respondiendo..."))
                .child(TextView.markdown("md-streaming", streamingText).raw_html(false))
            )
          )
          .children(
            approvals.map((ap) =>
              v_flex()
                .id("ap-" + ap.request_id)
                .p(10)
                .gap(8)
                .rounded(8)
                .bg(t.surface)
                .border(1)
                .border_color(t.blocked)
                .child(
                  div()
                    .text_size(12)
                    .font_semibold()
                    .text_color(t.blocked)
                    .child("Aprobación requerida (Modo Seguro)")
                )
                .child(div().text_size(12).text_color(t.foreground).child(ap.command_preview))
                .child(
                  h_flex()
                    .gap(8)
                    .child(
                      div()
                        .id("approve-" + ap.request_id)
                        .px(10)
                        .py(5)
                        .rounded(6)
                        .bg(t.solid)
                        .text_color(t.solid_foreground)
                        .text_size(12)
                        .font_medium()
                        .cursor_pointer()
                        .on_click((_e, cx) =>
                          this.postApi(cx, "/api/approvals/" + ap.request_id, {
                            approved: true,
                            reason: null,
                          })
                        )
                        .child("Permitir una vez")
                    )
                    .child(
                      div()
                        .id("reject-" + ap.request_id)
                        .px(10)
                        .py(5)
                        .rounded(6)
                        .bg(t.raised)
                        .border(1)
                        .border_color(t.border)
                        .text_color(t.foreground)
                        .text_size(12)
                        .cursor_pointer()
                        .on_click((_e, cx) =>
                          this.postApi(cx, "/api/approvals/" + ap.request_id, {
                            approved: false,
                            reason: "Rechazado por el usuario",
                          })
                        )
                        .child("Rechazar")
                    )
                )
            )
          )
      )
      .child(
        h_flex()
          .gap(8)
          .items_center()
          .p(6)
          .rounded(8)
          .bg(t.surface)
          .border(1)
          .border_color(t.border)
          .child(div().flex_1().child(Input.new(this.promptInput)))
          .child(
            div()
              .id("btn-send-chat")
              .px(14)
              .py(7)
              .rounded(6)
              .bg(busy ? t.raised : t.solid)
              .text_color(busy ? t.muted : t.solid_foreground)
              .text_size(12)
              .font_semibold()
              .cursor_pointer()
              .on_click((_e, cx) => {
                if (!busy) this.sendPrompt(cx);
              })
              .child(busy ? "En curso..." : "Enviar")
          )
      );
  }
}
