// ---------- go ----------

window.addEventListener("hashchange", () => { if (token) route(); });
takeTokenFromUrl();
setupPcPanel();
start();
