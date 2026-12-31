let audioContext = null,
  audioSequence = 0,
  audioNextTime = 0,
  audioPlaying = false;
const audioButton = document.getElementById("audioToggle");
audioButton.onclick = async () => {
  try {
    if (audioPlaying) {
      audioPlaying = false;
      await fetch("/audio", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ enabled: false }),
      });
      if (audioContext) await audioContext.close();
      audioContext = null;
      audioButton.textContent = "Pc-audio uit";
      return;
    }
    const state = await fetch("/audio/state").then((response) =>
      response.json(),
    );
    audioSequence = state.sequence || 0;
    const response = await fetch("/audio", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ enabled: true }),
    });
    if (!response.ok) throw new Error("Pc-audio starten mislukt");
    audioContext = new (window.AudioContext || window.webkitAudioContext)();
    await audioContext.resume();
    audioNextTime = audioContext.currentTime + 0.15;
    audioPlaying = true;
    audioButton.textContent = "Pc-audio aan";
    audioPump();
  } catch (error) {
    audioPlaying = false;
    audioButton.textContent = "Pc-audio uit";
    alert(error.message || "Pc-audio starten mislukt");
  }
};
async function audioPump() {
  if (!audioPlaying || !audioContext) return;
  try {
    const response = await fetch("/audio/chunks?since=" + audioSequence, {
      cache: "no-store",
    });
    if (!response.ok) throw new Error("Pc-audioverbinding verbroken");
    const payload = await response.json();
    if (payload.error) {
      audioPlaying = false;
      audioButton.textContent = "Audio niet beschikbaar";
      if (audioContext) audioContext.close();
      audioContext = null;
      alert(payload.error);
      return;
    }
    if (!payload.enabled) {
      audioPlaying = false;
      audioButton.textContent = "Pc-audio uit";
      if (audioContext) audioContext.close();
      audioContext = null;
      return;
    }
    for (const item of payload.chunks || []) {
      const raw = atob(item.data),
        bytes = new Uint8Array(raw.length);
      for (let index = 0; index < raw.length; index++)
        bytes[index] = raw.charCodeAt(index);
      const frames = Math.floor(bytes.length / 8);
      if (!frames) continue;
      const view = new DataView(bytes.buffer),
        buffer = audioContext.createBuffer(
          2,
          frames,
          payload.sampleRate || 44100,
        );
      const left = buffer.getChannelData(0),
        right = buffer.getChannelData(1);
      for (let frame = 0; frame < frames; frame++) {
        left[frame] = view.getFloat32(frame * 8, true);
        right[frame] = view.getFloat32(frame * 8 + 4, true);
      }
      const source = audioContext.createBufferSource();
      source.buffer = buffer;
      source.connect(audioContext.destination);
      audioNextTime = Math.max(audioNextTime, audioContext.currentTime + 0.02);
      source.start(audioNextTime);
      audioNextTime += buffer.duration;
      audioSequence = item.sequence;
    }
  } catch (error) {
    audioButton.textContent = "Audio opnieuw verbinden...";
  }
  if (audioPlaying) setTimeout(audioPump, 70);
}
