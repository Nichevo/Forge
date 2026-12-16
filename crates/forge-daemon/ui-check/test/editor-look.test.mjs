import { test } from "node:test";
import assert from "node:assert/strict";
import { load } from "./load.mjs";

const { usageWords, fmtMb, fmtSecs, codeLook } = load(["usageWords", "fmtMb", "fmtSecs", "codeLook"]);

test("sizes and times read plainly", () => {
  assert.equal(fmtMb(512), "512 MB");
  assert.equal(fmtMb(2150), "2.1 GB");
  assert.equal(fmtSecs(42), "42 s");
  assert.equal(fmtSecs(125), "2 min 5 s");
  assert.equal(fmtSecs(3725), "1 h 2 min");
});

test("a run's use is one line, now while running and the most at the end", () => {
  const running = { seconds: 12, ended: false, now: { ram_mb: 400, cpu_percent: 33.4 }, peak: { ram_mb: 520, cpu_percent: 50, vram_start_mb: 1000, vram_rise_mb: 2150, gpu_util_percent: 63 } };
  assert.equal(usageWords(running), "Running for 12 s · RAM 400 MB (most 520 MB) · CPU 33% · GPU memory up to +2.1 GB, load up to 63%");
  const done = { seconds: 70, ended: true, now: null, peak: { ram_mb: 520, cpu_percent: 50, vram_start_mb: null, vram_rise_mb: 0, gpu_util_percent: 0 } };
  assert.equal(usageWords(done), "Last run took 1 min 10 s · RAM at most 520 MB · CPU at most 50%");
  const boxed = { seconds: 5, ended: true, contained: true, peak: { vram_start_mb: 800, vram_rise_mb: 10, gpu_util_percent: 2 } };
  assert.equal(usageWords(boxed), "Last run took 5 s · in a container (Forge sees the GPU only) · GPU barely used");
  assert.equal(usageWords({ none: true }), "");
});

test("the look falls back to Forge's own at 14 px", () => {
  const look = codeLook();
  assert.equal(look.theme, "");
  assert.equal(look.size, 14);
});
