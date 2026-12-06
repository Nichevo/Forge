# SGLang Paged Experts test

Runs mixture-of-experts models that are bigger than the GPU, with SGLang's
Paged Experts: each layer keeps its most-used experts on the GPU and copies
the rest in from pinned RAM, or from the NVMe when RAM runs out. The test
benches them against an Ollama model on the same tasks: quality, speed and
power cost.

Everything heavy runs in Docker (Docker Desktop with WSL 2), so nothing is
installed in Windows or WSL apart from the SGLang image and the models.

## The one command

Open this folder in Explorer, type `cmd` in the address bar, then:

```
sglang-test all
```

It asks one question at the start (whether to raise WSL's memory limit to
80 GB; say yes, it restarts WSL and you run the same command again). After
that it runs on its own:

1. Checks Docker sees the GPU, pulls the SGLang image (about 30 GB).
2. Measures how much RAM can be pinned, which sets the expert budget.
3. Downloads the models (about 48 GB and 186 GB, resumes if cut off). A model
   that doesn't fit Docker's disk is skipped with a note on how to make room.
4. Benches the Ollama model, unloads it, then starts each paged model in turn,
   benches it and stops it.
5. Writes `results/report.md`.

Quit Forge from its tray icon first: it could load a model onto the GPU in the
middle of the test. Ollama can stay running. Allow about 4 to 8 hours the
first time, mostly downloads; you can run `sglang-test setup` one night and
`sglang-test test` another.

## The models

| Key | Model | Size | How it runs here |
|---|---|---|---|
| `next80` | Qwen3-Next 80B-A3B Instruct, NVFP4 | 48 GB | Experts in RAM (about 41 GB pinned). Fast: about 116 tok/s on a 16 GB card, likely more on the 5090. A check that paging works well on this PC. |
| `flash` | Qwen3.8-Flash-Next, FP8 | 186 GB | 125B total, 6B active. Same family as qwen3.8:27b, so the real question: does a much bigger MoE beat the 27B? Experts in RAM plus NVMe; about 15 tok/s on a 16 GB card, slow first token on long prompts. |

The comparison model is `qwen3.8:27b` on Ollama. Change it with
`OLLAMA_MODEL=name`, and pick models with `MODELS="next80"`.

## What the bench measures

Ten tasks, three rounds each, checked automatically: maths and logic with one
right answer, three Python functions run against tests, a JSON extraction, two
tool calls (does it call the right tool with the right arguments, which Forge
depends on), and finding one fact in a 12k-token log (first-token time on a
long prompt, where paged experts are weakest).

To keep it fair:

- The same prompts, limits (8192 output tokens, 32k window) and repeats for
  every model; each model uses its own default sampling and thinking, as Forge
  does.
- Ollama is called the way Forge calls it (native API, 32k window); SGLang
  through its OpenAI-compatible API, the way Forge would.
- Times are taken the same way for both, from the client side. Decode speed
  counts thinking tokens too.
- One model on the GPU at a time: Ollama's models are unloaded first.
- Cost is GPU power from `nvidia-smi` at 0.2955 NZD/kWh (`NZD_PER_KWH`).
  Paged runs also work the CPU, RAM and SSD, so their true cost is a little
  higher; a wall-plug meter gives the exact number.

## Using a paged model from Forge

```
sglang-test serve next80
```

starts it on `http://localhost:30000/v1` as `qwen3-next-80b-paged` (or
`qwen3.8-flash-next-paged`). Add this to `forge.toml` and restart Forge:

```toml
[[backends]]
name = "sglang"
kind = "openai"
url = "http://localhost:30000/v1"
vram_gb = 32
```

Then set a task's or project's backend to `sglang`. `sglang-test stop` ends
it. Only run one of Ollama's GPU models or the paged model at a time.

## Other commands

`status`, `report`, `stop`, `restore-wsl` (puts `.wslconfig` back),
`clean` (removes the models, cache and image; keeps results).

## If something goes wrong

- A model doesn't start: `results/<model>-server-error.log` has the last
  lines of SGLang's log.
- "only N GB could be pinned": close big programs, or raise WSL's memory.
- Docker's disk is full: Docker Desktop > Settings > Resources > Advanced >
  Disk image location can move it to a bigger NVMe drive.
