import { test } from "node:test";
import assert from "node:assert/strict";
import { load } from "./load.mjs";

const { programsShown, usualText, bytesText, TM_COLS } = load(["programsShown", "usualText", "bytesText", "TM_COLS"]);
const app = (key, cpu, ram, more) => Object.assign({ key, name: key, cpu_percent: cpu, ram_mb: ram, disk_kb_s: 0, gpu_percent: null, vram_mb: null, net_today: null }, more);
const apps = [app("firefox", 30, 4000), app("code", 2, 6000, { title: "Visual Studio Code" }), app("node", 5, 100, { started_by: "Visual Studio Code" })];
const keys = (l) => [...l].map((a) => a.key).join(" ");

test("programs sort by a column, either way", () => {
  assert.equal(keys(programsShown(apps, "", "busy", false)), "firefox code node");
  assert.equal(keys(programsShown(apps, "", "ram_mb", false)), "code firefox node");
  assert.equal(keys(programsShown(apps, "", "ram_mb", true)), "node firefox code");
  assert.equal(keys(programsShown(apps, "", "name", false)), "firefox node code");
});

test("search looks at the name, the maker's name and what started it", () => {
  assert.equal(keys(programsShown(apps, "visual", "busy", false)), "code node");
  assert.equal(keys(programsShown(apps, "FIRE", "busy", false)), "firefox");
});

test("rows stay put under the pointer, new ones go last", () => {
  const now = [app("new", 90, 1), ...apps];
  assert.equal(keys(programsShown(now, "", "cpu", false, ["node", "firefox", "code"])), "node firefox code new");
});

test("a usual range reads in words, and shows only once it is known", () => {
  const a = app("firefox", 30, 4000, { usual: { low: { cpu: 0.5, ram_mb: 2048 }, high: { cpu: 12, ram_mb: 4096 } } });
  assert.equal(usualText(a, TM_COLS[0]), "usually 0.5% to 12%");
  assert.equal(usualText(a, TM_COLS[1]), "usually 2.0 GB to 4.0 GB");
  assert.equal(usualText(app("x", 1, 1, { usual: null }), TM_COLS[0]), "");
});

test("network totals", () => {
  assert.equal(bytesText(null), "–");
  assert.equal(bytesText(500), "under 1 MB");
  assert.equal(bytesText(3 * 1073741824), "3.0 GB");
});
