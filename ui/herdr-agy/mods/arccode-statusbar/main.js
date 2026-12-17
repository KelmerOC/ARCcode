import { View, div } from "gpui-kit";
import { h_flex } from "gpui-base";
import { appHome, checking, readTextFile, shared, theme, window } from "herdr";

async function readSession() {
  try {
    const raw = await readTextFile(appHome() + "/arccode-session.json");
    if (!raw) return null;
    return JSON.parse(raw);
  } catch (_) {
    return null;
  }
}

export default class ArccodeStatusbar extends View {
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

  render(cx) {
    const rev = shared("arccode.rev") || "";
    if (!checking() && rev !== this.lastRev) {
      this.lastRev = rev;
      this.refresh(cx);
    }

    const t = theme();
    const s = this.state;
    const connected = Boolean(s);
    const tokens = s ? s.context_tokens_est : 0;
    const maxTokens = s ? s.context_tokens_max : 128000;
    const notice = s?.notice || "Listo en entorno aislado sin telemetría";

    return h_flex()
      .size_full()
      .bg(t.chrome)
      .px(12)
      .items_center()
      .justify_between()
      .text_size(11)
      .child(
        h_flex()
          .gap(10)
          .items_center()
          .child(
            div()
              .text_color(connected ? t.done : t.blocked)
              .child(connected ? "● Motor local activo" : "● Conectando...")
          )
          .child(div().text_color(t.muted).truncate().max_w(460).child(notice))
      )
      .child(
        h_flex()
          .gap(12)
          .items_center()
          .text_color(t.dim)
          .child(div().child("Contexto: " + tokens + " / " + maxTokens + " tokens"))
          .child(div().child("Llavero protegido"))
          .child(div().child("Telemetría: desactivada"))
      );
  }
}
