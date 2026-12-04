// Turns Mermaid text into SVG for the Forge window. Runs in a sandboxed
// frame: the window posts { id, text, dark } and gets { id, svg } or
// { id, error } back. The SVG is shown as an image, so nothing in it runs.
/* global mermaid */
"use strict";
let theme = null;
function setTheme(dark) {
  const t = dark ? "dark" : "default";
  if (t === theme) return;
  theme = t;
  mermaid.initialize({ startOnLoad: false, securityLevel: "strict", theme: t, flowchart: { htmlLabels: false }, fontFamily: "Segoe UI, system-ui, sans-serif" });
}
// Give the picture a real size from its viewBox, so it shows at its own
// size as an image rather than stretched.
function sized(svgText) {
  const doc = new DOMParser().parseFromString(svgText, "text/html");
  const svg = doc.querySelector("svg");
  if (!svg) return svgText;
  const vb = (svg.getAttribute("viewBox") || "").split(/[\s,]+/).map(Number);
  if (vb.length === 4 && vb[2] > 0 && vb[3] > 0) {
    svg.setAttribute("width", String(Math.ceil(vb[2])));
    svg.setAttribute("height", String(Math.ceil(vb[3])));
    svg.style.removeProperty("max-width");
  }
  svg.setAttribute("xmlns", "http://www.w3.org/2000/svg");
  return new XMLSerializer().serializeToString(svg);
}
let n = 0;
window.addEventListener("message", async (e) => {
  if (e.source !== window.parent) return;
  const m = e.data || {};
  if (typeof m.text !== "string") return;
  try {
    setTheme(!!m.dark);
    const { svg } = await mermaid.render("forge-diagram-" + ++n, m.text.slice(0, 50000));
    window.parent.postMessage({ id: m.id, svg: sized(svg) }, "*");
  } catch (err) {
    window.parent.postMessage({ id: m.id, error: String((err && err.message) || err).split("\n")[0] }, "*");
  }
});
window.parent.postMessage({ ready: true }, "*");
