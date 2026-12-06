# Big-model test

Runs models that are too big for the GPU, or squeezed hard to fit it, and
benches them against Ollama models on the same checked tasks: quality, tool
calls, speed and power cost.

Every server runs in Docker (Docker Desktop with WSL 2), so nothing is
installed in Windows or WSL apart from the images and the models. Two Ollama
models are pulled into your Ollama.

## The one command

Open this folder in Explorer, type `cmd` in the address bar, then:

```
sglang-test all
```

It asks one question at the start: whether to raise WSL's memory limit to
80 GB. Say yes. It restarts WSL, and then you run the same command again.
After that it runs on its own:

1. Checks that Docker sees the GPU and gets the images (SGLang, nari-llama.cpp,
   and an Edge0 image built from NVIDIA's vLLM image plus the edge0-vllm plugin).
2. Measures how much RAM can be pinned. That sets the budget for the experts.
3. Pulls the Ollama models if they are missing, and downloads the other models
   (they resume if cut off). A model that doesn't fit Docker's disk is skipped,
   with a note on how to make room.
4. Benches each Ollama model, unloads it, then starts each other model in turn,
   benches it and stops it.
5. Writes `results/report.md`.

Quit Forge from its tray icon first, because it could load a model onto the
GPU in the middle of the test. Ollama can stay running. The first time takes
most of a day, mostly downloads (about 360 GB for everything). You can run
`sglang-test setup` one night and `sglang-test test` another.

## The models

| Key | Model | Size | How it runs | Licence |
|---|---|---|---|---|
| Ollama | qwen3.8:27b | 17 GB | Ollama, all on the GPU. The model to beat. | Apache-2.0 |
| Ollama | Ternary Bonsai 2.5 27B, Q2_0 | 7.7 GB | Ollama, from Hugging Face. Replaces Bonsai 2, which looped on long tasks. Needs a recent Ollama (llama.cpp b11556 or newer), or it may give garbage. | Apache-2.0 |
| `nariq` | Qwen3.8-27B NariQ, 3.0 bits | 10 GB | nari-llama.cpp in Docker (Ollama can't read it yet), all on the GPU. Should be about as good as the 27B, using a third of the VRAM. | Apache-2.0 |
| `edge0` | Edge0-145B, NVFP4 | 112 GB | vLLM with the community edge0-vllm plugin, tuned for one 32 GB 5090. Hot experts stay in VRAM, the rest sit in pinned RAM, and the 51 GB table is read from the NVMe. About 140 tok/s reported on a 5090. A rebuilt Qwen3.8-Flash-Next that its makers say beats it on coding agents. | Edge0 Community Model License: fine for personal and internal use. Selling it or running it as a paid service needs a licence. |
| `next80` | Qwen3-Next 80B-A3B Instruct, NVFP4 | 48 GB | SGLang Paged Experts, experts in RAM (about 41 GB pinned). | Apache-2.0 |
| `flash` | Qwen3.8-Flash-Next, FP8 | 186 GB | SGLang Paged Experts, experts in RAM plus the NVMe. Slow first token on long prompts. Last in line: skipped if the disk is short. | Qwen Community |

Choose models with `MODELS="edge0 nariq"` and `OLLAMA_MODELS="qwen3.8:27b"`.

Things to know about Edge0: the plugin is a small community project (one
author, tested only on a 5090 with a Ryzen 9950X). Its CPU helper needs AVX-512.
Without AVX-512 the script turns the helper off, which makes it slower. With less
than 36 GB of pinnable RAM it uses the plugin's smaller preset. Tool calls use
vLLM's `qwen3_coder` parser. If they fail in the report, run again with
`EDGE0_TOOL_PARSER=hermes`.

## What the bench measures

Ten tasks, three rounds each, all checked automatically:

- maths and logic with one right answer
- three Python functions, run against tests
- a JSON extraction
- two tool calls: does it call the right tool with the right arguments, which Forge depends on
- finding one fact in a 12k-token log, which times the first token on a long prompt (where offloaded experts are weakest)

To keep it fair:

- Every model gets the same prompts, the same limits (8192 output tokens, a 32k window) and the same number of rounds. Each one uses its own default sampling and thinking, as Forge does.
- Ollama is called the way Forge calls it: its native API with a 32k window. The other servers are called through their OpenAI-compatible API, the way Forge would.
- Times are taken the same way for every model, from the client side. Decode speed counts thinking tokens too.
- Only one model is on the GPU at a time: Ollama's models are unloaded first.
- Cost is GPU power from `nvidia-smi` at 0.2955 NZD/kWh (`NZD_PER_KWH`). Offloaded models also work the CPU, RAM and SSD, so their true cost is a little higher. A wall-plug meter gives the exact number.

## Using one of these models from Forge

```
sglang-test serve edge0
```

starts it on `http://localhost:30000/v1` (the model's name is printed). Add
this to `forge.toml` and restart Forge:

```toml
[[backends]]
name = "bigmodel"
kind = "openai"
url = "http://localhost:30000/v1"
vram_gb = 32
```

Then set a task's or project's backend to `bigmodel`. `sglang-test stop` ends
it. Run only one of Ollama's GPU models or this server at a time.

## Other commands

- `status`
- `report`
- `stop`
- `restore-wsl` (puts `.wslconfig` back)
- `clean` (removes the models, caches and images, and keeps the results)

## If something goes wrong

- **A model doesn't start:** `results/<model>-server-error.log` has the last lines of its log. For Edge0, the exact docker command is in `results/edge0-command.txt`.
- **"only N GB could be pinned":** close big programs, or raise WSL's memory.
- **Docker's disk is full:** Docker Desktop > Settings > Resources > Advanced > Disk image location can move it to a bigger NVMe drive.
