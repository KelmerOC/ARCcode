import { View, div } from "gpui-kit";
import { h_flex } from "gpui-base";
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

export default class ArccodeTopbar extends View {
  init(_props, cx) {
    this.state = null;
    this.lastRev = "";
    this.busyAction = false;
    if (checking()) return;
    this.refresh(cx);
    cx.timer.every(1800, (cx) => {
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

  postApi(cx, path, payload) {
    if (this.busyAction) return;
    this.busyAction = true;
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
        }
      } catch (_) {
      } finally {
        this.busyAction = false;
        cx.notify();
      }
    });
  }

  ghostPill(id, label, active, onClick, t) {
    return div()
      .id(id)
      .px(10)
      .py(5)
      .rounded(8)
      .text_size(12)
      .font_medium()
      .cursor_pointer()
      .bg(active ? t.selected : t.background)
      .text_color(active ? t.foreground : t.muted)
      .hover((s) => s.bg(t.hover).text_color(t.foreground))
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
    const projectName = s ? s.project_name : "ARCcode";
    const branch = s ? s.git_branch : "main";
    const exp = s ? s.experience_mode : "simplified";
    const hasActiveWork = Boolean(s?.busy) || (s?.agents?.length || 0) > 0;

    return h_flex()
      .size_full()
      .bg(t.background)
      .px(16)
      .items_center()
      .justify_between()
      .child(
        h_flex()
          .gap(10)
          .items_center()
          .child(
            h_flex()
              .gap(6)
              .items_center()
              .child(div().w(7).h(7).rounded(4).bg(t.accent))
              .child(
                div()
                  .text_size(13)
                  .font_semibold()
                  .text_color(t.foreground)
                  .child("ARCcode")
              )
          )
          .child(div().text_size(12).text_color(t.dim).child("/"))
          .child(
            div()
              .id("btn-top-project")
              .px(8)
              .py(4)
              .rounded(7)
              .text_size(12)
              .text_color(t.muted)
              .cursor_pointer()
              .hover((s) => s.bg(t.hover).text_color(t.foreground))
              .on_click((_e, cx) => {
                if (checking()) return;
                cx.spawn(async (cx) => {
                  const chosen = await pickFolder({ prompt: "Elegir proyecto" });
                  if (chosen) {
                    this.postApi(cx, "/api/project", { path: chosen });
                  }
                });
              })
              .child(projectName + " · " + branch)
          )
      )
      .child(
        h_flex()
          .gap(6)
          .items_center()
          .child(
            this.ghostPill(
              "btn-experience",
              exp === "engineering" ? "Ingeniería" : "Simplificado",
              exp === "engineering",
              (_e, cx) => {
                const next = exp === "engineering" ? "simplified" : "engineering";
                if (next === "simplified") {
                  run("layout.hide", { id: "agy_right" });
                } else {
                  run("layout.show", { id: "agy_right" });
                }
                this.postApi(cx, "/api/preferences", { experience_mode: next });
              },
              t
            )
          )
          .child(
            this.ghostPill(
              "btn-top-settings",
              "Ajustes",
              false,
              () => {
                if (checking()) return;
                openOverlay({
                  mod: "arccode-settings",
                  kind: "dialog",
                  width: 640,
                  height: 520,
                  frame: "none",
                });
              },
              t
            )
          )
          .child(
            div()
              .id("btn-emergency-stop")
              .px(10)
              .py(5)
              .rounded(8)
              .text_size(12)
              .font_medium()
              .cursor_pointer()
              .bg(hasActiveWork ? "#DC2626" : t.raised)
              .text_color(hasActiveWork ? "#FFFFFF" : t.dim)
              .hover((st) =>
                st.bg(hasActiveWork ? "#B91C1C" : t.hover).text_color(hasActiveWork ? "#FFFFFF" : t.muted)
              )
              .on_click((_e, cx) => {
                this.postApi(cx, "/api/emergency-stop", {});
              })
              .child(hasActiveWork ? "Parada de Emergencia" : "Detener")
          )
      );
  }
}
