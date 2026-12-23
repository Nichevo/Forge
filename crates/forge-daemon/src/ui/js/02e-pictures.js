// ---------- Pictures on an ask, and marking them up ----------

// A picture pasted or picked goes with the ask or reply it was added to.
// "Mark it up" opens it large: circle a spot with the pen, write a note for
// each number, and the model gets both, the circles on the picture and the
// notes as text.

// Pictures waiting to be sent, by the box they are for: "ask", "capture" or
// "reply-<task>". Each is { name, path, from, strokes, marks }: `from` is the
// picture without marks once it has some.
const pictures = new Map();
const MAX_PICTURES = 6;
const PICTURE_TYPES = "image/png,image/jpeg,image/webp,image/bmp";
const MARK_RED = "#e5202b";
const MARKS_MOST = 20;

function picturesFor(key) { return pictures.get(key) || []; }

async function keepPicture(blob) {
  if (blob.size > 20 * 1048576) throw new Error("That picture is over 20 MB. Crop it, or save it smaller.");
  const res = await fetch("/api/snips", { method: "POST", headers: { Authorization: "Bearer " + token, "Content-Type": blob.type || "application/octet-stream" }, body: blob });
  const r = await res.json().catch(() => ({}));
  if (!res.ok) throw new Error(r.error || "Could not keep the picture");
  return { name: r.name, path: r.path };
}

async function addPictures(key, files) {
  const list = picturesFor(key);
  if (list.length + files.length > MAX_PICTURES) throw new Error("At most " + MAX_PICTURES + " pictures go with one ask.");
  for (const f of files) list.push(await keepPicture(f));
  pictures.set(key, list);
}

function dropPicture(key, p) {
  pictures.set(key, picturesFor(key).filter((x) => x !== p));
}

// The picture button, paste into the box, and the row of pictures waiting.
// Forge takes pictures only from the PC it runs on, so a paired phone has none.
function pictureTools(key, box) {
  if (status && status.main_pc === false) return { btn: null, input: null, row: null };
  const input = h("input", { type: "file", accept: PICTURE_TYPES, multiple: "multiple", style: "display:none", "aria-label": "Pictures to add" });
  const btn = h("button", { type: "button", class: "small", title: "Add a picture: a screenshot, a photo, a page. Pasting one into the box does the same. You can circle parts of it and write a note for each." }, "🖼 Picture");
  btn.onclick = () => input.click();
  input.onchange = act(async () => { const files = [...input.files]; input.value = ""; await addPictures(key, files); }, "Picture added");
  box.addEventListener("paste", (e) => {
    const files = pastedPictures(e);
    if (!files.length) return;
    e.preventDefault();
    addPictures(key, files).then(() => { toast("Picture added"); render(); }).catch(handleError);
  });
  const list = picturesFor(key);
  const row = list.length ? h("div", { class: "pic-row" }, list.map((p) => pictureChip(key, p))) : null;
  return { btn, input, row };
}

// Pictures in what was pasted. Cells copied from a spreadsheet come as text
// and as a picture of them: those are text.
function pastedPictures(e) {
  const c = e.clipboardData;
  if (!c || c.getData("text/plain").trim()) return [];
  return [...c.items]
    .filter((i) => i.kind === "file" && /^image\//.test(i.type)).map((i) => i.getAsFile()).filter(Boolean);
}

function pictureChip(key, p) {
  return h("div", { class: "pic-chip" },
    snipPicture(p.name, p.marks),
    h("div", { class: "row small", style: "gap:8px" },
      markButton(p),
      h("button", { type: "button", class: "link small", "aria-label": "Remove this picture", onclick: () => { dropPicture(key, p); render(); } }, "Remove")));
}

function markButton(p) {
  const n = (p.marks || []).length;
  return h("button", { type: "button", class: "link small", title: "Circle parts of it and write a note for each; the model sees both", onclick: () => { markUp(p).then((done) => { if (done) render(); }).catch(handleError); } },
    n ? "✏ " + (n === 1 ? "1 mark" : n + " marks") : "✏ Mark it up");
}

// The addresses of pictures drawn lately, so a redraw doesn't fetch them again.
const pictureUrls = new Map();
async function pictureUrl(name) {
  if (!pictureUrls.has(name)) {
    const res = await fetch("/api/snips/" + encodeURIComponent(name), { headers: { Authorization: "Bearer " + token } });
    if (!res.ok) throw new Error("That picture is gone.");
    pictureUrls.set(name, URL.createObjectURL(await res.blob()));
    if (pictureUrls.size > 40) {
      const [old, url] = pictureUrls.entries().next().value;
      pictureUrls.delete(old);
      URL.revokeObjectURL(url);
    }
  }
  return pictureUrls.get(name);
}

// A picture Forge keeps, small; press it to see it large, with its notes.
function snipPicture(name, marks) {
  const img = h("img", { class: "snip-img", decoding: "sync", alt: marks && marks.length ? "Picture with " + (marks.length === 1 ? "1 mark" : marks.length + " marks") : "Picture" });
  const known = pictureUrls.get(name);
  if (known) img.src = known;
  else pictureUrl(name).then((u) => { img.src = u; }).catch(() => { img.alt = "This picture is gone"; });
  return h("button", { type: "button", class: "pic-open", title: "See it large", onclick: () => seePicture(name, marks) }, img);
}

function noteList(marks) {
  return h("ol", { class: "mark-notes" }, marks.map((m, i) => h("li", {}, h("span", { class: "mark-no" }, i + 1), h("span", {}, m.note || "circled, no note"))));
}

function pictureDialog(label, ...body) {
  const d = h("dialog", { class: "pic-dialog", "aria-label": label }, ...body);
  d.addEventListener("close", () => d.remove());
  document.body.append(d);
  d.showModal();
  return d;
}

function seePicture(name, marks) {
  const img = h("img", { alt: "" });
  pictureUrl(name).then((u) => { img.src = u; }).catch(handleError);
  const has = marks && marks.length;
  const d = pictureDialog("Picture",
    h("div", { class: "row spread pic-head" }, h("b", {}, "Picture"), h("button", { type: "button", onclick: () => d.close() }, "Close")),
    h("div", { class: "pic-body" + (has ? " with-notes" : "") }, h("div", { class: "pic-stage" }, img), has ? h("div", { class: "pic-side" }, noteList(marks)) : null));
}

// Attach the pictures waiting for a box to a task, before it starts, so its
// first run sees them.
async function attachPictures(key, taskId) {
  for (const p of [...picturesFor(key)]) {
    await api("POST", `/api/tasks/${taskId}/notes`, { kind: "attachment", body: p.path });
    dropPicture(key, p);
  }
}

// What an ask or reply says when it is only a picture.
function pictureWords(list) {
  return list.some((p) => (p.marks || []).length)
    ? "Go through my numbered marks on the picture and answer each."
    : "What does this picture show, and is anything wrong in it? If something failed, say why and how to fix it.";
}

// ---------- The mark-up window ----------

// A stroke is a list of points, as parts of the picture's width and height.
// A press without a drag means "here": a small ring round that point.
function strokeFrom(points, ratio) {
  const b = strokeBox(points);
  if (Math.max(b.w * ratio, b.h) >= 0.02) return thinStroke(points);
  const at = points[0];
  const r = 0.035 * Math.max(1, ratio);
  const inside = (v) => Math.min(1, Math.max(0, v));
  return Array.from({ length: 25 }, (_, i) => {
    const a = -2.2 + (i / 24) * Math.PI * 2;
    return { x: inside(at.x + (Math.cos(a) * r) / ratio), y: inside(at.y + Math.sin(a) * r) };
  });
}

function strokeBox(points) {
  const xs = points.map((p) => p.x), ys = points.map((p) => p.y);
  const x = Math.min(...xs), y = Math.min(...ys);
  return { x, y, w: Math.max(...xs) - x, h: Math.max(...ys) - y };
}

function thinStroke(points, most = 160) {
  if (points.length <= most) return points;
  const step = (points.length - 1) / (most - 1);
  return Array.from({ length: most }, (_, i) => points[Math.round(i * step)]);
}

// Where a stroke's number goes: at its upper left, inside the picture.
function badgeAt(points, r, width, height) {
  const p = points.reduce((a, b) => (b.y * height + b.x * width * 0.4 < a.y * height + a.x * width * 0.4 ? b : a));
  const inside = (v, most) => Math.min(most - r - 2, Math.max(r + 2, v));
  return { x: inside(p.x * width, width), y: inside(p.y * height, height) };
}

// The size to draw at: big enough for clear numbers, small enough to send.
function drawSize(w, h) {
  const long = Math.max(w, h);
  const scale = long > 2560 ? 2560 / long : long < 1000 ? 1000 / long : 1;
  return { width: Math.round(w * scale), height: Math.round(h * scale) };
}

function paintMarks(ctx, strokes, live) {
  const { width, height } = ctx.canvas;
  const line = Math.max(3, Math.max(width, height) / 320);
  const r = line * 4.4;
  const trace = (points) => {
    ctx.beginPath();
    points.forEach((p, i) => (i ? ctx.lineTo(p.x * width, p.y * height) : ctx.moveTo(p.x * width, p.y * height)));
  };
  ctx.lineCap = "round"; ctx.lineJoin = "round";
  // A white edge, so red shows on red too.
  for (const points of [...strokes.map((s) => s.points), ...(live ? [live] : [])]) {
    trace(points); ctx.strokeStyle = "rgba(255,255,255,.75)"; ctx.lineWidth = line * 1.6; ctx.stroke();
    trace(points); ctx.strokeStyle = MARK_RED; ctx.lineWidth = line; ctx.stroke();
  }
  ctx.font = "bold " + Math.round(r * 1.25) + "px system-ui, sans-serif";
  ctx.textAlign = "center"; ctx.textBaseline = "middle";
  strokes.forEach((s, i) => {
    const at = badgeAt(s.points, r, width, height);
    ctx.beginPath(); ctx.arc(at.x, at.y, r, 0, Math.PI * 2);
    ctx.fillStyle = MARK_RED; ctx.fill();
    ctx.strokeStyle = "#fff"; ctx.lineWidth = line * 0.7; ctx.stroke();
    ctx.fillStyle = "#fff"; ctx.fillText(String(i + 1), at.x, at.y + r * 0.06);
  });
}

// Open a picture to mark it up. Gives true once the marks are on it. What
// you drew is kept if you leave without using it.
async function markUp(pic) {
  const url = await pictureUrl(pic.from || pic.name);
  const img = new Image();
  img.src = url;
  await img.decode();
  const size = drawSize(img.naturalWidth, img.naturalHeight);
  const ratio = size.width / size.height;
  const strokes = (pic.strokes || []).map((s) => ({ ...s }));
  const canvas = h("canvas", { class: "mark-canvas", tabindex: "-1", width: size.width, height: size.height, role: "img", "aria-label": "The picture. Draw round a part of it to mark it." });
  const ctx = canvas.getContext("2d");
  let live = null;
  const paint = () => { ctx.drawImage(img, 0, 0, size.width, size.height); paintMarks(ctx, strokes, live); };

  const side = h("div", { class: "pic-side" });
  const undo = h("button", { type: "button", title: "Take away the last mark (Ctrl+Z)", onclick: () => drop(strokes.length - 1) }, "Undo");
  const use = h("button", { type: "button", class: "primary" }, "Use this picture");
  const drop = (i) => { if (i >= 0) { strokes.splice(i, 1); list(); paint(); } };
  function list(focus) {
    undo.disabled = !strokes.length;
    const rows = strokes.map((s, i) => {
      const note = h("textarea", { rows: 2, maxlength: "600", spellcheck: "true", placeholder: "What about it?", "aria-label": "Note for mark " + (i + 1) });
      note.value = s.note;
      note.addEventListener("input", () => { s.note = note.value; });
      note.addEventListener("keydown", (e) => { if (e.key === "Enter" && !e.shiftKey && !e.ctrlKey && !e.metaKey) { e.preventDefault(); canvas.focus(); } });
      return h("div", { class: "mark-row" }, h("span", { class: "mark-no" }, i + 1), note,
        h("button", { type: "button", class: "link small", "aria-label": "Remove mark " + (i + 1), title: "Remove this mark", onclick: () => drop(i) }, "×"));
    });
    refill(side,
      h("p", { class: "muted small" }, strokes.length ? "Write what you want to say or ask about each number. A mark without a note only points." : "Draw round a part of the picture, or press on a spot. It gets a number, and a note here."),
      ...rows);
    if (focus) { const boxes = side.querySelectorAll("textarea"); boxes[boxes.length - 1].focus(); }
  }

  const at = (e) => {
    const b = canvas.getBoundingClientRect();
    const part = (v) => Math.min(1, Math.max(0, v));
    return { x: part((e.clientX - b.left) / b.width), y: part((e.clientY - b.top) / b.height) };
  };
  canvas.addEventListener("pointerdown", (e) => {
    if (e.button || live) return;
    if (strokes.length >= MARKS_MOST) return toast("That's the most marks one picture takes: " + MARKS_MOST, true);
    e.preventDefault();
    canvas.setPointerCapture(e.pointerId);
    live = [at(e)];
  });
  canvas.addEventListener("pointermove", (e) => { if (live) { live.push(at(e)); paint(); } });
  const lift = (kept) => () => {
    if (!live) return;
    if (kept) strokes.push({ points: strokeFrom(live, ratio), note: "" });
    live = null;
    list(kept); paint();
  };
  canvas.addEventListener("pointerup", lift(true));
  canvas.addEventListener("pointercancel", lift(false));

  return new Promise((resolve) => {
    let done = false;
    const save = async () => {
      if (!strokes.length) { d.close(); return; }
      use.disabled = true; use.textContent = "Saving…";
      try {
        paint();
        const blob = await new Promise((ok) => canvas.toBlob(ok, "image/png"));
        const kept = await keepPicture(blob);
        const r = await api("POST", `/api/snips/${kept.name}/marks`, { of: pic.from || pic.name, marks: strokes.map((s) => ({ ...strokeBox(s.points), note: s.note })) });
        Object.assign(pic, { from: pic.from || pic.name, name: kept.name, path: kept.path, marks: r.marks });
        done = true;
        d.close();
      } catch (e) { handleError(e); } finally { use.disabled = false; use.textContent = "Use this picture"; }
    };
    use.onclick = save;
    const d = pictureDialog("Mark up the picture",
      h("div", { class: "row spread pic-head" },
        h("div", { class: "row", style: "gap:6px" }, h("b", {}, "Mark it up"), infoTip("mark-up", "What marking up does",
          h("p", {}, "Circle what you mean instead of describing where it is. Each mark gets a number and a note of yours."),
          h("p", {}, "The model gets the picture with the circles on it, and your notes as text with roughly where each mark is. A model that can't see still gets the notes, and the text Forge reads in the picture."),
          h("p", {}, "The picture you added stays as it was. Pictures and marks are kept on this PC, and go only where the task's model runs."))),
        h("div", { class: "row", style: "gap:8px" }, undo, h("button", { type: "button", onclick: () => d.close() }, "Cancel"), use)),
      h("div", { class: "pic-body with-notes" }, h("div", { class: "pic-stage" }, canvas), side));
    d.addEventListener("keydown", (e) => {
      if ((e.ctrlKey || e.metaKey) && e.key === "z" && e.target.tagName !== "TEXTAREA") { e.preventDefault(); drop(strokes.length - 1); }
      if ((e.ctrlKey || e.metaKey) && e.key === "Enter") { e.preventDefault(); save(); }
      e.stopPropagation();
    });
    d.addEventListener("close", () => { pic.strokes = strokes; resolve(done); });
    list(); paint();
  });
}
