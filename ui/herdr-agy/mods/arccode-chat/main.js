import { View, div } from "gpui-kit";
import { Input, InputState, TextView, h_flex, v_flex } from "gpui-base";
import {
  appHome,
  checking,
  pickFolder,
  readTextFile,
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

export default class ArccodeChat extends View {
  init(_props, cx) {
    this.state = null;
    this.lastRev = "";
    this.showSteps = false;
    this.modelMenuOpen = false;
    this.showFailedModels = false;
    this.promptInput = InputState.new({
      placeholder: "Escribe qué quieres analizar, crear o corregir...",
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

  sendPrompt(cx, overrideText) {
    const text = (overrideText !== undefined ? overrideText : this.promptInput.value() || "").trim();
    if (!text) return;
    if (overrideText === undefined) {
      this.promptInput.set_value("");
    }
    this.modelMenuOpen = false;
    this.postApi(cx, "/api/chat/send", { prompt: text });
  }

  tonalPill(id, label, onClick, t, highlighted) {
    return div()
      .id(id)
      .px(9)
      .py(4)
      .rounded(8)
      .bg(highlighted ? t.selected : t.raised)
      .hover((st) => st.bg(t.hover))
      .text_size(11)
      .text_color(highlighted ? t.foreground : t.muted)
      .cursor_pointer()
      .on_click(onClick)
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
    const projectName = s?.project_name || "Proyecto";
    const branch = s?.git_branch || "main";
    const workMode = s?.work_mode || "build";
    const execMode = s?.execution_mode || "safe";
    const messages = s?.messages || [];
    const steps = s?.steps || [];
    const approvals = s?.pending_approvals || [];
    const busy = Boolean(s?.busy);
    const streamingText = s?.streaming_text || "";
    const activeProvider = s?.active_provider || "openrouter";
    const activeModel = s?.active_model || null;

    // Collect verified free models first across all configured providers, hiding failed unless expanded.
    const allProviders = s?.providers || [];
    const healthyModels = [];
    const failedModels = [];
    for (const p of allProviders) {
      if (!p.has_key && p.provider_id !== "ollama") continue;
      for (const m of p.models || []) {
        if (m.pricing === "paid_only") continue;
        const item = {
          provider_id: p.provider_id,
          provider_name: p.display_name,
          model_id: m.model_id,
          verified_free: Boolean(m.verified_free),
          failure: m.probe_failure_reason || null,
        };
        if (item.failure) {
          failedModels.push(item);
        } else {
          healthyModels.push(item);
        }
      }
    }
    healthyModels.sort((a, b) => {
      if (a.verified_free !== b.verified_free) return a.verified_free ? -1 : 1;
      if (a.provider_id === activeProvider && b.provider_id !== activeProvider) return -1;
      if (b.provider_id === activeProvider && a.provider_id !== activeProvider) return 1;
      return a.model_id.localeCompare(b.model_id);
    });
    const visibleModels = healthyModels.slice(0, 24);
    const activeIsVerified = healthyModels.some(
      (m) => m.model_id === activeModel && m.verified_free
    );

    const starterPrompts = [
      "Resume la arquitectura de este proyecto y qué archivos son clave.",
      "Revisa errores potenciales o mejoras pendientes en los módulos principales.",
      "Propón un plan paso a paso antes de modificar archivos.",
    ];

    return v_flex()
      .size_full()
      .bg(t.background)
      .justify_between()
      .items_center()
      .child(
        v_flex()
          .flex_1()
          .w_full()
          .items_center()
          .overflow_y_scrollbar()
          .child(
            v_flex()
              .w_full()
              .max_w(740)
              .flex_1()
              .px(24)
              .py(20)
              .gap(18)
              .when(messages.length === 0 && !streamingText, (empty) =>
                empty
                  .flex_1()
                  .justify_center()
                  .items_center()
                  .gap(18)
                  .child(
                    v_flex()
                      .items_center()
                      .gap(8)
                      .child(div().w(10).h(10).rounded(5).bg(t.accent))
                      .child(
                        div()
                          .text_size(22)
                          .font_semibold()
                          .text_color(t.foreground)
                          .child("¿En qué trabajamos hoy?")
                      )
                      .child(
                        div()
                          .text_size(13)
                          .text_color(t.muted)
                          .child(
                            activeModel
                              ? projectName + " · " + branch + " · " + activeModel
                              : projectName +
                                  " · Configura una clave gratuita en Ajustes para comenzar"
                          )
                      )
                  )
                  .child(
                    v_flex()
                      .w_full()
                      .max_w(540)
                      .gap(8)
                      .children(
                        starterPrompts.map((promptText, idx) =>
                          div()
                            .id("starter-" + idx)
                            .px(14)
                            .py(10)
                            .rounded(11)
                            .bg(t.surface)
                            .hover((st) => st.bg(t.hover))
                            .text_size(12)
                            .text_color(t.muted)
                            .cursor_pointer()
                            .on_click((_e, cx) => {
                              if (!busy) this.sendPrompt(cx, promptText);
                            })
                            .child(promptText)
                        )
                      )
                  )
              )
              .when(messages.length > 0 || Boolean(streamingText), (stream) =>
                stream
                  .children(
                    messages.map((m, idx) => {
                      if (m.role === "user") {
                        return h_flex()
                          .id("msg-" + idx)
                          .w_full()
                          .justify_end()
                          .child(
                            div()
                              .max_w(560)
                              .px(14)
                              .py(10)
                              .rounded(14)
                              .bg(t.raised)
                              .text_size(13)
                              .text_color(t.foreground)
                              .child(m.text || "")
                          );
                      }
                      return v_flex()
                        .id("msg-" + idx)
                        .w_full()
                        .py(4)
                        .gap(6)
                        .when(Boolean(m.tool_summary), (c) =>
                          c.child(
                            div()
                              .text_size(11)
                              .text_color(t.dim)
                              .child("Herramientas usadas: " + m.tool_summary)
                          )
                        )
                        .child(
                          TextView.markdown("md-msg-" + idx, m.text || "")
                            .raw_html(false)
                            .selectable(true)
                        );
                    })
                  )
                  .when(steps.length > 0, (stBlock) =>
                    stBlock
                      .child(
                        div()
                          .id("toggle-steps")
                          .text_size(11)
                          .text_color(t.dim)
                          .cursor_pointer()
                          .hover((st) => st.text_color(t.muted))
                          .on_click((_e, cx) => {
                            this.showSteps = !this.showSteps;
                            cx.notify();
                          })
                          .child(
                            (this.showSteps ? "Ocultar pasos (" : "Ver actividad del agente (") +
                              steps.length +
                              ")"
                          )
                      )
                      .when(this.showSteps, (list) =>
                        list.child(
                          v_flex()
                            .p(12)
                            .gap(5)
                            .rounded(10)
                            .bg(t.surface)
                            .children(
                              steps.slice(-10).map((st) =>
                                h_flex()
                                  .gap(8)
                                  .text_size(11)
                                  .child(div().text_color(t.accent).child("Paso " + st.step))
                                  .child(div().text_color(t.muted).truncate().child(st.title))
                              )
                            )
                        )
                      )
                  )
                  .when(busy || Boolean(streamingText), (live) =>
                    live.child(
                      v_flex()
                        .py(4)
                        .gap(6)
                        .child(
                          h_flex()
                            .gap(8)
                            .items_center()
                            .child(
                              div()
                                .text_size(12)
                                .text_color(t.accent)
                                .frames(["⠋", "⠙", "⠹", "⠸"], 110)
                            )
                            .child(
                              div().text_size(12).text_color(t.muted).child("Pensando...")
                            )
                        )
                        .when(Boolean(streamingText), (txt) =>
                          txt.child(
                            TextView.markdown("md-streaming", streamingText).raw_html(false)
                          )
                        )
                    )
                  )
              )
              .children(
                approvals.map((ap) =>
                  v_flex()
                    .id("ap-" + ap.request_id)
                    .p(14)
                    .gap(10)
                    .rounded(12)
                    .bg(t.surface)
                    .border_l(3)
                    .border_color(t.accent)
                    .child(
                      div()
                        .text_size(12)
                        .font_semibold()
                        .text_color(t.accent)
                        .child("Confirmación en Modo Seguro")
                    )
                    .child(div().text_size(12).text_color(t.foreground).child(ap.command_preview))
                    .child(
                      h_flex()
                        .gap(8)
                        .child(
                          div()
                            .id("approve-" + ap.request_id)
                            .px(12)
                            .py(6)
                            .rounded(8)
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
                            .px(12)
                            .py(6)
                            .rounded(8)
                            .bg(t.raised)
                            .hover((st) => st.bg(t.hover))
                            .text_color(t.muted)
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
      )
      .child(
        v_flex()
          .w_full()
          .max_w(740)
          .px(24)
          .pb(16)
          .gap(8)
          .when(this.modelMenuOpen, (pop) =>
            pop.child(
              v_flex()
                .w_full()
                .max_h(240)
                .p(10)
                .gap(4)
                .rounded(12)
                .bg(t.popover)
                .overflow_y_scrollbar()
                .child(
                  h_flex()
                    .px(6)
                    .pb(4)
                    .justify_between()
                    .items_center()
                    .child(
                      div()
                        .text_size(11)
                        .font_semibold()
                        .text_color(t.dim)
                        .child("MODELOS GRATUITOS VERIFICADOS")
                    )
                    .when(failedModels.length > 0, (r) =>
                      r.child(
                        div()
                          .id("toggle-failed-models")
                          .text_size(11)
                          .text_color(t.dim)
                          .cursor_pointer()
                          .hover((st) => st.text_color(t.muted))
                          .on_click((_e, cx) => {
                            this.showFailedModels = !this.showFailedModels;
                            cx.notify();
                          })
                          .child(
                            (this.showFailedModels ? "Ocultar fallidos (" : "Mostrar no disponibles (") +
                              failedModels.length +
                              ")"
                          )
                      )
                    )
                )
                .children(
                  visibleModels.length > 0
                    ? visibleModels.map((m, i) => {
                        const isSel = m.model_id === activeModel;
                        return h_flex()
                          .id("pick-model-" + i)
                          .px(10)
                          .py(7)
                          .rounded(8)
                          .bg(isSel ? t.selected : t.popover)
                          .hover((st) => st.bg(t.hover))
                          .justify_between()
                          .items_center()
                          .cursor_pointer()
                          .on_click((_e, cx) => {
                            this.modelMenuOpen = false;
                            this.postApi(cx, "/api/preferences", {
                              active_provider: m.provider_id,
                              active_model: m.model_id,
                            });
                          })
                          .child(
                            div()
                              .text_size(12)
                              .text_color(isSel ? t.foreground : t.muted)
                              .truncate()
                              .child((m.verified_free ? "✓ " : "· ") + m.model_id)
                          )
                          .child(div().text_size(10).text_color(t.dim).child(m.provider_name));
                      })
                    : [
                        div()
                          .px(10)
                          .py(8)
                          .text_size(12)
                          .text_color(t.muted)
                          .child(
                            "No hay modelos listos todavía. Abre Ajustes en la barra lateral para guardar una clave y verificar en 20s."
                          ),
                      ]
                )
                .when(this.showFailedModels && failedModels.length > 0, (fcol) =>
                  fcol.children(
                    failedModels.slice(0, 12).map((m, i) =>
                      h_flex()
                        .id("pick-failed-" + i)
                        .px(10)
                        .py(6)
                        .rounded(8)
                        .justify_between()
                        .items_center()
                        .child(
                          div()
                            .text_size(11)
                            .text_color(t.dim)
                            .truncate()
                            .child("✕ " + m.model_id)
                        )
                        .child(div().text_size(10).text_color(t.blocked).child(m.failure || "Error"))
                    )
                  )
                )
            )
          )
          .child(
            v_flex()
              .w_full()
              .p(12)
              .gap(10)
              .rounded(16)
              .bg(t.surface)
              .child(div().w_full().child(Input.new(this.promptInput)))
              .child(
                h_flex()
                  .justify_between()
                  .items_center()
                  .gap(8)
                  .child(
                    h_flex()
                      .gap(6)
                      .items_center()
                      .flex_wrap()
                      .child(
                        this.tonalPill(
                          "comp-project",
                          projectName + " · " + branch,
                          (_e, cx) => {
                            if (checking()) return;
                            cx.spawn(async (cx) => {
                              const chosen = await pickFolder({ prompt: "Elegir proyecto" });
                              if (chosen) {
                                this.postApi(cx, "/api/project", { path: chosen });
                              }
                            });
                          },
                          t,
                          false
                        )
                      )
                      .child(
                        this.tonalPill(
                          "comp-model",
                          (activeIsVerified ? "✓ " : "") +
                            (activeModel || "Elegir modelo") +
                            " ▾",
                          (_e, cx) => {
                            this.modelMenuOpen = !this.modelMenuOpen;
                            cx.notify();
                          },
                          t,
                          this.modelMenuOpen
                        )
                      )
                      .child(
                        this.tonalPill(
                          "comp-workmode",
                          workMode === "plan" ? "Solo Plan" : "Construir",
                          (_e, cx) => {
                            const next = workMode === "plan" ? "build" : "plan";
                            this.postApi(cx, "/api/preferences", { work_mode: next });
                          },
                          t,
                          workMode === "plan"
                        )
                      )
                      .child(
                        this.tonalPill(
                          "comp-execmode",
                          execMode === "turbo" ? "Automático" : "Seguro",
                          (_e, cx) => {
                            const next = execMode === "turbo" ? "safe" : "turbo";
                            this.postApi(cx, "/api/preferences", { execution_mode: next });
                          },
                          t,
                          false
                        )
                      )
                  )
                  .child(
                    div()
                      .id("btn-send-chat")
                      .px(14)
                      .py(6)
                      .rounded(10)
                      .bg(busy ? t.raised : t.solid)
                      .text_color(busy ? t.dim : t.solid_foreground)
                      .text_size(12)
                      .font_semibold()
                      .cursor_pointer()
                      .on_click((_e, cx) => {
                        if (!busy) this.sendPrompt(cx);
                      })
                      .child(busy ? "En curso..." : "Enviar")
                  )
              )
          )
      );
  }
}
