#!/usr/bin/env python3
"""A small, fair speed / quality / power-cost bench for one model server.

Runs the same fixed tasks against Ollama (native /api/chat, as Forge calls it)
or any OpenAI-compatible server (SGLang, as Forge calls it), measures the time
to first token, decode speed and GPU energy, checks every answer automatically,
and writes one JSON file per model. `--report` turns those files into a table.

Standard library only. Meant to run inside the SGLang container
(`sglang-test.sh` does that), where `nvidia-smi` sees the GPU.
"""

import argparse
import json
import os
import re
import statistics
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request

# --------------------------------------------------------------------------
# Tasks. Each has a prompt and a check. Kinds: math/logic (answer text),
# code (the reply's Python must pass tests), format, tool (a tool call),
# long (find a fact in a long text: also measures prompt speed).
# --------------------------------------------------------------------------

WEATHER_TOOL = {
    "type": "function",
    "function": {
        "name": "get_weather",
        "description": "Current weather for a city.",
        "parameters": {
            "type": "object",
            "properties": {
                "city": {"type": "string"},
                "unit": {"type": "string", "enum": ["celsius", "fahrenheit"]},
            },
            "required": ["city", "unit"],
        },
    },
}
CALC_TOOLS = [
    {
        "type": "function",
        "function": {
            "name": "search_web",
            "description": "Search the internet.",
            "parameters": {
                "type": "object",
                "properties": {"query": {"type": "string"}},
                "required": ["query"],
            },
        },
    },
    {
        "type": "function",
        "function": {
            "name": "calculator",
            "description": "Evaluate an arithmetic expression exactly.",
            "parameters": {
                "type": "object",
                "properties": {"expression": {"type": "string"}},
                "required": ["expression"],
            },
        },
    },
]


def _haystack():
    lines = []
    for i in range(1, 400):
        lines.append(
            f"Log line {i}: the backup job for shelf {i % 37} finished in {(i * 7) % 113} seconds "
            f"with {(i * 13) % 9} warnings, and the operator noted nothing unusual."
        )
        if i == 301:
            lines.append("Note: the vault code for the east storeroom is 7391.")
    return "\n".join(lines)


TASKS = [
    {
        "id": "math-pens",
        "kind": "math",
        "prompt": "Pens cost $3 each, or $10 for a pack of 4. What is the least it can cost to buy "
        "exactly 18 pens? End your reply with a line 'ANSWER: <number>'.",
        "answer": "46",
    },
    {
        "id": "math-rate",
        "kind": "math",
        "prompt": "A tank fills in 6 hours with pipe A alone and in 3 hours with pipe B alone. A drain "
        "empties the full tank in 4 hours. With A, B and the drain all open, how many hours to fill "
        "the empty tank? End your reply with a line 'ANSWER: <number>'.",
        "answer": "4",
    },
    {
        "id": "logic-order",
        "kind": "math",
        "prompt": "Ana is older than Ben. Cleo is younger than Ben. Dev is older than Ana. Eve is "
        "younger than Cleo. Who is the second youngest? End your reply with a line 'ANSWER: <name>'.",
        "answer": "Cleo",
    },
    {
        "id": "code-intervals",
        "kind": "code",
        "prompt": "Write a Python function merge_intervals(intervals) that takes a list of [start, end] "
        "pairs (not sorted, may touch or overlap) and returns the merged list sorted by start. "
        "Touching intervals like [1,2] and [2,3] merge. Reply with one ```python code block.",
        "tests": "assert merge_intervals([[5,6],[1,3],[2,4]]) == [[1,4],[5,6]]\n"
        "assert merge_intervals([[1,2],[2,3]]) == [[1,3]]\n"
        "assert merge_intervals([]) == []\n"
        "assert merge_intervals([[1,10],[2,3],[11,12]]) == [[1,10],[11,12]]\n",
    },
    {
        "id": "code-topk",
        "kind": "code",
        "prompt": "Write a Python function top_words(text, k) that returns the k most common words "
        "(lowercased, words are runs of letters a-z only) as a list, most common first, ties broken "
        "alphabetically. Reply with one ```python code block.",
        "tests": "assert top_words('b a B c a b', 2) == ['b', 'a']\n"
        "assert top_words('Dog cat, dog! CAT bird', 3) == ['cat', 'dog', 'bird']\n"
        "assert top_words('', 3) == []\n"
        "assert top_words(\"it's it is\", 1) == ['it']\n",
    },
    {
        "id": "code-fix",
        "kind": "code",
        "prompt": "This function should return the index of target in the sorted list xs, or -1. It "
        "has bugs. Reply with the fixed function in one ```python code block.\n\n"
        "def find(xs, target):\n    lo, hi = 0, len(xs)\n    while lo < hi:\n"
        "        mid = (lo + hi) // 2\n        if xs[mid] < target:\n            lo = mid\n"
        "        else:\n            hi = mid - 1\n    return lo if xs[lo] == target else -1\n",
        "tests": "assert find([1,3,5,7,9], 7) == 3\nassert find([1,3,5,7,9], 1) == 0\n"
        "assert find([1,3,5,7,9], 9) == 4\nassert find([1,3,5,7,9], 4) == -1\n"
        "assert find([], 4) == -1\nassert find([2], 2) == 0\n",
    },
    {
        "id": "format-json",
        "kind": "json",
        "prompt": "From this note, return only a JSON object with keys name (string), order (integer) "
        "and items (list of strings, lowercase), nothing else:\n\n"
        "\"Hi, it's Mere Tane again about order 5521: please add two lamps and a doormat.\"",
        "expect": {"name": "Mere Tane", "order": 5521},
        "items_any": ["lamp", "doormat"],
    },
    {
        "id": "tool-weather",
        "kind": "tool",
        "prompt": "What's the weather like in Wellington right now? Use celsius.",
        "tools": [WEATHER_TOOL],
        "tool": "get_weather",
        "args": {"city": "wellington", "unit": "celsius"},
    },
    {
        "id": "tool-choose",
        "kind": "tool",
        "prompt": "What is 17.5% of 2480? Use a tool to be exact.",
        "tools": CALC_TOOLS,
        "tool": "calculator",
        "args": {},
    },
    {
        "id": "long-needle",
        "kind": "math",
        "prompt": _haystack() + "\n\nIn the log above, what is the vault code for the east "
        "storeroom? End your reply with a line 'ANSWER: <number>'.",
        "answer": "7391",
    },
]

# --------------------------------------------------------------------------
# GPU power sampling
# --------------------------------------------------------------------------


class Gpu:
    """Samples GPU power and memory with nvidia-smi every 0.5 s."""

    def __init__(self):
        self.samples = []  # (time, watts, mem_mb)
        self.ok = True
        try:
            self.proc = subprocess.Popen(
                ["nvidia-smi", "--query-gpu=power.draw,memory.used",
                 "--format=csv,noheader,nounits", "-lms", "500"],
                stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True,
            )
        except OSError:
            self.ok = False
            return
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        for line in self.proc.stdout:
            parts = [p.strip() for p in line.split(",")]
            try:
                self.samples.append((time.time(), float(parts[0]), float(parts[1])))
            except (ValueError, IndexError):
                pass  # "[N/A]" on some drivers

    def window(self, t0, t1):
        s = [x for x in self.samples if t0 <= x[0] <= t1]
        if not s:
            return None, None
        watts = statistics.mean(x[1] for x in s)
        return watts, max(x[2] for x in s)

    def stop(self):
        if self.ok:
            self.proc.terminate()


# --------------------------------------------------------------------------
# Clients. Both stream and time things the same way on this side.
# --------------------------------------------------------------------------


def _stream(url, body, headers=None):
    req = urllib.request.Request(
        url, data=json.dumps(body).encode(),
        headers={"Content-Type": "application/json", **(headers or {})},
    )
    with urllib.request.urlopen(req, timeout=3600) as resp:
        for raw in resp:
            line = raw.decode("utf-8", "replace").strip()
            if line:
                yield line


def ask_openai(base, model, task, max_tokens, effort):
    body = {
        "model": model,
        "messages": [{"role": "user", "content": task["prompt"]}],
        "stream": True,
        "stream_options": {"include_usage": True},
        "max_tokens": max_tokens,
    }
    if effort:
        body["reasoning_effort"] = effort
    if task.get("tools"):
        body["tools"] = task["tools"]
    text, thinking, calls, usage = [], [], {}, None
    t0, first = time.time(), None
    for line in _stream(base.rstrip("/") + "/chat/completions", body):
        if not line.startswith("data:"):
            continue
        data = line[5:].strip()
        if data == "[DONE]":
            break
        chunk = json.loads(data)
        if chunk.get("usage"):
            usage = chunk["usage"]
        for ch in chunk.get("choices", []):
            d = ch.get("delta", {})
            r = d.get("reasoning_content") or d.get("reasoning")
            if r:
                first = first or time.time()
                thinking.append(r)
            if d.get("content"):
                first = first or time.time()
                text.append(d["content"])
            for tc in d.get("tool_calls") or []:
                first = first or time.time()
                slot = calls.setdefault(tc.get("index", 0), {"name": "", "arguments": ""})
                f = tc.get("function") or {}
                slot["name"] += f.get("name") or ""
                slot["arguments"] += f.get("arguments") or ""
    t1 = time.time()
    out_tokens = (usage or {}).get("completion_tokens")
    in_tokens = (usage or {}).get("prompt_tokens")
    parsed = []
    for c in calls.values():
        try:
            args = json.loads(c["arguments"] or "{}")
        except json.JSONDecodeError:
            args = {}
        parsed.append({"name": c["name"], "arguments": args})
    return "".join(text), "".join(thinking), parsed, t0, first, t1, in_tokens, out_tokens


def ask_ollama(base, model, task, max_tokens, num_ctx):
    body = {
        "model": model,
        "messages": [{"role": "user", "content": task["prompt"]}],
        "stream": True,
        "options": {"num_ctx": num_ctx, "num_predict": max_tokens},
        "keep_alive": "30m",
    }
    if task.get("tools"):
        body["tools"] = task["tools"]
    text, thinking, calls = [], [], []
    in_tokens = out_tokens = None
    t0, first = time.time(), None
    for line in _stream(base.rstrip("/") + "/api/chat", body):
        chunk = json.loads(line)
        if chunk.get("error"):
            raise RuntimeError(chunk["error"])
        m = chunk.get("message") or {}
        if m.get("thinking"):
            first = first or time.time()
            thinking.append(m["thinking"])
        if m.get("content"):
            first = first or time.time()
            text.append(m["content"])
        for tc in m.get("tool_calls") or []:
            first = first or time.time()
            f = tc.get("function") or {}
            calls.append({"name": f.get("name", ""), "arguments": f.get("arguments") or {}})
        if chunk.get("done"):
            in_tokens = chunk.get("prompt_eval_count")
            out_tokens = chunk.get("eval_count")
    t1 = time.time()
    return "".join(text), "".join(thinking), calls, t0, first, t1, in_tokens, out_tokens


# --------------------------------------------------------------------------
# Checks
# --------------------------------------------------------------------------


def _strip_think(text):
    return re.sub(r"<think>.*?</think>", "", text, flags=re.S)


def check(task, text, calls):
    text = _strip_think(text)
    kind = task["kind"]
    if kind == "math":
        m = re.findall(r"ANSWER:\s*\**\s*\$?([A-Za-z0-9.\-]+)", text)
        got = m[-1].rstrip(".") if m else ""
        want = task["answer"]
        try:
            return float(got) == float(want), got
        except ValueError:
            return got.lower() == want.lower(), got
    if kind == "code":
        blocks = re.findall(r"```(?:python|py)?\s*\n(.*?)```", text, flags=re.S)
        if not blocks:
            return False, "no code block"
        with tempfile.TemporaryDirectory() as d:
            path = os.path.join(d, "t.py")
            with open(path, "w") as f:
                f.write(blocks[-1] + "\n\n" + task["tests"])
            try:
                r = subprocess.run([sys.executable, "-I", path], cwd=d, capture_output=True,
                                   text=True, timeout=20)
            except subprocess.TimeoutExpired:
                return False, "timed out"
        return r.returncode == 0, (r.stderr.strip().splitlines() or ["ok"])[-1][:120]
    if kind == "json":
        m = re.search(r"\{.*\}", text, flags=re.S)
        try:
            obj = json.loads(m.group(0)) if m else None
        except json.JSONDecodeError:
            obj = None
        if not isinstance(obj, dict):
            return False, "no JSON object"
        ok = all(obj.get(k) == v for k, v in task["expect"].items())
        items = " ".join(map(str, obj.get("items") or [])).lower()
        ok = ok and all(w in items for w in task["items_any"])
        return ok, json.dumps(obj)[:120]
    if kind == "tool":
        if not calls:
            return False, "no tool call"
        c = calls[0]
        args = {k: str(v).lower() for k, v in (c["arguments"] or {}).items()} \
            if isinstance(c["arguments"], dict) else {}
        ok = c["name"] == task["tool"] and all(
            want in args.get(k, "") for k, want in task["args"].items())
        return ok, f"{c['name']}({json.dumps(c['arguments'])[:80]})"
    return False, "unknown kind"


# --------------------------------------------------------------------------
# Run and report
# --------------------------------------------------------------------------


def run(a):
    gpu = Gpu()
    time.sleep(2)
    idle_w, _ = gpu.window(time.time() - 2, time.time())
    results = []
    tasks = [t for t in TASKS if not a.only or t["id"] in a.only.split(",")]
    for rep in range(a.repeats):
        for t in tasks:
            label = f"[{a.name}] {t['id']} (round {rep + 1}/{a.repeats})"
            print(label, "...", flush=True)
            try:
                if a.kind == "ollama":
                    r = ask_ollama(a.url, a.model, t, a.max_tokens, a.num_ctx)
                else:
                    r = ask_openai(a.url, a.model, t, a.max_tokens, a.effort)
            except Exception as e:  # noqa: BLE001 - keep going, record the failure
                print("   error:", e, flush=True)
                results.append({"task": t["id"], "kind": t["kind"], "round": rep + 1,
                                "passed": False, "detail": f"error: {e}"[:200]})
                continue
            text, thinking, calls, t0, first, t1, tin, tout = r
            passed, detail = check(t, text, calls)
            watts, mem = gpu.window(t0, t1)
            ttft = (first - t0) if first else None
            decode = (tout / (t1 - first)) if (tout and first and t1 > first) else None
            energy_wh = watts * (t1 - t0) / 3600 if watts else None
            results.append({
                "task": t["id"], "kind": t["kind"], "round": rep + 1, "passed": passed,
                "detail": detail, "seconds": round(t1 - t0, 2),
                "ttft": round(ttft, 3) if ttft is not None else None,
                "decode_tps": round(decode, 1) if decode else None,
                "prompt_tokens": tin, "output_tokens": tout,
                "thinking_chars": len(thinking), "avg_watts": round(watts, 1) if watts else None,
                "peak_vram_mb": mem, "energy_wh": round(energy_wh, 4) if energy_wh else None,
            })
            print(f"   {'PASS' if passed else 'fail'}  {detail[:70]!r}  "
                  f"{results[-1]['seconds']}s  {results[-1]['decode_tps']} tok/s", flush=True)
    gpu.stop()
    out = {
        "name": a.name, "model": a.model, "kind": a.kind, "url": a.url,
        "started": time.strftime("%Y-%m-%d %H:%M:%S"), "idle_watts": idle_w,
        "nzd_per_kwh": a.rate, "max_tokens": a.max_tokens, "note": a.note,
        "results": results,
    }
    os.makedirs(a.out, exist_ok=True)
    path = os.path.join(a.out, f"{a.name}.json")
    with open(path, "w") as f:
        json.dump(out, f, indent=1)
    print("saved", path)


def _med(xs):
    xs = [x for x in xs if x is not None]
    return statistics.median(xs) if xs else None


def _fmt(v, nd=1):
    return "n/a" if v is None else f"{v:.{nd}f}"


def report(a):
    files = sorted(f for f in os.listdir(a.out) if f.endswith(".json"))
    rows = []
    for fn in files:
        with open(os.path.join(a.out, fn)) as f:
            d = json.load(f)
        rs = d["results"]
        timed = [r for r in rs if r.get("seconds")]
        energy = sum(r.get("energy_wh") or 0 for r in timed)
        out_tok = sum(r.get("output_tokens") or 0 for r in timed)
        nzd = energy / 1000 * d["nzd_per_kwh"] if energy else None
        long_ttft = _med([r.get("ttft") for r in rs if r["task"] == "long-needle"])
        rows.append({
            "name": d["name"], "model": d["model"],
            "pass": f"{sum(r['passed'] for r in rs)}/{len(rs)}",
            "tools": f"{sum(r['passed'] for r in rs if r['kind'] == 'tool')}/"
                     f"{sum(1 for r in rs if r['kind'] == 'tool')}",
            "decode": _med([r.get("decode_tps") for r in rs]),
            "ttft": _med([r.get("ttft") for r in rs if r["task"] != "long-needle"]),
            "long_ttft": long_ttft,
            "secs": _med([r.get("seconds") for r in timed]),
            "watts": _med([r.get("avg_watts") for r in timed]),
            "vram": max([r.get("peak_vram_mb") or 0 for r in timed] or [0]) / 1024,
            "nzd_task": nzd / len(timed) if (nzd and timed) else None,
            "nzd_m": nzd / out_tok * 1e6 if (nzd and out_tok) else None,
            "note": d.get("note") or "",
        })
    lines = [
        "# SGLang Paged Experts vs Ollama: results",
        "",
        "| Run | Model | Passed | Tool calls | Decode tok/s | First token (s) | "
        "First token, 12k-token prompt (s) | Median task (s) | GPU W | Peak VRAM GB | "
        "NZD per task | NZD per 1M tokens |",
        "|---|---|---|---|---|---|---|---|---|---|---|---|",
    ]
    for r in rows:
        lines.append(
            f"| {r['name']} | {r['model']} | {r['pass']} | {r['tools']} | {_fmt(r['decode'])} | "
            f"{_fmt(r['ttft'], 2)} | {_fmt(r['long_ttft'], 2)} | {_fmt(r['secs'])} | "
            f"{_fmt(r['watts'], 0)} | {_fmt(r['vram'])} | {_fmt(r['nzd_task'], 4)} | "
            f"{_fmt(r['nzd_m'], 2)} |")
    lines += ["", "Notes:"]
    lines += [f"- {r['name']}: {r['note']}" for r in rows if r["note"]]
    lines += [
        "- Cost counts GPU power only. Paged runs also work the CPU, RAM and SSD, so their",
        "  real cost is somewhat higher; a wall-plug meter gives the true number.",
        "- Decode tok/s counts thinking tokens too, timed from the first token of any kind.",
        "- Each model uses its own default sampling, as Forge does. Same prompts, same limits.",
    ]
    text = "\n".join(lines) + "\n"
    with open(os.path.join(a.out, "report.md"), "w") as f:
        f.write(text)
    print(text)


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--name", help="short label for this run, e.g. ollama-qwen3.8-27b")
    p.add_argument("--kind", choices=["ollama", "openai"], default="openai")
    p.add_argument("--url", help="Ollama base URL, or the OpenAI /v1 base URL")
    p.add_argument("--model")
    p.add_argument("--repeats", type=int, default=3)
    p.add_argument("--max-tokens", type=int, default=8192)
    p.add_argument("--num-ctx", type=int, default=32768, help="Ollama only")
    p.add_argument("--effort", default="", help="reasoning_effort for OpenAI servers, if any")
    p.add_argument("--rate", type=float, default=0.2955, help="NZD per kWh")
    p.add_argument("--only", default="", help="comma-separated task ids")
    p.add_argument("--note", default="")
    p.add_argument("--out", default="/results")
    p.add_argument("--report", action="store_true")
    a = p.parse_args()
    if a.report:
        report(a)
    else:
        if not (a.name and a.url and a.model):
            p.error("--name, --url and --model are needed")
        run(a)


if __name__ == "__main__":
    main()
