const inputQueue = [];
let inputBusy = false;
async function post(url, data) {
  const controller = new AbortController(),
    timer = setTimeout(() => controller.abort(), 5000);
  try {
    return await fetch(url, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(data),
      signal: controller.signal,
    });
  } finally {
    clearTimeout(timer);
  }
}
function enqueue(task) {
  inputQueue.push(task);
  pumpInput();
}
function send(input) {
  if (role === "Guest") return;
  const last = inputQueue[inputQueue.length - 1]?.input;
  if (last && input.t === "move" && last.t === "move") {
    Object.assign(last, input);
    return;
  }
  if (last && input.t === "wheel" && last.t === "wheel") {
    last.d += input.d;
    return;
  }
  enqueue({ input });
}
async function pumpInput() {
  if (inputBusy) return;
  inputBusy = true;
  while (inputQueue.length) {
    const task = inputQueue.shift();
    try {
      if (task.input) await post("/input", task.input);
      else await task.run();
    } catch (error) {
      console.warn(error);
    }
  }
  inputBusy = false;
}
const sendKey = (code, key, down) => send({ t: "key", code, key, down });
const isApple = /Mac|iPad|iPhone|iPod/.test(navigator.platform);
const modifierCodes = [
  "ShiftLeft",
  "ShiftRight",
  "ControlLeft",
  "ControlRight",
  "AltLeft",
  "AltRight",
  "MetaLeft",
  "MetaRight",
];
const namedCodes = [
  "Enter",
  "Backspace",
  "Tab",
  "Escape",
  "Delete",
  "Insert",
  "Home",
  "End",
  "PageUp",
  "PageDown",
  "ArrowLeft",
  "ArrowUp",
  "ArrowRight",
  "ArrowDown",
];
const heldKeys = new Map();
const clipboardSink = document.createElement("textarea");
clipboardSink.setAttribute("inputmode", "none");
clipboardSink.setAttribute("aria-hidden", "true");
clipboardSink.tabIndex = -1;
clipboardSink.style.cssText = "position:fixed;left:-1000px;top:0;opacity:0";
document.body.append(clipboardSink);
function forwardsKeys(event) {
  if (role === "Guest" || $("management").open || !$("drawer").hidden)
    return false;
  if (document.getElementById("stage").style.display === "none") return false;
  return (
    event.target === clipboardSink ||
    !event.target.closest?.("input,select,textarea")
  );
}
function releaseKey(id) {
  const sent = heldKeys.get(id);
  if (!sent) return false;
  heldKeys.delete(id);
  sendKey(sent.code, sent.key, false);
  return true;
}
document.onkeydown = (event) => {
  flushPendingCopy();
  if (!forwardsKeys(event)) return;
  let code = event.code,
    key = event.key;
  if (isApple && code.startsWith("Meta")) code = "ControlLeft";
  const altGraph = event.getModifierState("AltGraph");
  const combo = !altGraph && (event.ctrlKey || event.metaKey);
  if (
    (combo && key.toLowerCase() === "v") ||
    (event.shiftKey && code === "Insert")
  ) {
    clipboardSink.focus();
    return;
  }
  if (!(
    modifierCodes.includes(code) ||
    namedCodes.includes(code) ||
    /^F\d+$/.test(code) ||
    key.length === 1
  ))
    return;
  event.preventDefault();
  if (!modifierCodes.includes(code) && key.length === 1) {
    if (combo) {
      key = key.toLowerCase();
      code = "";
    }
    if (altGraph) ["ControlLeft", "AltLeft", "AltRight"].forEach(releaseKey);
  }
  sendKey(code, key, true);
  // macOS sends no keyup for keys pressed together with Command.
  if (isApple && event.metaKey && !modifierCodes.includes(code))
    sendKey(code, key, false);
  else heldKeys.set(event.code || event.key, { code, key });
};
document.onkeyup = (event) => {
  if (releaseKey(event.code || event.key)) event.preventDefault();
};
window.addEventListener("blur", () =>
  Array.from(heldKeys.keys()).forEach(releaseKey),
);
let remoteClipboardSequence = null,
  pendingCopy = null,
  flushAllowed = false;
async function setRemoteClipboard(text) {
  const result = await (
    await post("/clipboard-set", { type: "text", data: text })
  ).json();
  if (result.fout) throw new Error(result.fout);
  remoteClipboardSequence = result.seq;
}
document.addEventListener("paste", (event) => {
  if (!forwardsKeys(event)) return;
  event.preventDefault();
  if (role !== "Admin") return;
  const picture = Array.from(event.clipboardData.files).find((f) =>
    f.type.startsWith("image/"),
  );
  const text = event.clipboardData.getData("text/plain");
  clipboardSink.blur();
  const controlHeld = Array.from(heldKeys.values()).some((item) =>
    item.code.startsWith("Control"),
  );
  enqueue({
    run: async () => {
      if (picture) await putImage(picture);
      else if (text) await setRemoteClipboard(text);
      if (!controlHeld)
        await post("/input", {
          t: "key",
          code: "ControlLeft",
          key: "Control",
          down: true,
        });
      await post("/input", { t: "key", code: "", key: "v", down: true });
      await post("/input", { t: "key", code: "", key: "v", down: false });
      if (!controlHeld)
        await post("/input", {
          t: "key",
          code: "ControlLeft",
          key: "Control",
          down: false,
        });
    },
  });
});
const copyButton = document.createElement("button");
copyButton.type = "button";
copyButton.textContent = "Gekopieerde tekst overnemen";
copyButton.style.display = "none";
document.getElementById("keyboard").before(copyButton);
function copyWithCommand(text) {
  const focused = document.activeElement;
  clipboardSink.value = text;
  clipboardSink.focus();
  clipboardSink.select();
  clipboardSink.setSelectionRange(0, text.length);
  let copied = false;
  try {
    copied = document.execCommand("copy");
  } catch (error) {
    console.warn(error);
  }
  clipboardSink.value = "";
  clipboardSink.blur();
  if (focused !== clipboardSink) focused?.focus?.();
  return copied;
}
function clearPendingCopy() {
  pendingCopy = null;
  copyButton.style.display = "none";
}
async function copyToDevice(text) {
  if (window.isSecureContext && navigator.clipboard) {
    try {
      await navigator.clipboard.writeText(text);
      clearPendingCopy();
      return;
    } catch (error) {
      console.warn(error);
    }
  }
  if (copyWithCommand(text)) {
    clearPendingCopy();
    return;
  }
  // The browser wants a click or key press first.
  pendingCopy = text;
  flushAllowed = document.hasFocus();
  copyButton.style.display = "";
}
function flushPendingCopy() {
  if (pendingCopy !== null && flushAllowed && copyWithCommand(pendingCopy))
    clearPendingCopy();
}
copyButton.onclick = () => {
  if (copyWithCommand(pendingCopy)) clearPendingCopy();
};
document.addEventListener(
  "pointerdown",
  (event) => {
    if (event.target !== copyButton) flushPendingCopy();
  },
  true,
);
window.addEventListener("blur", () => (flushAllowed = false));
async function fetchRemoteClipboard() {
  return (await fetch("/clipboard-get", { cache: "no-store" })).json();
}
async function pollClipboard() {
  try {
    const { seq } = await (
      await fetch("/clipboard-seq", { cache: "no-store" })
    ).json();
    if (remoteClipboardSequence !== null && seq !== remoteClipboardSequence) {
      const data = await fetchRemoteClipboard();
      if (data.type === "text") await copyToDevice(data.data);
    }
    remoteClipboardSequence = seq;
  } catch (error) {
    console.warn(error);
  }
  setTimeout(pollClipboard, 500);
}
if (role === "Admin") pollClipboard();
const shortcuts = [
  ["Taakbeheer (Ctrl+Shift+Esc)", ["ControlLeft", "ShiftLeft", "Escape"]],
  ["Startmenu (Win)", ["MetaLeft"]],
  ["Ander venster (Alt+Tab)", ["AltLeft", "Tab"]],
  ["Bureaublad (Win+D)", ["MetaLeft", "d"]],
  ["Verkenner (Win+E)", ["MetaLeft", "e"]],
  ["Uitvoeren (Win+R)", ["MetaLeft", "r"]],
  ["Venster sluiten (Alt+F4)", ["AltLeft", "F4"]],
];
const shortcutSelect = document.getElementById("shortcut");
shortcutSelect.append(
  new Option("Stuur toetsen…", ""),
  ...shortcuts.map((item, index) => new Option(item[0], index)),
);
shortcutSelect.onchange = () => {
  const keys = shortcuts[shortcutSelect.value]?.[1] || [];
  const press = (name, down) =>
    name.length === 1 ? sendKey("", name, down) : sendKey(name, name, down);
  keys.forEach((name) => press(name, true));
  keys
    .slice()
    .reverse()
    .forEach((name) => press(name, false));
  shortcutSelect.value = "";
  shortcutSelect.blur();
};
img.ondragstart = (event) => event.preventDefault();
