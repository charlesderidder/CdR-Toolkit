function control(container, text, action) {
  const button = document.createElement("button");
  button.textContent = text;
  button.onclick = async (e) => {
    e.stopPropagation();
    try {
      await action();
    } catch (error) {
      alert(error.message);
    }
  };
  container.append(button);
  return button;
}
const table = Uint32Array.from({ length: 256 }, (_, c) => {
  for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
  return c;
});
function crc(bytes) {
  let v = -1;
  for (const b of bytes) v = table[(v ^ b) & 255] ^ (v >>> 8);
  return (v ^ -1) >>> 0;
}
const jobs = [],
  block = 1024 * 1024;
let running = false;
function queue(name, run) {
  const row = document.createElement("div"),
    label = document.createElement("span"),
    progress = document.createElement("progress");
  row.className = "job";
  label.textContent = name + " · wacht";
  row.append(label, progress);
  const job = {
    run,
    row,
    label,
    progress,
    name,
    id: Array.from(crypto.getRandomValues(new Uint32Array(4))).join("-"),
  };
  job.pause = control(row, "Pauze", () => {
    job.paused = !job.paused;
    job.pause.textContent = job.paused ? "Hervat" : "Pauze";
    job.wake?.();
  });
  job.cancel = control(row, "Annuleer", () => {
    job.cancelled = true;
    job.wake?.();
  });
  $("jobs").hidden = false;
  $("jobs").append(row);
  jobs.push(job);
  processJobs();
}
async function processJobs() {
  if (running) return;
  running = true;
  while (jobs.length) {
    const j = jobs.shift();
    try {
      await checkpoint(j);
      j.label.textContent = j.name + " · voorbereiden…";
      await j.run(j);
      j.progress.value = 1;
      j.label.textContent = j.name + " · gereed";
      setTimeout(() => clearJob(j), 4500);
    } catch (e) {
      j.label.textContent = j.name + " · " + e.message;
      j.label.title = j.label.textContent;
      control(j.row, "Sluit", () => clearJob(j));
    } finally {
      j.pause.remove();
      j.cancel.remove();
      if (j.open) await transfer(j, "cancel").catch(() => {});
    }
  }
  running = false;
  await renderLocal();
  if (host) await load(host);
}
function clearJob(j) {
  j.row.remove();
  $("jobs").hidden = !$("jobs").children.length;
}
async function checkpoint(j) {
  while (j.paused && !j.cancelled) {
    await new Promise((r) => (j.wake = r));
    j.start = null;
  }
  if (j.cancelled) throw Error("Geannuleerd");
}
function update(j, offset, size) {
  if (!j.start) {
    j.start = performance.now();
    j.base = offset;
  }
  const speed =
    ((offset - j.base) * 1000) / Math.max(1, performance.now() - j.start);
  j.progress.value = size ? offset / size : 1;
  j.label.textContent =
    j.name +
    " · " +
    Math.floor(j.progress.value * 100) +
    "%" +
    (speed
      ? " · " +
        (speed / 1e6).toFixed(2) +
        " MB/s · " +
        Math.ceil((size - offset) / speed) +
        " s"
      : "");
}
async function transfer(j, op, params = {}, body) {
  const res = await fetch(
    "/fs/transfer?" + new URLSearchParams({ op, id: j.id, ...params }),
    { method: "POST", body },
  );
  if (!res.ok) throw Error((await res.json()).fout || "Overdracht mislukt");
  if (op === "cancel") return;
  if (op === "read") {
    const bytes = new Uint8Array(await res.arrayBuffer());
    if (String(crc(bytes)) !== res.headers.get("X-CRC"))
      throw Error("Controle mislukt");
    return bytes;
  }
  return res.json();
}
function conflict(name) {
  const next = prompt(
    name +
      " bestaat al. Behoud de naam om te vervangen, kies een nieuwe naam of annuleer om over te slaan.",
    name,
  );
  if (!next) throw Error("Overgeslagen");
  if (/[\\/:]/.test(next) || next === "." || next === "..")
    throw Error("Ongeldige naam");
  return next;
}
function upload(file, dir) {
  queue("↑ " + file.name, async (j) => {
    let name = file.name,
      replace = 0;
    while (
      (await transfer(j, "upload", { pad: joinRemotePath(dir, name), replace }))
        .exists
    ) {
      const next = conflict(name);
      replace = Number(next === name);
      name = next;
    }
    j.open = true;
    update(j, 0, file.size);
    for (let offset = 0; offset < file.size; offset += block) {
      await checkpoint(j);
      const part = file.slice(offset, offset + block),
        bytes = new Uint8Array(await part.arrayBuffer());
      let body = part;
      if (window.CompressionStream && part.size > 512) {
        const packed = await new Response(
          part.stream().pipeThrough(new CompressionStream("gzip")),
        ).blob();
        if (packed.size < part.size) body = packed;
      }
      await transfer(
        j,
        "write",
        { offset, gzip: Number(body !== part), crc: crc(bytes) },
        body,
      );
      update(j, offset + part.size, file.size);
    }
    await checkpoint(j);
    await transfer(j, "finish", { offset: file.size });
    j.open = false;
  });
}
async function uploadFiles(entries, dir = host) {
  if (!dir) return alert("Kies eerst een externe map");
  if (!entries.length) return alert("Selecteer bestanden");
  for (const entry of entries)
    upload(entry.file || (await entry.handle.getFile()), dir);
}
function localFolderButton(row, entry) {
  const btn = control(row, "↑ map", async () => {
    if (!host) throw Error("Kies een externe map");
    const dest = host;
    if (entry.handle) await walk(entry.handle, dest);
    else
      for (const file of localFiles) {
        const parts = localFileParts(file);
        if (parts.slice(0, localPath.length + 1).join("/") === entry.key)
          upload(
            file,
            joinRemotePath(dest, parts.slice(localPath.length, -1).join("\\")),
          );
      }
  });
  row.prepend(btn);
}
async function walk(handle, parent) {
  const dir = joinRemotePath(parent, handle.name);
  const result = await (
    await post("/fs/action", { actie: "mkdir", pad: parent, naam: handle.name })
  ).json();
  if (result.fout) throw Error(result.fout);
  for await (const child of handle.values()) {
    if (child.kind === "directory") await walk(child, dir);
    else upload(await child.getFile(), dir);
  }
}
function receiveRemoteFile(path, folder = false) {
  const target = localRootHandle ? currentLocalDirectory() : null;
  let name = path.split("\\").pop() + (folder ? ".zip" : "");
  queue("↓ " + name, async (j) => {
    let writer;
    const chunks = [];
    try {
      if (target) {
        const dir = await target;
        while (true) {
          try {
            await dir.getFileHandle(name);
          } catch (e) {
            if (e.name === "NotFoundError") break;
            throw e;
          }
          const next = conflict(name);
          if (next === name) break;
          name = next;
        }
        writer = await (
          await dir.getFileHandle(name, { create: true })
        ).createWritable();
      }
      const { size } = await transfer(j, "download", { pad: path });
      j.open = true;
      update(j, 0, size);
      for (let offset = 0; offset < size;) {
        await checkpoint(j);
        const bytes = await transfer(j, "read", { offset });
        if (!bytes.length || offset + bytes.length > size)
          throw Error("Bestand gewijzigd");
        if (writer) await writer.write(bytes);
        else chunks.push(bytes);
        offset += bytes.length;
        update(j, offset, size);
      }
      await checkpoint(j);
      if (writer) await writer.close();
      else triggerBrowserDownload(new Blob(chunks), name);
    } catch (e) {
      await writer?.abort().catch(() => {});
      throw e;
    }
  });
}
$("download").onclick = () => {
  if (selected) receiveRemoteFile(selected);
  else alert("Selecteer een bestand");
};
const favorites = document.createElement("select");
favorites.setAttribute("aria-label", "Favorieten en recente mappen");
remoteHint.before(favorites);
function rememberFolder(path) {
  let recent = pref("recent", []);
  if (path) {
    recent = [path, ...recent.filter((x) => x !== path)].slice(0, 8);
    save("recent", recent);
  }
  favorites.replaceChildren(new Option("Favorieten & recent", ""));
  for (const p of pref("favorites", [])) favorites.add(new Option("★ " + p, p));
  for (const p of recent) favorites.add(new Option(p, p));
}
favorites.onchange = () => load(favorites.value);
control($("download").parentNode, "★", () => {
  if (host) {
    const list = pref("favorites", []);
    save(
      "favorites",
      list.includes(host) ? list.filter((x) => x !== host) : [host, ...list],
    );
    rememberFolder(host);
  }
});
function decorate(row, item, path) {
  row.title = item.naam + " · " + item.gewijzigd + " · " + item.grootte + " B";
  if (!host) return;
  if (item.dir) {
    row.prepend(control(row, "↓ ZIP", () => receiveRemoteFile(path, true)));
    return;
  }
  const image = /\.(jpg|jpeg|png|gif|webp)$/i.test(path);
  if (image && item.grootte < 16000000 && /\.(jpe?g|png)$/i.test(path)) {
    const thumb = new Image();
    thumb.loading = "lazy";
    thumb.src = "/fs/thumb?pad=" + encodeURIComponent(path);
    thumb.onerror = () => thumb.remove();
    row.prepend(thumb);
  }
  if (
    item.grootte <= 20000000 &&
    (image || /\.(txt|log|csv|json|xml|md|pdf|ini|rs|js|css|html)$/i.test(path))
  ) {
    row.prepend(
      control(row, "Bekijk", async () => {
        const r = await fetch("/fs/download?pad=" + encodeURIComponent(path));
        if (!r.ok) throw Error("Lezen mislukt");
        const pdf = /\.pdf$/i.test(path),
          el = document.createElement(image ? "img" : pdf ? "iframe" : "pre");
        if (image || pdf) {
          const url = URL.createObjectURL(
            new Blob([await r.arrayBuffer()], {
              type: pdf ? "application/pdf" : "image/" + path.split(".").pop(),
            }),
          );
          el.src = url;
          $("preview").onclose = () => URL.revokeObjectURL(url);
        } else el.textContent = (await r.text()).slice(0, 250000);
        $("content").replaceChildren(el);
        $("preview").showModal();
      }),
    );
  }
}
const single = document.createElement("input");
single.type = "file";
single.multiple = true;
control(localActions, "Bestanden kiezen", () => single.click());
single.onchange = () => {
  localFiles = Array.from(single.files);
  localRootHandle = null;
  fallbackRoot = "";
  localPath = [];
  selectedLocalPaths.clear();
  renderLocal();
};
control(localActions, "Hele map ↑", async () => {
  if (!host) throw Error("Kies een externe map");
  if (localRootHandle) await walk(await currentLocalDirectory(), host);
  else
    for (const f of localFiles) {
      const parts = f.webkitRelativePath?.split("/") || [];
      upload(
        f,
        parts.length > 1
          ? joinRemotePath(host, parts.slice(0, -1).join("\\"))
          : host,
      );
    }
});
if (role === "Admin") stageDrop();
function stageDrop() {
  const target = $("stage");
  target.ondragover = (e) => e.preventDefault();
  target.ondrop = async (e) => {
    e.preventDefault();
    const files = Array.from(e.dataTransfer.files);
    if (!files.length) return;
    const { pad } = await (await fetch("/fs/desktop")).json();
    if (!pad) return alert("Bureaublad niet gevonden");
    if (
      confirm(
        files.length + " bestand(en) naar het externe bureaublad kopiëren?",
      )
    )
      for (const file of files) upload(file, pad);
  };
}
async function putImage(blob) {
  if (blob.size > 16000000) throw Error("Afbeelding te groot");
  const data = await new Promise((ok, fail) => {
    const reader = new FileReader();
    reader.onload = () => ok(reader.result.split(",")[1]);
    reader.onerror = fail;
    reader.readAsDataURL(blob);
  });
  const result = await (
    await post("/clipboard-set", { type: "image", data })
  ).json();
  if (result.fout) throw Error(result.fout);
  remoteClipboardSequence = result.seq;
}
$("clipGet").onclick = async () => {
  try {
    const data = await fetchRemoteClipboard();
    if (data.type === "text") return await copyToDevice(data.data);
    if (data.type !== "image") throw Error("Klembord is leeg");
    const blob = new Blob(
      [Uint8Array.from(atob(data.data), (c) => c.charCodeAt(0))],
      { type: "image/png" },
    );
    try {
      await navigator.clipboard.write([
        new ClipboardItem({ "image/png": blob }),
      ]);
    } catch {
      triggerBrowserDownload(blob, "klembord.png");
    }
  } catch (e) {
    alert(e.message);
  }
};
$("clipSet").onclick = async () => {
  try {
    let text;
    if (navigator.clipboard?.read) {
      const items = await navigator.clipboard.read().catch(() => []);
      for (const item of items) {
        if (item.types.includes("image/png"))
          return await putImage(await item.getType("image/png"));
        if (item.types.includes("text/plain"))
          text = await (await item.getType("text/plain")).text();
      }
    } else if (navigator.clipboard?.readText) {
      text = await navigator.clipboard.readText().catch(() => null);
    }
    text ||= prompt("Plak hier de tekst voor de host:");
    if (text) await setRemoteClipboard(text);
  } catch (e) {
    alert(e.message);
  }
};
