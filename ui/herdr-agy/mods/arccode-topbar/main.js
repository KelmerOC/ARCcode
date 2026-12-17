import { View, div } from "gpui-kit";
import { h_flex } from "gpui-base";
import {
  appHome,
  checking,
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

  pill(id, label, active, onClick, t, extraBg) {
    return div()
      .id(id)
      .px(10)
      .py(4)
      .rounded(6)
      .text_size(12)
      .font_medium()
      .cursor_pointer()
      .bg(extraBg || (active ? t.selected : t.raised))
      .border(1)
      .border_color(active ? t.accent : t.border)
      .text_color(extraBg ? t.solid_foreground : active ? t.foreground : t.muted)
      .hover((s) => s.bg(extraBg ? t.blocked : t.hover))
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
    const workMode = s ? s.work_mode : "build";
    const execMode = s ? s.execution_mode : "safe";
    const modelLabel = s?.active_model ? s.active_model : "Sin modelo verificado";
    const darkTheme = shared("arccode.theme_mode") !== "light";

    return h_flex()
      .size_full()
      .bg(t.chrome)
      .px(12)
      .gap(8)
      .items_center()
      .justify_between()
      .child(
        h_flex()
          .gap(8)
          .items_center()
          .child(
            div()
              .px(8)
              .py(3)
              .rounded(6)
              .bg(t.solid)
              .text_color(t.solid_foreground)
              .text_size(12)
              .font_semibold()
              .child("ARCcode")
          )
          .child(
            this.pill(
              "btn-project",
              projectName + " · " + branch,
              false,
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
              null
            )
          )
          .child(
            div()
              .px(8)
              .py(4)
              .rounded(6)
              .bg(t.surface)
              .border(1)
              .border_color(t.border)
              .text_size(12)
              .text_color(t.muted)
              .max_w(220)
              .truncate()
              .child(modelLabel)
          )
      )
      .child(
        h_flex()
          .gap(6)
          .items_center()
          .child(
            this.pill(
              "btn-experience",
              exp === "engineering" ? "Modo Ingeniería" : "Modo Simplificado",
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
              t,
              null
            )
          )
          .child(
            this.pill(
              "btn-workmode",
              workMode === "plan" ? "Solo Planificar" : "Construir",
              workMode === "plan",
              (_e, cx) => {
                const next = workMode === "plan" ? "build" : "plan";
                this.postApi(cx, "/api/preferences", { work_mode: next });
              },
              t,
              null
            )
          )
          .child(
            this.pill(
              "btn-execmode",
              execMode === "turbo" ? "Automático" : "Modo Seguro",
              execMode === "safe",
              (_e, cx) => {
                const next = execMode === "turbo" ? "safe" : "turbo";
                this.postApi(cx, "/api/preferences", { execution_mode: next });
              },
              t,
              null
            )
          )
          .child(
            this.pill(
              "btn-theme",
              darkTheme ? "Oscuro" : "Claro",
              false,
              () => {
                const nextMode = darkTheme ? "light" : "dark";
                setShared("arccode.theme_mode", nextMode);
                run("app.theme", {
                  name: nextMode === "light" ? "arccode-light" : "arccode-dark",
                });
              },
              t,
              null
            )
          )
          .child(
            div()
              .id("btn-emergency-stop")
              .px(10)
              .py(4)
              .rounded(6)
              .bg("#dc2626")
              .text_color("#ffffff")
              .text_size(12)
              .font_semibold()
              .cursor_pointer()
              .hover((s) => s.bg("#b91c1c"))
              .on_click((_e, cx) => {
                this.postApi(cx, "/api/emergency-stop", {});
              })
              .child("Parada de Emergencia")
          )
      );
  }
}
