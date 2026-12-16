"""Forge guardrails: lint, type check and tests for this folder.

Forge runs this as the folder's check, so a step only counts as done when it
passes. It looks at what is here each time: Python (ruff, ty, pytest),
Rust (cargo clippy, cargo test) and JavaScript or TypeScript (tsc and the
project's own lint and test scripts). A tool that is not installed where it
runs is skipped and said so; it never fails the check.

Run it yourself with:  python .forge/guardrails.py
"""

import os
import shutil
import subprocess
import sys
import json

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SKIP = {".git", ".forge", ".venv", "venv", "node_modules", "target", "__pycache__", ".ruff_cache", "dist", "build"}
# The most output shown from one check.
TAIL = 4000

results = []


def files(ending):
    for here, dirs, names in os.walk(ROOT):
        dirs[:] = [d for d in dirs if d not in SKIP and not d.startswith(".")]
        for n in names:
            if n.lower().endswith(ending):
                yield os.path.join(here, n)


def read(name):
    try:
        with open(os.path.join(ROOT, name), encoding="utf-8", errors="replace") as f:
            return f.read()
    except OSError:
        return ""


def module_runs(name):
    try:
        return subprocess.run([sys.executable, "-m", name, "--version"], cwd=ROOT,
                              capture_output=True, timeout=60).returncode == 0
    except Exception:
        return False


def tool(name, module=None):
    """How to run a tool here: on the PATH, as a Python module, or through uvx."""
    if shutil.which(name):
        return [name]
    if module and module_runs(module):
        return [sys.executable, "-m", module]
    if shutil.which("uvx"):
        return ["uvx", name]
    return None


def run(what, cmd, ok_codes=(0,)):
    print("== " + what + ": " + " ".join(cmd), flush=True)
    try:
        p = subprocess.run(cmd, cwd=ROOT, capture_output=True, text=True, errors="replace", timeout=20 * 60)
    except FileNotFoundError:
        results.append(("SKIP", what, cmd[0] + " is not installed here"))
        return
    except subprocess.TimeoutExpired:
        results.append(("FAIL", what, "took more than 20 minutes"))
        return
    out = (p.stdout or "") + (p.stderr or "")
    if p.returncode in ok_codes:
        results.append(("PASS", what, ""))
    else:
        results.append(("FAIL", what, "exit code %d" % p.returncode))
        print(out[-TAIL:], flush=True)


def skip(what, why):
    results.append(("SKIP", what, why))


def python():
    py = list(files(".py"))
    if not py:
        return
    ruff = tool("ruff", "ruff")
    if ruff:
        # With no ruff settings of the folder's own, ruff's defaults: real
        # mistakes, not style.
        own = any(os.path.isfile(os.path.join(ROOT, f)) for f in ("ruff.toml", ".ruff.toml")) or "[tool.ruff" in read("pyproject.toml")
        run("Python lint (ruff)", ruff + ["check", "."] + ([] if own else ["--isolated", "--select", "E4,E7,E9,F"]) + ["--extend-exclude", ".forge"])
    else:
        skip("Python lint", "ruff is not installed here (pip install ruff)")
    ty = tool("ty", "ty")
    if ty:
        # Packages that aren't installed where this runs are not the code's fault.
        run("Python types (ty)", ty + ["check", "--ignore", "import-not-found", "--exclude", ".forge"])
    else:
        skip("Python types", "ty is not installed here (pip install ty)")
    tests = [f for f in py if os.path.basename(f).startswith("test_") or f.endswith("_test.py")]
    if tests:
        if module_runs("pytest"):
            # 5 means no tests were collected.
            run("Python tests (pytest)", [sys.executable, "-m", "pytest", "-q"], ok_codes=(0, 5))
        else:
            run("Python tests (unittest)", [sys.executable, "-m", "unittest", "discover", "-s",
                                            os.path.dirname(os.path.relpath(tests[0], ROOT)) or "."])
        return
    bad = []
    for f in py:
        try:
            with open(f, "rb") as src:
                compile(src.read(), f, "exec")
        except SyntaxError as e:
            bad.append("%s:%s: %s" % (os.path.relpath(f, ROOT), e.lineno, e.msg))
        except Exception:
            pass
    if bad:
        results.append(("FAIL", "Python compiles", "%d file(s) don't compile" % len(bad)))
        print("\n".join(bad)[-TAIL:], flush=True)
    else:
        results.append(("PASS", "Python compiles (no tests yet: add some under tests/)", ""))


def rust():
    if not os.path.isfile(os.path.join(ROOT, "Cargo.toml")):
        return
    if not shutil.which("cargo"):
        skip("Rust", "cargo is not installed here")
        return
    run("Rust lint (clippy)", ["cargo", "clippy", "--all-targets", "--quiet", "--", "-D", "warnings"])
    run("Rust tests", ["cargo", "test", "--quiet"])


def javascript():
    pkg = os.path.join(ROOT, "package.json")
    if not os.path.isfile(pkg):
        return
    try:
        with open(pkg, encoding="utf-8") as f:
            scripts = json.load(f).get("scripts") or {}
    except Exception:
        scripts = {}
    npm = shutil.which("npm")
    if os.path.isfile(os.path.join(ROOT, "tsconfig.json")):
        npx = shutil.which("npx")
        if npx:
            run("TypeScript types (tsc)", [npx, "--no-install", "tsc", "--noEmit"])
        else:
            skip("TypeScript types", "npx is not installed here")
    if not npm:
        skip("JavaScript scripts", "npm is not installed here")
        return
    if "lint" in scripts:
        run("JavaScript lint", [npm, "run", "lint", "--silent"])
    test = scripts.get("test", "")
    if test and "no test specified" not in test:
        run("JavaScript tests", [npm, "test", "--silent"])


def main():
    python()
    rust()
    javascript()
    print()
    if not results:
        print("Nothing to check yet: no Python, Rust or JavaScript here.")
        return 0
    for state, what, why in results:
        print("%-4s %s%s" % (state, what, (": " + why) if why else ""))
    failed = [r for r in results if r[0] == "FAIL"]
    if failed:
        print("\n%d check(s) failed. Fix them, then run: python .forge/guardrails.py" % len(failed))
        return 1
    print("\nAll guardrails passed.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
