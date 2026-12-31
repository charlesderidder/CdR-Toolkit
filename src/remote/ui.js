function pref(k, d) {
  try {
    return JSON.parse(localStorage.getItem("cdr." + k)) ?? d;
  } catch {
    return d;
  }
}
function save(k, v) {
  try {
    localStorage.setItem("cdr." + k, JSON.stringify(v));
  } catch {}
}
let notice;
window.alert = (message) => {
  const box = $("toast");
  box.hidden = false;
  box.textContent = message;
  clearTimeout(notice);
  notice = setTimeout(() => (box.hidden = true), 4500);
};
const bar = document.querySelector(".bar"),
  stage = $("stage"),
  drawer = $("drawer");
let timer;
function menu(hidden) {
  bar.hidden = hidden;
  $("reveal").hidden = !hidden;
  if (hidden) {
    drawer.hidden = true;
    $("touchPanel").hidden = true;
  }
}
function idle() {
  clearTimeout(timer);
  if ($("autoHide").checked)
    timer = setTimeout(() => {
      if (
        drawer.hidden &&
        $("touchPanel").hidden &&
        stage.style.display !== "none" &&
        (touchCapable || !bar.matches(":hover"))
      )
        menu(true);
    }, 3500);
}
$("hide").onclick = () => menu(true);
$("reveal").onclick = () => {
  menu(false);
  idle();
};
$("settings").onclick = () => {
  $("touchPanel").hidden = true;
  drawer.hidden = !drawer.hidden;
};
$("touchMenu").onclick = () => {
  drawer.hidden = true;
  $("touchPanel").hidden = !$("touchPanel").hidden;
};
$("closeDrawer").onclick = () => {
  drawer.hidden = true;
  idle();
};
document.addEventListener("pointerdown", (e) => {
  if (!$("touchPanel").contains(e.target) && !bar.contains(e.target))
    $("touchPanel").hidden = true;
  if (!drawer.contains(e.target) && !bar.contains(e.target))
    drawer.hidden = true;
  idle();
});
bar.onpointerleave = idle;
for (const k of ["light", "autoHide", "showStats"]) {
  const el = $(k);
  el.checked = pref(k, el.checked);
  el.onchange = () => {
    save(k, el.checked);
    document.body.classList.toggle("light", $("light").checked);
    $("streamStatus").hidden = $("details").hidden = !$("showStats").checked;
    idle();
  };
  el.onchange();
}
menu(false);
$("full").onclick = async () => {
  try {
    if (document.fullscreenElement) await document.exitFullscreen();
    else await document.documentElement.requestFullscreen();
  } catch {
    menu(true);
  }
};
for (const name of ["view", "filesTab"])
  $(name).addEventListener("click", () => {
    document.body.classList.toggle("files-open", name === "filesTab");
    drawer.hidden = true;
    $("touchPanel").hidden = true;
    idle();
  });
const cursor = document.querySelector(".touch-pointer");
let zoom = 1,
  tx = 0,
  ty = 0,
  point = { x: 0.5, y: 0.5 };
const clamp = (v, min = 0, max = 1) => Math.max(min, Math.min(max, v));
function geometry() {
  const r = stage.getBoundingClientRect(),
    w = playing ? live.videoWidth : jpegWidth,
    h = playing ? live.videoHeight : jpegHeight;
  const scale = Math.min(r.width / (w || 16), r.height / (h || 9)) * zoom;
  return { r, w: (w || 16) * scale, h: (h || 9) * scale };
}
function pos(e) {
  const { r, w, h } = geometry();
  return {
    x: clamp(0.5 + (e.clientX - r.left - r.width / 2 - tx) / w),
    y: clamp(0.5 + (e.clientY - r.top - r.height / 2 - ty) / h),
  };
}
function drawPoint() {
  const { r, w, h } = geometry();
  cursor.style.left = r.width / 2 + tx + (point.x - 0.5) * w - 6 + "px";
  cursor.style.top = r.height / 2 + ty + (point.y - 0.5) * h - 8 + "px";
}
function scaleTo(z, x = innerWidth / 2, y = innerHeight / 2, dx = 0, dy = 0) {
  const old = zoom;
  zoom = clamp(z, 1, 6);
  const { r, w, h } = geometry();
  const adjust = (v, d, b, p, m) => {
    const lim = Math.max(0, (b - d) / 2);
    return clamp((v * zoom) / old + p * (1 - zoom / old) + m, -lim, lim);
  };
  tx = adjust(tx, r.width, w, x - r.left - r.width / 2, dx);
  ty = adjust(ty, r.height, h, y - r.top - r.height / 2, dy);
  img.style.transform = live.style.transform =
    "translate(" + tx + "px," + ty + "px) scale(" + zoom + ")";
  drawPoint();
}
$("fit").onclick = () => scaleTo(1);
window.addEventListener("resize", () => {
  bar.removeAttribute("style");
  scaleTo(zoom);
});
img.onwheel = (e) => {
  e.preventDefault();
  if (e.ctrlKey)
    scaleTo(zoom * Math.exp(-e.deltaY * 0.002), e.clientX, e.clientY);
  else send({ t: "wheel", d: e.deltaY < 0 ? 120 : -120 });
};
img.addEventListener("pointerdown", (e) => {
  if (e.pointerType === "pen") {
    e.preventDefault();
    img.setPointerCapture(e.pointerId);
    send({ t: "down", ...pos(e), b: 0 });
  }
});
img.addEventListener("pointermove", (e) => {
  if (e.pointerType === "pen") send({ t: "move", ...pos(e) });
});
for (const event of ["pointerup", "pointercancel"])
  img.addEventListener(event, (e) => {
    if (e.pointerType === "pen") send({ t: "up", ...pos(e), b: 0 });
  });
if (touchCapable && role !== "Guest") {
  $("touchMenu").hidden = false;
  const tools = document.createElement("div");
  tools.id = "safariTouchBar";
  $("touchPanel").append(tools);
  function button(label, fn) {
    const b = document.createElement("button");
    b.textContent = label;
    b.onclick = fn;
    tools.append(b);
    return b;
  }
  let pad = pref("pad", false),
    right = false;
  const mode = button("", () => {
    pad = !pad;
    save("pad", pad);
    paint();
  });
  function paint() {
    mode.textContent = pad ? "Touchpad" : "Direct";
    mode.classList.toggle("on", pad);
  }
  paint();
  const rb = button("Rechtsklik", () => {
    right = !right;
    rb.classList.toggle("on", right);
  });
  button("Toetsenbord", () => $("keyboard").click());
  button("1×", () => scaleTo(1));
  const keys = document.createElement("div");
  keys.id = "fkeys";
  keys.hidden = true;
  $("touchPanel").append(keys);
  button("F1–12", () => (keys.hidden = !keys.hidden));
  for (let i = 1; i <= 12; i++) {
    const code = "F" + i,
      b = button(code, () => {
        sendKey(code, code, true);
        sendKey(code, code, false);
      });
    keys.append(b);
  }
  let g = null,
    lastTap = 0,
    lastFinger = { x: 0, y: 0 },
    scrollRemainder = 0;
  function fingers(t) {
    const a = t[0],
      b = t[1] || a;
    return {
      x: (a.clientX + b.clientX) / 2,
      y: (a.clientY + b.clientY) / 2,
      d: Math.hypot(a.clientX - b.clientX, a.clientY - b.clientY),
    };
  }
  function mouse(t, b = 0) {
    send({ t, b, ...point });
  }
  function click(b) {
    mouse("down", b);
    mouse("up", b);
  }
  function stop() {
    if (g?.drag) mouse("up");
    g = null;
  }
  img.addEventListener(
    "touchstart",
    (e) => {
      e.preventDefault();
      if (e.changedTouches[0]?.touchType === "stylus" && window.PointerEvent)
        return;
      stop();
      const t = e.touches,
        f = fingers(t);
      g = {
        n: t.length,
        start: f,
        last: f,
        time: Date.now(),
        moved: false,
        drag: false,
      };
      if (g.n === 1) {
        if (!pad) point = pos(t[0]);
        cursor.hidden = false;
        drawPoint();
        mouse("move");
        if (
          Date.now() - lastTap < 320 &&
          !right &&
          Math.hypot(f.x - lastFinger.x, f.y - lastFinger.y) < 32
        ) {
          mouse("down");
          g.drag = true;
          lastTap = 0;
        }
      } else lastTap = 0;
    },
    { passive: false },
  );
  img.addEventListener(
    "touchmove",
    (e) => {
      e.preventDefault();
      if (!g || e.touches.length !== g.n) return;
      const f = fingers(e.touches),
        dx = f.x - g.last.x,
        dy = f.y - g.last.y;
      if (Math.hypot(f.x - g.start.x, f.y - g.start.y) > 6) g.moved = true;
      if (g.n === 2) {
        if (Math.abs(f.d - g.start.d) > 9) g.pinch = true;
        if (g.pinch || zoom > 1)
          scaleTo((zoom * f.d) / Math.max(1, g.last.d), f.x, f.y, dx, dy);
        else {
          scrollRemainder -= dy * 2;
          const d = Math.trunc(scrollRemainder);
          if (d) send({ t: "wheel", d });
          scrollRemainder -= d;
        }
      } else if (g.n === 1) {
        const { w, h } = geometry();
        point = pad
          ? {
              x: clamp(point.x + (dx * 1.45) / w),
              y: clamp(point.y + (dy * 1.45) / h),
            }
          : pos(e.touches[0]);
        drawPoint();
        mouse("move");
      }
      g.last = f;
    },
    { passive: false },
  );
  img.addEventListener(
    "touchend",
    (e) => {
      e.preventDefault();
      if (!g) return;
      if (g.n === 3) {
        const dx = g.last.x - g.start.x,
          buttons = Array.from(monitorContainer.children).slice(1);
        if (Math.abs(dx) > 45 && buttons.length) {
          const i = buttons.findIndex((b) =>
            b.classList.contains("selected-screen"),
          );
          const next =
            (Math.max(i, 0) + (dx < 0 ? 1 : -1) + buttons.length) %
            buttons.length;
          changeMonitorSelection({ only: next });
        } else if (!g.moved) $("keyboard").click();
      } else if (g.n === 1 && !g.drag && !g.moved) {
        const secondary = right || Date.now() - g.time > 520;
        click(secondary ? 2 : 0);
        lastFinger = g.start;
        lastTap = secondary ? 0 : Date.now();
        right = false;
        rb.classList.remove("on");
      }
      stop();
    },
    { passive: false },
  );
  img.ontouchcancel = stop;
  window.addEventListener("blur", stop);
}
