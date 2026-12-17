import { View, div } from "gpui-kit";
import { Input, InputState, h_flex, v_flex } from "gpui-base";
import { appHome, checking, readTextFile, run, setShared, shared, theme, window } from "herdr";

async function readSession() {
  try {
    const raw = await readTextFile(appHome() + "/arccode-session.json");
    if (!raw) return null;
    return JSON.parse(raw);
  } catch (_) {
    return null;
  }
}

export default class ArccodeInspector extends View {
  init(_props, cx) {
    this.state = null;
    this.lastRev = "";
    this.tab = "agents";
    this.selectedFile = null;
    this.hunks = [];
    this.useProxy = false;
    this.agentPromptInput = InputState.new({
      placeholder: "Enviar mensaje al primer agente activo...",
    });
    this.agentPromptInput.on("submit", (_ev, cx) => this.sendToFirstAgent(cx));

    if (checking()) return;
    this.refresh(cx);
    cx.timer.every(2000, (cx) => {
      if (checking() || window()?.visible === false) return;
      this.refresh(cx);
    });
  }

  async close(_cx) {
    if (this.agentPromptInput) {
      this.agentPromptInput.release();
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

  loadHunks(cx, filePath) {
    this.selectedFile = filePath;
    cx.spawn(async (cx) => {
      try {
        const sess = await readSession();
        if (!sess) return;
        const res = await fetch(
          sess.api_url + "/api/diffs/hunks?path=" + encodeURIComponent(filePath),
          { headers: { Authorization: "Bearer " + sess.session_token } }
        );
        if (res.ok) {
          this.hunks = await res.json();
          cx.notify();
        }
      } catch (_) {}
    });
  }

  sendToFirstAgent(cx) {
    const text = (this.agentPromptInput.value() || "").trim();
    const first = (this.state?.agents || [])[0];
    if (!text || !first) return;
    this.agentPromptInput.set_value("");
    this.postApi(cx, "/api/agents/" + first.record.agent_id + "/send", { text });
  }

  tabBtn(id, label, key, t) {
    const active = this.tab === key;
    return div()
      .id(id)
      .px(10)
      .py(4)
      .rounded(6)
      .text_size(11)
      .font_medium()
      .cursor_pointer()
      .bg(active ? t.selected : t.raised)
      .border(1)
      .border_color(active ? t.accent : t.border)
      .text_color(active ? t.foreground : t.muted)
      .on_click((_e, cx) => {
        this.tab = key;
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
    const diffs = s?.diffs || [];
    const agents = s?.agents || [];
    const clis = (s?.installed_clis || []).filter((c) => c.available);

    return v_flex()
      .size_full()
      .bg(t.surface)
      .p(10)
      .gap(8)
      .child(
        h_flex()
          .justify_between()
          .items_center()
          .child(
            h_flex()
              .gap(6)
              .child(this.tabBtn("tab-agents", "Agentes (" + agents.length + ")", "agents", t))
              .child(this.tabBtn("tab-diffs", "Cambios (" + diffs.length + ")", "diffs", t))
              .child(this.tabBtn("tab-term", "Terminal", "terminal", t))
          )
      )
      .when(this.tab === "agents", (col) =>
        col
          .child(
            h_flex()
              .gap(4)
              .flex_wrap()
              .child(
                div()
                  .id("spawn-native")
                  .px(8)
                  .py(4)
                  .rounded(6)
                  .bg(t.solid)
                  .text_color(t.solid_foreground)
                  .text_size(11)
                  .font_medium()
                  .cursor_pointer()
                  .on_click((_e, cx) =>
                    this.postApi(cx, "/api/agents/spawn", {
                      kind: "native",
                      isolate_worktree: false,
                      use_arccode_proxy: this.useProxy,
                    })
                  )
                  .child("+ PowerShell / ARCcode")
              )
              .children(
                clis.map((cli) =>
                  div()
                    .id("spawn-" + cli.cli_id)
                    .px(8)
                    .py(4)
                    .rounded(6)
                    .bg(t.raised)
                    .border(1)
                    .border_color(t.border)
                    .text_color(t.foreground)
                    .text_size(11)
                    .cursor_pointer()
                    .on_click((_e, cx) =>
                      this.postApi(cx, "/api/agents/spawn", {
                        kind: cli.cli_id,
                        isolate_worktree: true,
                        use_arccode_proxy: this.useProxy,
                      })
                    )
                    .child("+ " + cli.cli_id)
                )
              )
          )
          .child(
            div()
              .id("toggle-proxy-opt")
              .px(8)
              .py(3)
              .rounded(5)
              .bg(this.useProxy ? t.selected : t.chrome)
              .border(1)
              .border_color(this.useProxy ? t.accent : t.border)
              .text_size(11)
              .text_color(t.muted)
              .cursor_pointer()
              .on_click((_e, cx) => {
                this.useProxy = !this.useProxy;
                cx.notify();
              })
              .child(
                this.useProxy
                  ? "Proxy ARCcode: activado bajo demanda (token efímero)"
                  : "Entorno propio del usuario intacto (recomendado)"
              )
          )
          .child(
            v_flex()
              .flex_1()
              .gap(6)
              .overflow_y_scrollbar()
              .children(
                agents.length > 0
                  ? agents.map((ag) =>
                      v_flex()
                        .id("ag-" + ag.record.agent_id)
                        .p(8)
                        .gap(4)
                        .rounded(6)
                        .bg(t.chrome)
                        .border(1)
                        .border_color(t.border)
                        .child(
                          h_flex()
                            .justify_between()
                            .items_center()
                            .child(
                              div()
                                .text_size(12)
                                .font_semibold()
                                .text_color(t.foreground)
                                .child(ag.record.display_name + " (" + ag.record.state + ")")
                            )
                            .child(
                              h_flex()
                                .gap(4)
                                .child(
                                  div()
                                    .id("pause-" + ag.record.agent_id)
                                    .px(6)
                                    .py(2)
                                    .rounded(4)
                                    .bg(t.raised)
                                    .text_size(10)
                                    .text_color(t.muted)
                                    .cursor_pointer()
                                    .on_click((_e, cx) =>
                                      this.postApi(
                                        cx,
                                        "/api/agents/" + ag.record.agent_id + "/pause",
                                        {}
                                      )
                                    )
                                    .child("Pausar")
                                )
                                .child(
                                  div()
                                    .id("cancel-" + ag.record.agent_id)
                                    .px(6)
                                    .py(2)
                                    .rounded(4)
                                    .bg("#dc2626")
                                    .text_size(10)
                                    .text_color("#ffffff")
                                    .cursor_pointer()
                                    .on_click((_e, cx) =>
                                      this.postApi(
                                        cx,
                                        "/api/agents/" + ag.record.agent_id + "/cancel",
                                        {}
                                      )
                                    )
                                    .child("Detener")
                                )
                            )
                        )
                        .child(
                          div()
                            .text_size(11)
                            .text_color(t.dim)
                            .truncate()
                            .child(ag.record.worktree_path || ag.record.last_message)
                        )
                    )
                  : [
                      div()
                        .text_size(11)
                        .text_color(t.muted)
                        .child(
                          "Aún no hay agentes paralelos lanzados en esta sesión. Usa los botones superiores para iniciar uno en Herdr."
                        ),
                    ]
              )
          )
          .when(agents.length > 0, (box) =>
            box.child(
              h_flex()
                .gap(6)
                .child(div().flex_1().child(Input.new(this.agentPromptInput)))
                .child(
                  div()
                    .id("btn-send-agent")
                    .px(8)
                    .py(5)
                    .rounded(6)
                    .bg(t.solid)
                    .text_color(t.solid_foreground)
                    .text_size(11)
                    .cursor_pointer()
                    .on_click((_e, cx) => this.sendToFirstAgent(cx))
                    .child("Enviar")
                )
            )
          )
      )
      .when(this.tab === "diffs", (col) =>
        col
          .child(
            h_flex()
              .gap(6)
              .child(
                div()
                  .id("btn-undo")
                  .px(10)
                  .py(5)
                  .rounded(6)
                  .bg(s?.can_undo ? t.raised : t.chrome)
                  .border(1)
                  .border_color(t.border)
                  .text_size(11)
                  .text_color(s?.can_undo ? t.foreground : t.dim)
                  .cursor_pointer()
                  .on_click((_e, cx) => {
                    if (s?.can_undo) this.postApi(cx, "/api/undo", {});
                  })
                  .child("↶ Deshacer turno")
              )
              .child(
                div()
                  .id("btn-redo")
                  .px(10)
                  .py(5)
                  .rounded(6)
                  .bg(s?.can_redo ? t.raised : t.chrome)
                  .border(1)
                  .border_color(t.border)
                  .text_size(11)
                  .text_color(s?.can_redo ? t.foreground : t.dim)
                  .cursor_pointer()
                  .on_click((_e, cx) => {
                    if (s?.can_redo) this.postApi(cx, "/api/redo", {});
                  })
                  .child("↷ Rehacer")
              )
          )
          .child(
            v_flex()
              .flex_1()
              .gap(4)
              .overflow_y_scrollbar()
              .children(
                diffs.length > 0
                  ? diffs.map((d, idx) =>
                      h_flex()
                        .id("diff-" + idx)
                        .p(6)
                        .rounded(5)
                        .bg(this.selectedFile === d.path ? t.selected : t.chrome)
                        .justify_between()
                        .cursor_pointer()
                        .on_click((_e, cx) => this.loadHunks(cx, d.path))
                        .child(div().text_size(11).text_color(t.foreground).truncate().child(d.path))
                        .child(
                          div()
                            .text_size(11)
                            .text_color(t.done)
                            .child("+" + d.added + " / -" + d.deleted)
                        )
                    )
                  : [
                      div()
                        .text_size(11)
                        .text_color(t.muted)
                        .child("Sin archivos modificados respecto al último punto seguro."),
                    ]
              )
          )
          .when(this.hunks.length > 0, (hcol) =>
            hcol.child(
              v_flex()
                .p(6)
                .gap(4)
                .rounded(6)
                .bg(t.chrome)
                .border(1)
                .border_color(t.border)
                .children(
                  this.hunks.slice(0, 3).map((h) =>
                    div().text_size(10).text_color(t.muted).truncate().child(h.header)
                  )
                )
            )
          )
      )
      .when(this.tab === "terminal", (col) =>
        col.child(
          v_flex()
            .gap(8)
            .p(8)
            .rounded(6)
            .bg(t.chrome)
            .border(1)
            .border_color(t.border)
            .child(
              div()
                .text_size(12)
                .text_color(t.foreground)
                .child("Terminal rápida integrada debajo (herdr-core / PowerShell).")
            )
            .child(
              div()
                .id("btn-open-shell-tab")
                .px(10)
                .py(6)
                .rounded(6)
                .bg(t.solid)
                .text_color(t.solid_foreground)
                .text_size(11)
                .font_medium()
                .cursor_pointer()
                .on_click(() => {
                  run("tab.new", { folder: s?.project_dir || undefined });
                })
                .child("Abrir pestaña de PowerShell aquí")
            )
        )
      );
  }
}
