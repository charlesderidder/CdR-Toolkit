const quality = $("quality"),
  live = $("live"),
  transport = $("transport");
let peer = null,
  playing = false,
  previous = null,
  started = Date.now(),
  lastMotion = Date.now(),
  received = 0;
transport.value = pref("transport", "auto");
transport.onchange = () => {
  save("transport", transport.value);
  refreshScreen();
};
quality.onchange = () => {
  save("quality", quality.value);
  return post("/quality", { quality: +quality.value }).catch(() =>
    alert("Kwaliteit wijzigen mislukt"),
  );
};
if (role !== "Guest" && pref("quality", null)) {
  quality.value = pref("quality", "55");
  quality.onchange();
}
function fallback() {
  const old = peer;
  peer = null;
  old?.close();
  waiting = false;
  playing = false;
  previous = null;
  live.srcObject = null;
  img.style.opacity = 1;
  img.src = safariMode
    ? "/screen.jpg?t=" + Date.now()
    : "/stream.mjpg?retry=" + Date.now();
}
let waiting = false,
  jpegWidth = 16,
  jpegHeight = 9;
img.onload = () => {
  waiting = false;
  if (img.naturalWidth && img.naturalHeight) {
    jpegWidth = img.naturalWidth;
    jpegHeight = img.naturalHeight;
  }
};
img.onerror = () => {
  waiting = false;
  setTimeout(() => {
    if (!playing && !safariMode) img.src = "/stream.mjpg?retry=" + Date.now();
  }, 1500);
};
setInterval(() => {
  if (safariMode && !playing && !waiting) {
    waiting = true;
    img.src = "/screen.jpg?t=" + Date.now();
  }
}, 85);
async function refreshScreen() {
  fallback();
  if (transport.value === "jpeg" || !window.RTCPeerConnection) return;
  let pc;
  try {
    pc = peer = new RTCPeerConnection({ iceServers: [] });
    const trans = pc.addTransceiver("video", { direction: "recvonly" });
    const codecs = window.RTCRtpReceiver?.getCapabilities?.(
      "video",
    )?.codecs.filter(
      (c) =>
        c.mimeType.toLowerCase() === "video/h264" &&
        c.sdpFmtpLine?.includes("packetization-mode=1"),
    );
    if (codecs?.length && trans.setCodecPreferences)
      trans.setCodecPreferences(codecs);
    pc.ontrack = ({ track }) => {
      if (peer === pc) {
        live.srcObject = new MediaStream([track]);
        live.play().catch(() => {});
      }
    };
    live.onplaying = () => {
      if (peer !== pc || !live.videoWidth) return;
      playing = true;
      previous = null;
      lastMotion = Date.now();
      img.style.opacity = 0;
      img.removeAttribute("src");
    };
    pc.onconnectionstatechange = () => {
      if (pc === peer && ["failed", "closed"].includes(pc.connectionState))
        fallback();
    };
    setTimeout(() => {
      if (peer === pc && !playing) fallback();
    }, 14000);
    await pc.setLocalDescription(await pc.createOffer());
    if (pc.iceGatheringState !== "complete")
      await new Promise((resolve) => {
        pc.onicegatheringstatechange = () => {
          if (pc.iceGatheringState === "complete") resolve();
        };
        setTimeout(resolve, 2000);
      });
    if (pc !== peer) return;
    const response = await post("/rtc", pc.localDescription);
    if (!response.ok) throw Error();
    await pc.setRemoteDescription(await response.json());
  } catch {
    if (pc === peer) fallback();
  }
}
$("refresh").onclick = refreshScreen;
refreshScreen();
window.addEventListener("pagehide", () => peer?.close());
window.addEventListener("pageshow", (e) => {
  if (e.persisted) refreshScreen();
});
async function stats() {
  const status = $("streamStatus"),
    now = Date.now();
  try {
    const response = await fetch("/stats", {
      cache: "no-store",
      signal: AbortSignal.timeout?.(4000),
    });
    if (response.status === 401) {
      peer?.close();
      location.replace("/");
      return;
    }
    const info = await response.json();
    let ms = Date.now() - now,
      frames = info.sequence,
      bytes = info.bytes,
      label = safariMode ? "JPEG" : "MJPEG",
      loss = "";
    if (+quality.value !== info.quality) quality.value = info.quality;
    if (playing && peer) {
      const report = await peer.getStats();
      label = "WebRTC · " + (info.encoder || "H.264");
      report.forEach((r) => {
        if (
          r.type === "candidate-pair" &&
          r.nominated &&
          r.currentRoundTripTime != null
        )
          ms = Math.round(r.currentRoundTripTime * 1000);
        if (r.type === "inbound-rtp" && r.kind === "video") {
          frames = r.framesDecoded || 0;
          bytes = r.bytesReceived;
          loss = " · " + (r.packetsLost || 0) + " verloren";
        }
      });
    }
    const dt = previous ? (now - previous.now) / 1000 : 1;
    const fps = previous ? Math.max(0, (frames - previous.frames) / dt) : 0;
    const delta = previous ? Math.max(0, bytes - previous.bytes) : 0;
    received += delta;
    if (!previous || fps > 0) lastMotion = now;
    previous = { frames, bytes, now };
    if (playing && now - lastMotion > 5500) {
      fallback();
      return;
    }
    status.dataset.slow = ms > 150 || now - lastMotion > 3000 ? "yes" : "no";
    status.textContent = [
      label,
      (playing ? live.videoWidth : info.width) +
        "×" +
        (playing ? live.videoHeight : info.height),
      fps.toFixed(1) + (playing ? " fps" : " host-fps"),
      ms + " ms",
      (playing ? "" : "≈ ") + ((delta * 8) / dt / 1e6).toFixed(2) + " Mbps",
      (received / 1e6).toFixed(1) + " MB" + loss,
      new Date(now - started).toISOString().slice(11, 19),
    ].join("   ·   ");
    $("details").textContent = status.textContent;
  } catch {
    status.textContent = "Verbinding herstellen…";
    status.dataset.slow = "yes";
  } finally {
    setTimeout(stats, 1000);
  }
}
stats();
