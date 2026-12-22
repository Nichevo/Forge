// Loads the window's script into a bare sandbox, without the start-up
// file, and hands back the named helpers. Only pure helpers are tested
// here; the window as a whole is tested in tests/window.rs.
import vm from "node:vm";
import { bundle, scriptFiles } from "../bundle.mjs";

// `extra` is script run after the window's own, to stand in for parts of it.
export function load(names, extra = "") {
  const listeners = () => ({ addEventListener() {}, removeEventListener() {} });
  const memory = () => {
    const m = new Map();
    return { getItem: (k) => m.get(k) ?? null, setItem: (k, v) => m.set(k, String(v)), removeItem: (k) => m.delete(k) };
  };
  const sandbox = {
    console,
    document: listeners(),
    window: listeners(),
    location: { hash: "", search: "" },
    localStorage: memory(),
    sessionStorage: memory(),
    navigator: {},
    setTimeout, clearTimeout, setInterval, clearInterval,
  };
  vm.createContext(sandbox);
  const files = scriptFiles().filter((n) => !n.endsWith("-start.js"));
  return vm.runInContext(bundle(files) + `\n${extra}\n;({ ${names.join(", ")} })`, sandbox);
}
