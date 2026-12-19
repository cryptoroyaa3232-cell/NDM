"use strict";

/* Visual effects: ripples, confetti, sound, number tween, sparklines. */

const fx = {
  /** Is one motion group (ui, progress, bg, done, theme) switched on? */
  flag(name) { return document.documentElement.dataset["fx" + name[0].toUpperCase() + name.slice(1)] === "1"; },

  ripple(el, ev) {
    if (!this.flag("ui")) return;
    const r = el.getBoundingClientRect();
    const size = Math.max(r.width, r.height) * 2;
    const s = document.createElement("span");
    s.className = "ripple";
    s.style.cssText = `inline-size:${size}px;block-size:${size}px;left:${(ev.clientX || r.left + r.width / 2) - r.left - size / 2}px;top:${(ev.clientY || r.top + r.height / 2) - r.top - size / 2}px`;
    el.append(s);
    setTimeout(() => s.remove(), 650);
  },

  confetti(x, y) {
    if (!this.flag("done")) return;
    const cv = $("#fx"), ctx = cv.getContext("2d");
    const dpr = window.devicePixelRatio || 1;
    cv.width = innerWidth * dpr; cv.height = innerHeight * dpr;
    ctx.scale(dpr, dpr);
    const css = getComputedStyle(document.documentElement);
    const colors = ["--accent", "--accent-2", "--warn", "--ok", "--c-audio"].map((v) => css.getPropertyValue(v).trim() || "#2ee6c8");
    const parts = Array.from({ length: 46 }, () => {
      const a = Math.random() * Math.PI * 2, v = 3 + Math.random() * 6;
      return { x, y, vx: Math.cos(a) * v, vy: Math.sin(a) * v - 3, r: 2 + Math.random() * 3, c: colors[(Math.random() * colors.length) | 0], rot: Math.random() * 6, vr: (Math.random() - .5) * .4, life: 1 };
    });
    let last = performance.now();
    const step = (now) => {
      const dt = Math.min(2, (now - last) / 16.7); last = now;
      ctx.clearRect(0, 0, innerWidth, innerHeight);
      let alive = false;
      for (const p of parts) {
        p.vy += .22 * dt; p.x += p.vx * dt; p.y += p.vy * dt; p.rot += p.vr * dt; p.life -= .012 * dt;
        if (p.life <= 0) continue;
        alive = true;
        ctx.save(); ctx.globalAlpha = Math.max(0, p.life); ctx.translate(p.x, p.y); ctx.rotate(p.rot);
        ctx.fillStyle = p.c; ctx.fillRect(-p.r, -p.r / 2, p.r * 2, p.r); ctx.restore();
      }
      if (alive) requestAnimationFrame(step); else ctx.clearRect(0, 0, innerWidth, innerHeight);
    };
    requestAnimationFrame(step);
  },

  _ac: null,
  beep(kind) {
    if (!uiPref("sound")) return;
    try {
      const ac = (this._ac = this._ac || new (window.AudioContext || window.webkitAudioContext)());
      const notes = kind === "error" ? [220, 164] : [523, 659, 784];
      notes.forEach((f, i) => {
        const o = ac.createOscillator(), g = ac.createGain(), t0 = ac.currentTime + i * 0.11;
        o.type = "sine"; o.frequency.value = f;
        g.gain.setValueAtTime(0.0001, t0); g.gain.exponentialRampToValueAtTime(0.18, t0 + 0.02); g.gain.exponentialRampToValueAtTime(0.0001, t0 + 0.28);
        o.connect(g).connect(ac.destination); o.start(t0); o.stop(t0 + 0.3);
      });
    } catch { /* audio is optional */ }
  },

  /* Smoothly counts a displayed value from its previous number to the next. */
  tween(el, to, format) {
    if (!this.flag("progress")) { el.textContent = format(to); el._v = to; return; }
    const from = el._v ?? 0;
    el._v = to;
    cancelAnimationFrame(el._raf);
    const t0 = performance.now(), dur = 420;
    const tick = (now) => {
      const k = Math.min(1, (now - t0) / dur), e = 1 - Math.pow(1 - k, 3);
      el.textContent = format(from + (to - from) * e);
      if (k < 1) el._raf = requestAnimationFrame(tick);
    };
    el._raf = requestAnimationFrame(tick);
  },

  /* Smooth area + line chart into an SVG that holds two <path>s. */
  spark(svg, data, w, h) {
    const line = $(".spark-line", svg), fill = $(".spark-fill", svg);
    if (!line || data.length < 2) { line && line.setAttribute("d", ""); fill && fill.setAttribute("d", ""); return; }
    const max = Math.max(...data, 1) * 1.15, step = w / (data.length - 1);
    const pts = data.map((v, i) => [i * step, h - 2 - (v / max) * (h - 4)]);
    let d = `M${pts[0][0].toFixed(1)},${pts[0][1].toFixed(1)}`;
    for (let i = 1; i < pts.length; i++) {
      const [x0, y0] = pts[i - 1], [x1, y1] = pts[i], cx = (x0 + x1) / 2;
      d += ` C${cx.toFixed(1)},${y0.toFixed(1)} ${cx.toFixed(1)},${y1.toFixed(1)} ${x1.toFixed(1)},${y1.toFixed(1)}`;
    }
    line.setAttribute("d", d);
    fill.setAttribute("d", `${d} L${w},${h} L0,${h} Z`);
  },
};

document.addEventListener("pointerdown", (e) => {
  const el = e.target.closest(".tb, .icon-btn, .chip-btn, button.primary, button.ghost, button.danger, .act-btn, .fab");
  if (el) fx.ripple(el, e);
}, { passive: true });
