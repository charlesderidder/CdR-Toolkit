const roles = { Admin: "Beheerder", Support: "Ondersteuning", Guest: "Gast" };
$("identity").textContent = "Aangemeld als " + roles[role];
$("stage").before($("jobs"));
$("remoteList").before($("download").parentElement);
$("keyboard").addEventListener("click", () => {
  drawer.hidden = true;
  $("touchPanel").hidden = true;
});
if (role !== "Admin") {
  for (const name of [
    "filesTab",
    "manage",
    "clipGet",
    "clipSet",
    "audioToggle",
  ])
    $(name).hidden = true;
  copyButton.hidden = true;
}
if (role === "Guest") {
  $("inputs").hidden = true;
  $("screenSettings").hidden = true;
  $("qualitySettings").hidden = true;
}
const manageDialog = $("management");
function entry(parent, title, subtitle) {
  const row = document.createElement("section"),
    titleEl = document.createElement("strong"),
    small = document.createElement("small");
  titleEl.textContent = title;
  small.textContent = subtitle;
  row.append(titleEl, small);
  parent.append(row);
  return row;
}
function report(error) {
  $("feedback").textContent = error.message || error;
}
async function loadSessions() {
  const res = await fetch("/sessions", { cache: "no-store" });
  if (!res.ok) throw Error("Geen toegang tot sessies");
  const data = await res.json();
  $("sessionList").replaceChildren();
  for (const session of data.sessions) {
    const own = session.id === data.current;
    const row = entry(
      $("sessionList"),
      session.username +
        (session.recent ? "" : " (inactief)") +
        (own ? " · dit apparaat" : ""),
      roles[session.role] + " · " + session.ip + " · sinds " + session.since,
    );
    if (!own)
      control(row, "Verbreken", async () => {
        if (!confirm("Sessie van " + session.username + " verbreken?")) return;
        const result = await post("/sessions", { id: session.id });
        if (result.ok) await loadSessions();
        else report("Verbreken mislukt");
      });
  }
}
async function changePC(action, pc) {
  const result = await (await post("/computers", { action, pc })).json();
  if (result.fout) {
    report(result.fout);
    return;
  }
  report(
    {
      save: "Computer opgeslagen.",
      delete: "Computer verwijderd.",
      wake: "Wake-on-LAN-pakket verzonden naar " + pc.name + ".",
    }[action],
  );
  if (action !== "wake") {
    $("pcForm").reset();
    await loadComputers();
  }
}
let computers = [];
async function loadComputers() {
  const response = await fetch("/computers", { cache: "no-store" });
  if (!response.ok) throw Error("Adresboek niet beschikbaar");
  computers = await response.json();
  $("pcList").replaceChildren();
  if (!computers.length)
    $("pcList").textContent = "Voeg hieronder je eerste computer toe.";
  for (const pc of computers) {
    const row = entry(
      $("pcList"),
      pc.name,
      pc.host + (pc.mac ? " · " + pc.mac : ""),
    );
    if (/^[a-z0-9.-]+$/i.test(pc.host))
      control(row, "Verbinden", () =>
        window.open(
          "http://" + pc.host + ":8765/",
          "_blank",
          "noopener,noreferrer",
        ),
      );
    if (pc.mac)
      control(row, "Wekken", () => changePC("wake", pc).catch(report));
    control(row, "Bewerken", () => {
      $("pcName").value = pc.name;
      $("pcHost").value = pc.host;
      $("pcMac").value = pc.mac;
      $("pcName").focus();
    });
    control(row, "Verwijderen", () => {
      if (confirm(pc.name + " verwijderen?"))
        changePC("delete", pc).catch(report);
    });
  }
}
$("pcForm").onsubmit = (e) => {
  e.preventDefault();
  const pc = {
    name: $("pcName").value.trim(),
    host: $("pcHost").value.trim().toLowerCase(),
    mac: $("pcMac").value.trim(),
  };
  if (
    computers.some((item) => item.host === pc.host) &&
    !confirm(pc.host + " bijwerken?")
  )
    return;
  changePC("save", pc).catch(report);
};
$("manage").onclick = () => {
  if (role !== "Admin") return;
  drawer.hidden = true;
  $("touchPanel").hidden = true;
  manageDialog.showModal();
  report("");
  loadSessions().catch(report);
  loadComputers().catch(report);
};
$("done").onclick = () => manageDialog.close();
setInterval(() => {
  if (manageDialog.open) loadSessions().catch(report);
}, 5000);
