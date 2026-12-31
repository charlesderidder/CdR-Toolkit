const $ = (id) => document.getElementById(id);
const img = $("screen");
img.onmousemove = (e) => {
  let p = pos(e);
  send({ t: "move", ...p });
};
img.onmousedown = (e) => {
  let p = pos(e);
  send({ t: "down", ...p, b: e.button });
};
img.onmouseup = (e) => {
  let p = pos(e);
  send({ t: "up", ...p, b: e.button });
};
img.oncontextmenu = (e) => e.preventDefault();
document.getElementById("keyboard").onclick = () => {
  let i = document.getElementById("keyInput");
  i.style.display = i.style.display === "none" ? "block" : "none";
  if (i.style.display === "block") i.focus();
};
let ki = document.getElementById("keyInput"),
  last = "";
ki.oninput = () => {
  for (let i = last.length; i < ki.value.length; i++) {
    send({ t: "key", code: "", key: ki.value[i], down: true });
    send({ t: "key", code: "", key: ki.value[i], down: false });
  }
  last = ki.value;
};
ki.onkeydown = (e) => {
  if (e.key === "Enter" || e.key === "Backspace") {
    e.preventDefault();
    send({ t: "key", code: e.code, key: e.key, down: true });
    send({ t: "key", code: e.code, key: e.key, down: false });
    if (e.key === "Enter") ki.value = "";
    last = ki.value;
  }
};
let load;
let host = "",
  selected = null;
function tab(files) {
  document.getElementById("stage").style.display = files ? "none" : "flex";
  document.getElementById("files").style.display = files ? "flex" : "none";
  if (files && !host) load("");
}
document.getElementById("view").onclick = () => tab(false);
document.getElementById("filesTab").onclick = () => tab(true);
function action(v) {
  fetch("/fs/action", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(v),
  })
    .then((r) => r.json())
    .then((x) => {
      if (x.fout) alert(x.fout);
      load(host);
    });
}
document.getElementById("mkdir").onclick = () => {
  let n = prompt("Naam:");
  if (n) action({ actie: "mkdir", pad: host, naam: n });
};
document.getElementById("rename").onclick = () => {
  if (!selected) return;
  let n = prompt("Nieuwe naam:", selected.split("\\").pop());
  if (n) action({ actie: "rename", pad: selected, naam: n });
};
document.getElementById("remove").onclick = () => {
  if (selected && confirm("Verwijderen?"))
    action({ actie: "delete", pad: selected });
};
fetch("/monitors")
  .then((r) => r.json())
  .then((d) => {
    let m = document.getElementById("monitors");
    let all = document.createElement("button");
    all.textContent = "Alle schermen";
    m.append(all);
    d.monitors.forEach((x) => {
      let b = document.createElement("button");
      b.textContent = "Scherm " + (x.i + 1);
      m.append(b);
    });
  });

let resolution = document.getElementById("resolution");
function laadResoluties() {
  fetch("/config")
    .then((r) => r.json())
    .then((c) => {
      resolution.innerHTML = "";
      (c.resoluties || []).forEach((m) => {
        let o = document.createElement("option");
        o.value = m.w + "x" + m.h;
        o.textContent = m.w + " × " + m.h;
        if (c.res && m.w === c.res.w && m.h === c.res.h) o.selected = true;
        resolution.append(o);
      });
    });
}
resolution.onchange = () => {
  let p = resolution.value.split("x");
  fetch("/resolution", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ w: +p[0], h: +p[1] }),
  })
    .then((r) => r.json())
    .then((x) => {
      if (x.fout) alert(x.fout);
      laadResoluties();
      refreshScreen();
    });
};
laadResoluties();
