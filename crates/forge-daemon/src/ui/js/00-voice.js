// ---------- voice ----------

// Speaking an ask: the window records a short WAV and Whisper on this PC
// writes it down (Settings › Reading files sets it up), so nothing you say
// leaves the PC. Reading an answer aloud uses the voices Windows has.

// A WAV file (16-bit mono) from recorded samples between -1 and 1.
function wavBytes(chunks, rate) {
  const n = chunks.reduce((a, c) => a + c.length, 0);
  const buf = new ArrayBuffer(44 + n * 2);
  const v = new DataView(buf);
  const text = (at, s) => { for (let i = 0; i < s.length; i++) v.setUint8(at + i, s.charCodeAt(i)); };
  text(0, "RIFF"); v.setUint32(4, 36 + n * 2, true); text(8, "WAVE");
  text(12, "fmt "); v.setUint32(16, 16, true); v.setUint16(20, 1, true); v.setUint16(22, 1, true);
  v.setUint32(24, rate, true); v.setUint32(28, rate * 2, true); v.setUint16(32, 2, true); v.setUint16(34, 16, true);
  text(36, "data"); v.setUint32(40, n * 2, true);
  let at = 44;
  for (const c of chunks) for (let i = 0; i < c.length; i++, at += 2) {
    const s = Math.max(-1, Math.min(1, c[i]));
    v.setInt16(at, s < 0 ? s * 0x8000 : s * 0x7fff, true);
  }
  return new Uint8Array(buf);
}

// Markdown as words to say: no code blocks, links read by their text.
function spokenWords(md) {
  return String(md || "")
    .replace(/```[\s\S]*?```/g, " (code left out) ")
    .replace(/\$\$[\s\S]*?\$\$/g, " (maths left out) ")
    .replace(/!\[[^\]]*\]\([^)]*\)/g, "")
    .replace(/\[([^\]]+)\]\([^)]*\)/g, "$1")
    .replace(/^#+\s*/gm, "")
    .replace(/[*_`>|]/g, "")
    .replace(/^\s*[-+]\s+/gm, "")
    .replace(/\s+/g, " ")
    .trim();
}

const VOICE_LIMIT_MS = 3 * 60 * 1000;
// One recording at a time; it outlives a redraw of the page, and the
// newest button for it finishes it.
const voice = { rec: null, ready: null, timer: null, finish: null };
async function voiceReady() {
  if (!voice.ready) voice.ready = await api("GET", "/api/voice").catch(() => ({ ready: false, why: "Couldn't ask the service whether speech to text is set up." }));
  return voice.ready;
}

async function startRecording() {
  const stream = await navigator.mediaDevices.getUserMedia({ audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true } });
  const Ctx = window.AudioContext || window.webkitAudioContext;
  let ctx;
  try { ctx = new Ctx({ sampleRate: 16000 }); } catch { ctx = new Ctx(); }
  const src = ctx.createMediaStreamSource(stream);
  const proc = ctx.createScriptProcessor(4096, 1, 1);
  const chunks = [];
  proc.onaudioprocess = (e) => chunks.push(new Float32Array(e.inputBuffer.getChannelData(0)));
  src.connect(proc);
  proc.connect(ctx.destination);
  return { stream, ctx, src, proc, chunks, started: Date.now() };
}
function stopRecording(r) {
  r.proc.disconnect(); r.src.disconnect();
  for (const t of r.stream.getTracks()) t.stop();
  r.ctx.close();
  return wavBytes(r.chunks, r.ctx.sampleRate);
}

// A microphone button for a text box: press to speak, press again to stop;
// the words are added to the box for you to check before sending.
function micButton(box) {
  if (!navigator.mediaDevices || !navigator.mediaDevices.getUserMedia) return null;
  const btn = h("button", { class: "small mic", type: "button", title: "Speak instead of typing. Whisper on this PC writes it down; nothing leaves the PC." }, "🎤 Speak");
  const finish = async () => {
    clearTimeout(voice.timer);
    const r = voice.rec;
    voice.rec = null;
    voice.finish = null;
    if (!r) return;
    btn.classList.remove("on");
    btn.textContent = "Writing it down…";
    btn.disabled = true;
    try {
      const wav = stopRecording(r);
      if (Date.now() - r.started < 600) throw new Error("That was too short to hear anything. Press, speak, then press again.");
      const res = await fetch("/api/voice", { method: "POST", headers: { Authorization: "Bearer " + token, "Content-Type": "audio/wav" }, body: wav });
      const data = await res.json().catch(() => ({}));
      if (!res.ok) throw new Error(data.error || res.status + " " + res.statusText);
      if (!data.text) throw new Error("Whisper heard no words.");
      box.value = (box.value.trim() ? box.value.trimEnd() + " " : "") + data.text;
      box.dispatchEvent(new Event("input"));
      box.focus();
    } catch (e) {
      handleError(e);
    } finally {
      btn.disabled = false;
      btn.textContent = "🎤 Speak";
    }
  };
  btn.addEventListener("click", async () => {
    if (voice.rec) return finish();
    const st = await voiceReady();
    if (!st.ready) { voice.ready = null; return toast(st.why, true); }
    try {
      voice.rec = await startRecording();
    } catch (e) {
      return toast("The microphone isn't available: " + (e.message || e), true);
    }
    recordingLook();
    voice.timer = setTimeout(() => voice.finish && voice.finish(), VOICE_LIMIT_MS);
  });
  const recordingLook = () => {
    voice.finish = finish;
    btn.classList.add("on");
    btn.textContent = "■ Stop and write it down";
  };
  if (voice.rec) recordingLook();
  return btn;
}

// "Read aloud" for an answer; press again to stop.
function readAloud(md) {
  if (!window.speechSynthesis) return null;
  const btn = h("button", { class: "link small", title: "Read this answer aloud with this PC's voice. Code and maths are left out." }, "Read aloud");
  btn.onclick = () => {
    const s = window.speechSynthesis;
    if (s.speaking) { s.cancel(); btn.textContent = "Read aloud"; return; }
    const u = new SpeechSynthesisUtterance(spokenWords(md));
    const pick = readStore("forge-voice");
    const v = pick && s.getVoices().find((x) => x.name === pick);
    if (v) u.voice = v;
    u.onend = () => { btn.textContent = "Read aloud"; };
    btn.textContent = "Stop reading";
    s.speak(u);
  };
  return btn;
}
