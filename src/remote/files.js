const monitorContainer = document.getElementById("monitors");
function paintMonitorSelection(active) {
  const buttons = Array.from(monitorContainer.querySelectorAll("button"));
  if (!buttons.length) return;
  buttons[0].classList.toggle("selected-screen", active === null);
  buttons
    .slice(1)
    .forEach((button, index) =>
      button.classList.toggle(
        "selected-screen",
        active === null || active.includes(index),
      ),
    );
}
async function changeMonitorSelection(selection) {
  try {
    const response = await fetch("/monitor", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(selection),
    });
    const result = await response.json();
    if (!response.ok)
      throw new Error(result.fout || "Schermkeuze wijzigen mislukt");
    paintMonitorSelection(result.active);
  } catch (error) {
    alert(error.message);
  }
}
function wireMonitorButtons() {
  const buttons = Array.from(monitorContainer.querySelectorAll("button"));
  if (!buttons.length) return;
  buttons[0].onclick = () => changeMonitorSelection({ all: true });
  buttons.slice(1).forEach((button, index) => {
    button.onclick = () => changeMonitorSelection({ toggle: index });
  });
  fetch("/monitors")
    .then((response) => response.json())
    .then((data) => paintMonitorSelection(data.active))
    .catch((error) => alert("Schermstatus ophalen mislukt: " + error.message));
}
new MutationObserver(wireMonitorButtons).observe(monitorContainer, {
  childList: true,
});
wireMonitorButtons();

const filePicker = document.getElementById("picker");
const localFilesList = document.getElementById("localList");
const remoteFilesList = document.getElementById("remoteList");
const localPanel = localFilesList.closest(".panel");
const localActions = filePicker.parentElement;
const remoteHint = document.createElement("div");
remoteHint.className = "hint";
remoteHint.textContent =
  "Sleep bestanden naar rechts om ze naar dit apparaat te kopiëren.";
remoteFilesList.parentElement.insertBefore(remoteHint, remoteFilesList);
const chooseLocal = document.createElement("button");
chooseLocal.type = "button";
chooseLocal.textContent = "Lokale map kiezen";
localActions.insertBefore(chooseLocal, filePicker);
filePicker.style.display = "none";
filePicker.setAttribute("webkitdirectory", "");
filePicker.setAttribute("directory", "");
const localCrumb = document.createElement("div");
localCrumb.className = "crumb";
localCrumb.id = "localCrumb";
localPanel.insertBefore(localCrumb, localFilesList);
const localHint = document.createElement("div");
localHint.className = "hint";
localPanel.insertBefore(localHint, localFilesList);
let localRootHandle = null;
let localFiles = [];
let fallbackRoot = "";
let localPath = [];
let visibleLocalEntries = [];
let selectedLocalPaths = new Set();
const touchCapable = "ontouchstart" in window || navigator.maxTouchPoints > 0;
let activeTouchDrag = null,
  suppressedTouchClick = null;
const touchDragPreview = document.createElement("div");
touchDragPreview.className = "touch-drag-preview";
touchDragPreview.style.display = "none";
document.body.append(touchDragPreview);
function clearTouchDrag() {
  activeTouchDrag = null;
  touchDragPreview.style.display = "none";
  remoteFilesList.classList.remove("drop-target");
  localFilesList.classList.remove("drop-target");
}
function wireTouchDrag(row, source, entry) {
  row.classList.add("file-entry");
  row.draggable = true;
  row.addEventListener("pointerdown", (event) => {
    if (
      event.target.closest("button") ||
      event.pointerType !== "touch" ||
      event.button !== 0
    )
      return;
    activeTouchDrag = {
      row,
      source,
      entry,
      pointerId: event.pointerId,
      startX: event.clientX,
      startY: event.clientY,
      started: false,
    };
    row.setPointerCapture(event.pointerId);
  });
  row.addEventListener("click", (event) => {
    if (suppressedTouchClick !== row) return;
    event.preventDefault();
    event.stopImmediatePropagation();
    suppressedTouchClick = null;
  });
}
window.addEventListener("pointermove", (event) => {
  const drag = activeTouchDrag;
  if (!drag || event.pointerId !== drag.pointerId) return;
  if (
    !drag.started &&
    Math.hypot(event.clientX - drag.startX, event.clientY - drag.startY) < 10
  )
    return;
  drag.started = true;
  event.preventDefault();
  const target = document
    .elementFromPoint(event.clientX, event.clientY)
    ?.closest("#remoteList,#localList");
  remoteFilesList.classList.toggle(
    "drop-target",
    target === remoteFilesList && drag.source === "local",
  );
  localFilesList.classList.toggle(
    "drop-target",
    target === localFilesList && drag.source === "remote",
  );
  touchDragPreview.textContent = "📄 " + drag.entry.name;
  touchDragPreview.style.left = event.clientX + 12 + "px";
  touchDragPreview.style.top = event.clientY + 12 + "px";
  touchDragPreview.style.display = "block";
});
window.addEventListener("pointerup", (event) => {
  const drag = activeTouchDrag;
  if (!drag || event.pointerId !== drag.pointerId) return;
  const target = document
    .elementFromPoint(event.clientX, event.clientY)
    ?.closest("#remoteList,#localList");
  clearTouchDrag();
  if (!drag.started) return;
  suppressedTouchClick = drag.row;
  setTimeout(() => {
    if (suppressedTouchClick === drag.row) suppressedTouchClick = null;
  }, 500);
  if (drag.source === "local" && target === remoteFilesList)
    uploadFiles([drag.entry]);
  if (drag.source === "remote" && target === localFilesList)
    receiveRemoteFile(drag.entry.path);
});
window.addEventListener("pointercancel", (event) => {
  if (activeTouchDrag?.pointerId === event.pointerId) clearTouchDrag();
});
function crumbButton(container, label, callback) {
  const button = document.createElement("button");
  button.type = "button";
  button.textContent = label;
  button.onclick = callback;
  container.append(button);
}
function drawRemoteCrumb(path) {
  const container = document.getElementById("crumb");
  container.replaceChildren();
  crumbButton(container, "Deze computer", () => load(""));
  if (!path) return;
  let current = "";
  path
    .split("\\")
    .filter(Boolean)
    .forEach((part) => {
      current = current
        ? joinRemotePath(current, part)
        : part.endsWith(":")
          ? part + "\\"
          : part;
      const target = current;
      crumbButton(container, part, () => load(target));
    });
}
function joinRemotePath(parent, name) {
  return parent ? parent.replace(/[\\/]+$/, "") + "\\" + name : name;
}
load = async function (path) {
  try {
    const response = await fetch(
      "/fs/list?pad=" + encodeURIComponent(path || ""),
    );
    const data = await response.json();
    if (!response.ok || data.fout)
      throw new Error(data.fout || "Map openen mislukt");
    host = data.pad;
    rememberFolder(host);
    selected = null;
    remoteFilesList.replaceChildren();
    drawRemoteCrumb(host);
    for (const item of data.items) {
      const row = document.createElement("div");
      row.className = "row" + (item.dir ? " folder" : "");
      row.textContent = (item.dir ? "📁 " : "📄 ") + item.naam;
      const itemPath = joinRemotePath(host, item.naam);
      decorate(row, item, itemPath);
      if (item.dir) {
        row.onclick = () => load(itemPath);
      } else {
        wireTouchDrag(row, "remote", { path: itemPath, name: item.naam });
        row.onclick = () => {
          if (suppressedTouchClick === row) return;
          remoteList
            .querySelectorAll(".row")
            .forEach((entry) => entry.classList.remove("on"));
          row.classList.add("on");
          selected = itemPath;
        };
        row.ondragstart = (event) => {
          event.dataTransfer.setData("application/x-cdr-remote-file", itemPath);
          event.dataTransfer.effectAllowed = "copy";
        };
      }
      remoteFilesList.append(row);
    }
  } catch (error) {
    alert(error.message);
  }
};
function localFileParts(file) {
  const parts = (file.webkitRelativePath || file.name).split(/[\\\\/]/);
  if (fallbackRoot && parts[0] === fallbackRoot) parts.shift();
  return parts;
}
async function currentLocalDirectory() {
  let directory = localRootHandle;
  for (const part of localPath)
    directory = await directory.getDirectoryHandle(part);
  return directory;
}
async function getLocalEntries() {
  const entries = new Map();
  if (localRootHandle) {
    const directory = await currentLocalDirectory();
    for await (const [name, handle] of directory.entries()) {
      entries.set(name, {
        name,
        dir: handle.kind === "directory",
        handle,
        key: [...localPath, name].join("/"),
      });
    }
  } else {
    for (const file of localFiles) {
      const parts = localFileParts(file);
      if (
        parts.length <= localPath.length ||
        !localPath.every((part, index) => parts[index] === part)
      )
        continue;
      const rest = parts.slice(localPath.length);
      if (rest.length > 1) {
        if (!entries.has(rest[0]))
          entries.set(rest[0], {
            name: rest[0],
            dir: true,
            key: [...localPath, rest[0]].join("/"),
          });
      } else {
        entries.set(rest[0], {
          name: rest[0],
          dir: false,
          file,
          key: [...localPath, rest[0]].join("/"),
        });
      }
    }
  }
  return Array.from(entries.values()).sort(
    (a, b) => Number(b.dir) - Number(a.dir) || a.name.localeCompare(b.name),
  );
}
function drawLocalCrumb() {
  localCrumb.replaceChildren();
  const rootName = localRootHandle
    ? localRootHandle.name
    : fallbackRoot || "Lokale bestanden";
  crumbButton(localCrumb, rootName, () => {
    localPath = [];
    selectedLocalPaths.clear();
    renderLocal();
  });
  localPath.forEach((part, index) => {
    crumbButton(localCrumb, part, () => {
      localPath = localPath.slice(0, index + 1);
      selectedLocalPaths.clear();
      renderLocal();
    });
  });
}
async function renderLocal() {
  try {
    visibleLocalEntries = await getLocalEntries();
    localFilesList.replaceChildren();
    drawLocalCrumb();
    localHint.textContent = localRootHandle
      ? "Sleep bestanden naar links om ze naar de externe pc te kopiëren; ontvangen bestanden worden in deze map opgeslagen."
      : "Sleep bestanden naar links om ze naar de externe pc te kopiëren. Ontvangen bestanden worden via de browserdownloads opgeslagen.";
    for (const entry of visibleLocalEntries) {
      const row = document.createElement("div");
      row.className =
        "row" +
        (entry.dir ? " folder" : "") +
        (selectedLocalPaths.has(entry.key) ? " on" : "");
      row.textContent = (entry.dir ? "📁 " : "📄 ") + entry.name;
      if (entry.dir) {
        localFolderButton(row, entry);
        row.onclick = () => {
          localPath.push(entry.name);
          selectedLocalPaths.clear();
          renderLocal();
        };
      } else {
        wireTouchDrag(row, "local", entry);
        row.onclick = () => {
          selectedLocalPaths.has(entry.key)
            ? selectedLocalPaths.delete(entry.key)
            : selectedLocalPaths.add(entry.key);
          row.classList.toggle("on", selectedLocalPaths.has(entry.key));
        };
        row.ondragstart = (event) => {
          event.dataTransfer.setData("application/x-cdr-local-file", entry.key);
          event.dataTransfer.effectAllowed = "copy";
        };
      }
      localFilesList.append(row);
    }
  } catch (error) {
    alert("Lokale map kon niet worden gelezen: " + error.message);
  }
}
chooseLocal.onclick = async () => {
  if (typeof window.showDirectoryPicker === "function") {
    try {
      localRootHandle = await window.showDirectoryPicker({ mode: "readwrite" });
      localFiles = [];
      fallbackRoot = "";
      localPath = [];
      selectedLocalPaths.clear();
      await renderLocal();
    } catch (error) {
      if (error.name !== "AbortError")
        alert("Lokale map openen mislukt: " + error.message);
    }
  } else {
    filePicker.click();
  }
};
filePicker.onchange = () => {
  localFiles = Array.from(filePicker.files);
  localRootHandle = null;
  fallbackRoot = localFiles[0]?.webkitRelativePath.split("/")[0] || "";
  localPath = [];
  selectedLocalPaths.clear();
  renderLocal();
};
document.getElementById("upload").onclick = () => {
  uploadFiles(
    visibleLocalEntries.filter(
      (entry) => !entry.dir && selectedLocalPaths.has(entry.key),
    ),
  );
};
remoteFilesList.addEventListener("dragover", (event) => {
  event.preventDefault();
  remoteFilesList.classList.add("drop-target");
});
remoteFilesList.addEventListener("dragleave", () =>
  remoteFilesList.classList.remove("drop-target"),
);
remoteFilesList.addEventListener("drop", async (event) => {
  event.preventDefault();
  remoteFilesList.classList.remove("drop-target");
  const key = event.dataTransfer.getData("application/x-cdr-local-file");
  const entry = visibleLocalEntries.find((item) => item.key === key);
  if (entry) {
    await uploadFiles([entry]);
    return;
  }
  if (event.dataTransfer.files.length)
    await uploadFiles(
      Array.from(event.dataTransfer.files).map((file) => ({
        file,
        name: file.name,
      })),
    );
});
function triggerBrowserDownload(blob, name) {
  const url = URL.createObjectURL(blob);
  const link = document.createElement("a");
  link.href = url;
  link.download = name;
  document.body.append(link);
  link.click();
  link.remove();
  setTimeout(() => URL.revokeObjectURL(url), 60000);
}
localFilesList.addEventListener("dragover", (event) => {
  event.preventDefault();
  localFilesList.classList.add("drop-target");
});
localFilesList.addEventListener("dragleave", () =>
  localFilesList.classList.remove("drop-target"),
);
localFilesList.addEventListener("drop", (event) => {
  event.preventDefault();
  localFilesList.classList.remove("drop-target");
  const path = event.dataTransfer.getData("application/x-cdr-remote-file");
  if (path) receiveRemoteFile(path);
});
renderLocal();
