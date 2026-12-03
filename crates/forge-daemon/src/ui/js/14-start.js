// ---------- go ----------

window.addEventListener("hashchange", () => { if (token) route(); });
takeTokenFromUrl();
start();
