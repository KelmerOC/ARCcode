import { View, div } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import {
  appHome,
  checking,
  openOverlay,
  pickFolder,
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

export default class ArccodeSidebar extends View {
  init(_props, cx) {
    this.state = null;
    this.lastRev = "";
    if (checking()) return;
    this.refresh(cx);
    cx.timer.every(2000, (cx) => {
      if (checking() || window()?.visible === false) return;
      this.refresh(cx);
    });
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

  render(cx) {
    const rev = shared("arccode.rev") || "";
    if (!checking() && rev !== this.lastRev) {
      this.lastRev = rev;
      this.refresh(cx);
    }

    const t = theme();
    const s = this.state;
    const projectName = s ? s.project_name : "Proyecto";
    const threads = s?.threads || [
      { id: "default", title: "Conversación principal", work_mode: "build" },
    ];
    const activeTid = s?.active_thread_id || "default";
    const verifiedTotal = (s?.providers || []).reduce(
      (acc, p) => acc + (p.verified_free_count || 0),
      0
    );
    const darkTheme = shared("arccode.theme_mode") !== "light";

    return v_flex()
      .size_full()
      .bg(t.chrome)
      .p(12)
      .gap(14)
      .child(
        div()
          .id("btn-new-thread")
          .w_full()
          .px(12)
          .py(9)
          .rounded(10)
          .bg(t.raised)
          .hover((st) => st.bg(t.hover))
          .text_size(12)
          .font_medium()
          .text_color(t.foreground)
          .cursor_pointer()
          .on_click((_e, cx) => this.callApi(cx, "POST", "/api/threads", {}))
          .child("+  Nueva conversación")
      )
      .child(
        v_flex()
          .flex_1()
          .gap(6)
          .overflow_y_scrollbar()
          .child(
            h_flex()
              .id("btn-side-project")
              .px(10)
              .py(4)
              .rounded(7)
              .justify_between()
              .items_center()
              .cursor_pointer()
              .hover((st) => st.bg(t.hover))
              .on_click((_e, cx) => {
                if (checking()) return;
                cx.spawn(async (cx) => {
                  const chosen = await pickFolder({ prompt: "Cambiar carpeta de proyecto" });
                  if (chosen) {
                    this.callApi(cx, "POST", "/api/project", { path: chosen });
                  }
                });
              })
              .child(
                div()
                  .text_size(11)
                  .font_semibold()
                  .text_color(t.dim)
                  .truncate()
                  .child(projectName.toUpperCase())
              )
              .child(div().text_size(11).text_color(t.dim).child("Cambiar"))
          )
          .child(
            v_flex()
              .gap(3)
              .children(
                threads.map((th) => {
                  const active = th.id === activeTid;
                  return h_flex()
                    .id("th-" + th.id)
                    .px(10)
                    .py(8)
                    .rounded(9)
                    .bg(active ? t.selected : t.chrome)
                    .hover((st) => st.bg(active ? t.selected : t.hover))
                    .cursor_pointer()
                    .justify_between()
                    .items_center()
                    .on_click((_e, cx) =>
                      this.callApi(cx, "POST", "/api/threads/" + th.id + "/select", {})
                    )
                    .child(
                      div()
                        .text_size(12)
                        .text_color(active ? t.foreground : t.muted)
                        .truncate()
                        .child(th.title)
                    )
                    .when(th.work_mode === "plan", (row) =>
                      row.child(div().text_size(10).text_color(t.dim).child("Plan"))
                    );
                })
              )
          )
      )
      .child(
        h_flex()
          .gap(6)
          .items_center()
          .child(
            h_flex()
              .id("btn-open-settings")
              .flex_1()
              .px(10)
              .py(8)
              .rounded(9)
              .bg(t.chrome)
              .hover((st) => st.bg(t.hover))
              .gap(8)
              .items_center()
              .cursor_pointer()
              .on_click(() => {
                if (checking()) return;
                openOverlay({
                  mod: "arccode-settings",
                  kind: "dialog",
                  width: 640,
                  height: 520,
                  frame: "none",
                });
              })
              .child(
                div()
                  .w(7)
                  .h(7)
                  .rounded(4)
                  .bg(verifiedTotal > 0 ? t.done : t.accent)
              )
              .child(div().text_size(12).text_color(t.muted).child("Ajustes"))
          )
          .child(
            div()
              .id("btn-side-theme")
              .px(9)
              .py(8)
              .rounded(9)
              .bg(t.chrome)
              .hover((st) => st.bg(t.hover))
              .text_size(11)
              .text_color(t.dim)
              .cursor_pointer()
              .on_click(() => {
                const nextMode = darkTheme ? "light" : "dark";
                setShared("arccode.theme_mode", nextMode);
                run("app.theme", {
                  name: nextMode === "light" ? "arccode-light" : "arccode-dark",
                });
              })
              .child(darkTheme ? "Claro" : "Oscuro")
          )
      );
  }
}
