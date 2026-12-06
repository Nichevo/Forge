#!/usr/bin/env bash
# Big-model test: run models that are too big for the GPU, or squeezed to
# fit, and bench them against Ollama models on the same checked tasks.
#
#   edge0   Edge0-145B (Qwen3.8-Flash-Next rebuilt, 10B active), vLLM + edge0-vllm plugin
#   nariq   Qwen3.8-27B NariQ 3.0 bits (10 GB), nari-llama.cpp
#   next80  Qwen3-Next 80B-A3B NVFP4, SGLang Paged Experts (experts in RAM)
#   flash   Qwen3.8-Flash-Next FP8 (186 GB), SGLang Paged Experts (RAM + NVMe)
#   Ollama: qwen3.8:27b and Ternary Bonsai 2.5 27B (Q2_0, from Hugging Face)
#
# Runs in WSL (any distro with Docker Desktop's WSL integration on). Every
# server runs in a Docker container, so nothing is installed in WSL itself.
#
#   ./sglang-test.sh all        setup, then the test, then the report (unattended
#                               after the first question)
#   ./sglang-test.sh setup      check the PC, get the images, download the models
#   ./sglang-test.sh test       bench the Ollama models, then each downloaded model
#   ./sglang-test.sh serve M    start one model on http://localhost:30000/v1 for
#                               Forge (M = edge0, nariq, next80 or flash); `stop` ends it
#   ./sglang-test.sh report     rebuild results/report.md
#   ./sglang-test.sh status     what is downloaded and running
#   ./sglang-test.sh clean      remove the downloads, caches and images (asks first)
#
# Settings (environment variables): MODELS (default "edge0 nariq next80 flash",
# in order; one that doesn't fit the disk is skipped), OLLAMA_MODELS (default
# "qwen3.8:27b hf.co/prism-ml/Ternary-Bonsai-2.5-27B-GGUF:Q2_0"), REPEATS (3),
# NZD_PER_KWH (0.2955), WSL_MEMORY_GB (80), HF_TOKEN (none of these need one).

set -euo pipefail

IMAGE="${SGLANG_IMAGE:-lmsysorg/sglang:v1.0.0}"            # also runs downloads and the bench
NARI_IMAGE="ghcr.io/nari-labs/nari-llama.cpp:b12431-nariv0"
EDGE0_IMAGE="forge-edge0-vllm:96cd022"                      # built from edge0-vllm at this commit
EDGE0_REPO="https://github.com/andynoodles/edge0-vllm"
EDGE0_COMMIT="96cd02271756dfd5a07724a7e40c21944aa793a9"
NET="sglang-test"
SERVER="sglang-test-server"
HF_VOL="sglang-test-hf"           # SGLang's model downloads
CACHE_VOL="sglang-test-cache"     # SGLang's expert cache and PLE table (on the NVMe)
MODELS_VOL="sglang-test-models"   # Edge0 and NariQ files
PORT="${PORT:-30000}"
OLLAMA_URL_IN_DOCKER="${OLLAMA_URL:-http://host.docker.internal:11434}"
OLLAMA_MODELS="${OLLAMA_MODELS:-${OLLAMA_MODEL:-qwen3.8:27b} hf.co/prism-ml/Ternary-Bonsai-2.5-27B-GGUF:Q2_0}"
MODELS="${MODELS:-edge0 nariq next80 flash}"
REPEATS="${REPEATS:-3}"
RATE="${NZD_PER_KWH:-0.2955}"
WSL_MEMORY_GB="${WSL_MEMORY_GB:-80}"
HERE="$(cd "$(dirname "$0")" && pwd)"
RESULTS="$HERE/results"
mkdir -p "$RESULTS"

say()  { printf '\n\033[1m== %s\033[0m\n' "$*"; }
ok()   { printf '   ok: %s\n' "$*"; }
warn() { printf '   \033[33mnote:\033[0m %s\n' "$*"; }
die()  { printf '\n\033[31mStopped:\033[0m %s\n' "$*" >&2; exit 1; }

# ---------------------------------------------------------------- the models
engine() { case "$1" in
  edge0) echo edge0 ;; nariq) echo llamacpp ;; next80|flash) echo sglang ;;
  *) die "unknown model '$1' (use edge0, nariq, next80 or flash)" ;; esac; }
model_repo() { case "$1" in
  edge0)  echo "andynoodles/Edge0-145B-NVFP4-vLLM" ;;
  nariq)  echo "nari-labs/Qwen3.8-27B-NariQ-GGUF" ;;
  next80) echo "nvidia/Qwen3-Next-80B-A3B-Instruct-NVFP4" ;;
  flash)  echo "Qwen/Qwen3.8-Flash-Next-FP8" ;; esac; }
model_name() { case "$1" in
  edge0)  echo "edge0-145b" ;;
  nariq)  echo "qwen3.8-27b-nariq-3.0" ;;
  next80) echo "qwen3-next-80b-paged" ;;
  flash)  echo "qwen3.8-flash-next-paged" ;; esac; }
# GB to download, and extra free GB the engine writes on first start
model_gb() { case "$1" in edge0) echo 114 ;; nariq) echo 11 ;; next80) echo 48 ;; flash) echo 186 ;; esac; }
model_cache_gb() { case "$1" in edge0) echo 25 ;; nariq) echo 2 ;; next80) echo 50 ;; flash) echo 160 ;; esac; }
model_note() { case "$1" in
  edge0)  echo "vLLM + edge0-vllm plugin: hot experts in VRAM, the rest in pinned RAM, PLE table on the NVMe." ;;
  nariq)  echo "nari-llama.cpp, 3.0 bits per weight, all on the GPU." ;;
  next80) echo "SGLang paged experts." ;;
  flash)  echo "SGLang paged experts, RAM + NVMe." ;; esac; }

NARIQ_FILE="Qwen3.8-27B-NariQ-3.0bpw.gguf"

# SGLang launch flags. Both use the disk tier: when the experts fit the pinned
# RAM budget it only caches them for faster starts; when they don't, the rest
# is read from the NVMe. Context is 32k so Forge's usual window fits.
sglang_flags() {
  local host_gb="$1"
  case "$2" in
  next80) echo "--enable-paged-experts --paged-experts-enable-disk --paged-experts-host-memory-gb $host_gb \
    --moe-runner-backend marlin --disable-shared-experts-fusion --kv-cache-dtype bf16 \
    --attention-backend triton --disable-radix-cache \
    --context-length 32768 --max-total-tokens 40960 --max-running-requests 2 \
    --mem-fraction-static 0.88 --tool-call-parser auto --reasoning-parser auto" ;;
  flash) echo "--enable-paged-experts --paged-experts-enable-disk --paged-experts-host-memory-gb $host_gb \
    --ple-offload-embedding --ple-offload-backend file --ple-offload-dir /cache/ple \
    --mem-fraction-static 0.90 --max-running-requests 1 --context-length 32768 \
    --chunked-prefill-size 16384 --cuda-graph-max-bs-decode 1 \
    --cuda-graph-backend-prefill disabled --disable-radix-cache \
    --tool-call-parser auto --reasoning-parser auto" ;;
  esac
}

downloaded() { [ -f "$RESULTS/.downloaded-$1" ]; }

# ---------------------------------------------------------------- helpers
docker_ok() {
  command -v docker >/dev/null || die "docker is not found in WSL. Open Docker Desktop > Settings > \
Resources > WSL integration, turn it on for this distro, then run this again."
  docker info >/dev/null 2>&1 || die "Docker is not running. Start Docker Desktop, wait for it to say \
'Engine running', then run this again."
}

in_image() { # run a one-off command in the SGLang image with the GPU and the volumes
  docker run --rm --gpus all --ipc=host --ulimit memlock=-1 \
    -v "$HF_VOL":/root/.cache/huggingface -v "$CACHE_VOL":/cache -v "$MODELS_VOL":/models \
    -e HF_TOKEN="${HF_TOKEN:-}" "$@"
}

curl_in_docker() { docker run --rm --network "$NET" curlimages/curl:latest -fsS "$@"; }

free_gb() {
  docker run --rm -v "$HF_VOL":/x alpine:3 df -BG /x | awk 'NR==2 {gsub("G","",$4); print $4}'
}

host_gb() { cat "$RESULTS/host_gb" 2>/dev/null || echo 36; }

forge_running() {
  command -v tasklist.exe >/dev/null || return 1
  tasklist.exe 2>/dev/null | grep -qiE '^(forged|forge-desktop)\.exe'
}

slug() { local s="${1//[:\/]/-}"; echo "${s,,}"; }

# ---------------------------------------------------------------- setup
check_wsl_memory() {
  say "WSL memory"
  local total_gb
  total_gb=$(awk '/MemTotal/ {printf "%d", $2/1048576}' /proc/meminfo)
  ok "WSL can use about ${total_gb} GB now"
  if [ "$total_gb" -ge $((WSL_MEMORY_GB - 6)) ]; then return; fi
  command -v cmd.exe >/dev/null || { warn "can't reach Windows to raise it; carrying on"; return; }
  local win_home cfg
  win_home=$(cmd.exe /c "echo %USERPROFILE%" 2>/dev/null | tr -d '\r')
  cfg="$(wslpath "$win_home")/.wslconfig"
  echo
  echo "   These models keep their experts in pinned RAM, and WSL only lets about"
  echo "   half of its memory be pinned. Raising WSL's limit to ${WSL_MEMORY_GB} GB gives them"
  echo "   room. It is a ceiling, not a reservation: Windows gets the memory back"
  echo "   when WSL doesn't use it."
  echo "   This edits $win_home\\.wslconfig (a backup is kept) and restarts WSL"
  echo "   and Docker Desktop. Undo any time with: ./sglang-test.sh restore-wsl"
  read -r -p "   Raise WSL's memory limit to ${WSL_MEMORY_GB} GB now? [y/N] " yn
  case "$yn" in [yY]*) ;; *) warn "left as is; big models will lean on the NVMe more"; return ;; esac
  [ -f "$cfg" ] && cp "$cfg" "$cfg.before-sglang-test"
  [ -f "$cfg" ] || : > "$cfg"
  sed -i 's/\r$//' "$cfg"
  if grep -qE '^[[:space:]]*memory[[:space:]]*=' "$cfg"; then
    sed -i -E "s/^[[:space:]]*memory[[:space:]]*=.*/memory=${WSL_MEMORY_GB}GB/" "$cfg"
  elif grep -q '^\[wsl2\]' "$cfg"; then
    sed -i "/^\[wsl2\]/a memory=${WSL_MEMORY_GB}GB" "$cfg"
  else
    printf '\n[wsl2]\nmemory=%sGB\n' "$WSL_MEMORY_GB" >> "$cfg"
  fi
  ok "saved. WSL restarts now: when Docker Desktop says 'Engine running' again,"
  echo "   run the same command again and it carries on."
  sleep 3
  wsl.exe --shutdown
  exit 0
}

restore_wsl() {
  local win_home cfg
  win_home=$(cmd.exe /c "echo %USERPROFILE%" 2>/dev/null | tr -d '\r')
  cfg="$(wslpath "$win_home")/.wslconfig"
  if [ -f "$cfg.before-sglang-test" ]; then mv "$cfg.before-sglang-test" "$cfg"; ok "restored"
  else warn "no backup found; $cfg left as is"; fi
  echo "   Takes effect after: wsl --shutdown (in PowerShell)"
}

measure_pinned() {
  say "How much RAM can be pinned (sets the expert budget)"
  local pinned cap
  cap=$(( $(awk '/MemTotal/ {printf "%d", $2/1048576}' /proc/meminfo) - 8 ))
  pinned=$(in_image -i -e CAP="$cap" "$IMAGE" python3 - <<'PY'
import os, torch
got, blocks, cap = 0, [], int(os.environ["CAP"])
try:
    while got + 2 <= cap:
        blocks.append(torch.empty(2 * 1024**3, dtype=torch.uint8, pin_memory=True))
        got += 2
except Exception:
    pass
print(got)
PY
)
  pinned=${pinned//[^0-9]/}; pinned=${pinned:-0}
  local budget=$(( pinned * 85 / 100 ))
  [ "$budget" -ge 8 ] || die "only ${pinned} GB could be pinned. Close other programs and try again."
  echo "$budget" > "$RESULTS/host_gb"
  ok "${pinned} GB can be pinned; the experts get ${budget} GB"
  [ "$budget" -ge 42 ] || warn "next80's experts need 41 GB to run fully from RAM; the rest will come from the NVMe"
  [ "$budget" -ge 36 ] || warn "edge0 will use its smaller preset (33 GB pinned)"
}

setup_ollama() {
  say "Ollama models, for the comparison"
  if ! curl_in_docker "$OLLAMA_URL_IN_DOCKER/api/tags" > "$RESULTS/.ollama-tags.json" 2>/dev/null; then
    warn "can't reach Ollama from Docker at $OLLAMA_URL_IN_DOCKER. Start Ollama, then run setup again."
    return
  fi
  local om
  for om in $OLLAMA_MODELS; do
    if grep -qF "\"$om\"" "$RESULTS/.ollama-tags.json"; then ok "Ollama has $om"; continue; fi
    echo "   pulling $om into Ollama..."
    if curl_in_docker -m 7200 "$OLLAMA_URL_IN_DOCKER/api/pull" \
         -d "{\"model\":\"$om\",\"stream\":false}" >/dev/null 2>&1; then ok "pulled $om"
    else warn "couldn't pull $om; it will be skipped (an older Ollama may not read this file type)"; fi
  done
}

download_sglang() { # $1 = model key
  in_image -e HF_HUB_ENABLE_HF_TRANSFER=1 "$IMAGE" bash -c \
    "command -v hf >/dev/null && hf download '$(model_repo "$1")' || huggingface-cli download '$(model_repo "$1")'" \
    >/dev/null
}

download_nariq() {
  docker pull -q "$NARI_IMAGE" >/dev/null
  in_image -e HF_HUB_ENABLE_HF_TRANSFER=1 "$IMAGE" bash -c \
    "hf download '$(model_repo nariq)' '$NARIQ_FILE' --local-dir /models/nariq" >/dev/null
}

download_edge0() {
  # The plugin's source at a fixed commit, then its image (NVIDIA's vLLM image + the plugin, about 25 GB).
  if [ ! -f "$HERE/.edge0-vllm/serve.sh" ]; then
    rm -rf "$HERE/.edge0-vllm"
    docker run --rm -v "$HERE":/w alpine/git:latest clone -q "$EDGE0_REPO" /w/.edge0-vllm
  fi
  docker run --rm -v "$HERE/.edge0-vllm":/r -w /r alpine/git:latest checkout -q "$EDGE0_COMMIT"
  docker image inspect "$EDGE0_IMAGE" >/dev/null 2>&1 \
    || docker build -q -f "$HERE/.edge0-vllm/docker/Dockerfile" -t "$EDGE0_IMAGE" "$HERE/.edge0-vllm" >/dev/null
  in_image -e HF_HUB_ENABLE_HF_TRANSFER=1 "$IMAGE" bash -c \
    "hf download '$(model_repo edge0)' --local-dir /models/Edge0-145B-NVFP4-vLLM && \
     hf download incoai/Qwen3.8-Flash-Next-DFlash2 --local-dir /models/Qwen3.8-Flash-Next-DFlash2" >/dev/null
}

setup() {
  say "Docker and the GPU"
  docker_ok
  ok "Docker is running"
  check_wsl_memory

  say "SGLang image ($IMAGE, about 30 GB, once; it also runs the downloads and the bench)"
  docker pull "$IMAGE"
  docker network inspect "$NET" >/dev/null 2>&1 || docker network create "$NET" >/dev/null
  docker volume create "$HF_VOL" >/dev/null
  docker volume create "$CACHE_VOL" >/dev/null
  docker volume create "$MODELS_VOL" >/dev/null
  docker run --rm -v "$CACHE_VOL":/cache alpine:3 mkdir -p /cache/ple
  in_image "$IMAGE" nvidia-smi --query-gpu=name,memory.total,driver_version --format=csv,noheader \
    || die "Docker can't see the GPU. Update the NVIDIA driver and Docker Desktop, then try again."
  ok "the container sees the GPU"
  measure_pinned
  setup_ollama

  say "Downloading the models (resumes if cut off)"
  local m need free
  for m in $MODELS; do
    if downloaded "$m"; then ok "$m already downloaded"; continue; fi
    need=$(( $(model_gb "$m") + $(model_cache_gb "$m") + 10 ))
    free=$(free_gb)
    if [ "$free" -lt "$need" ]; then
      warn "skipping $m: it needs about ${need} GB free in Docker's disk and ${free} GB is free."
      warn "To make room, Docker Desktop > Settings > Resources > Advanced > Disk image location"
      warn "can move Docker's disk to a bigger NVMe drive (D:). Then run setup again."
      continue
    fi
    echo "   $m: $(model_repo "$m") (about $(model_gb "$m") GB)"
    "download_$(engine "$m")" "$m" || die "the $m download stopped; run setup again to resume it."
    touch "$RESULTS/.downloaded-$m"
    ok "$m downloaded"
  done

  say "Setup done"
  status
  echo
  echo "   Next: ./sglang-test.sh test   (takes 2 to 5 hours; leave the PC alone)"
}

# ---------------------------------------------------------------- serving
stop_server() { docker rm -f "$SERVER" >/dev/null 2>&1 || true; }

run_sglang() { # $1 = model key
  # shellcheck disable=SC2046
  docker run -d --name "$SERVER" --gpus all --ipc=host --ulimit memlock=-1 --shm-size 16g \
    --network "$NET" -p "127.0.0.1:$PORT:30000" \
    -v "$HF_VOL":/root/.cache/huggingface -v "$CACHE_VOL":/cache \
    -e SGLANG_CACHE_DIR=/cache -e HF_HUB_OFFLINE=1 \
    -e PYTORCH_CUDA_ALLOC_CONF=expandable_segments:True \
    "$IMAGE" python3 -m sglang.launch_server --model-path "$(model_repo "$1")" \
      --served-model-name "$(model_name "$1")" --host 0.0.0.0 --port 30000 \
      $(sglang_flags "$(host_gb)" "$1") >/dev/null
}

run_llamacpp() { # nariq: the image's entry point is llama-server
  docker run -d --name "$SERVER" --gpus all --network "$NET" -p "127.0.0.1:$PORT:30000" \
    -v "$MODELS_VOL":/models:ro "$NARI_IMAGE" \
    -m "/models/nariq/$NARIQ_FILE" --alias "$(model_name nariq)" -c 32768 -ngl 99 --jinja \
    --temp 1.0 --top-p 0.95 --top-k 20 --min-p 0 --host 0.0.0.0 --port 30000 >/dev/null
}

run_edge0() {
  # edge0-vllm's own serve.sh builds the docker command (its tuned settings for
  # one 5090); it is printed with DRY_RUN=1 and started here on this test's
  # network and volume instead of the host network and a host folder.
  local preset=single extra=()
  [ "$(host_gb)" -ge 36 ] || preset=tuned
  [ "$preset" = tuned ] && extra+=(SPEC_METHOD=dflash2 SPEC_K=3)
  [ "$(host_gb)" -ge 44 ] || extra+=(EDGE0_TIER_SPARE=0)
  grep -qw avx512f /proc/cpuinfo || extra+=(EDGE0_CPU_EXPERTS=0)
  mkdir -p "$HOME/.cache/edge0-vllm"
  local cmd
  cmd=$(env DRY_RUN=1 PRESET="$preset" "${extra[@]}" IMAGE="$EDGE0_IMAGE" NAME="$SERVER" \
        PORT=30000 SERVED_NAME="$(model_name edge0)" MODELS_ROOT=/edge0models \
        MODEL_DIR=/edge0models/Edge0-145B-NVFP4-vLLM DFLASH_DIR=/edge0models/Qwen3.8-Flash-Next-DFlash2 \
        PLE_DIR="" WORK_DIR="$HERE/.edge0-vllm" CACHE_DIR="$HOME/.cache/edge0-vllm" \
        bash "$HERE/.edge0-vllm/serve.sh" \
        --enable-auto-tool-choice --tool-call-parser "${EDGE0_TOOL_PARSER:-qwen3_coder}" \
        --reasoning-parser qwen3)
  cmd=${cmd/docker run --rm /docker run -d}
  cmd=${cmd/--network host/--network $NET -p 127.0.0.1:$PORT:30000}
  cmd=${cmd/-v \/edge0models:\/models/-v $MODELS_VOL:\/models}
  echo "$cmd" > "$RESULTS/edge0-command.txt"
  eval "$cmd" >/dev/null
}

start_server() { # $1 = model key; waits until it answers
  local m="$1"
  downloaded "$m" || die "$m isn't downloaded yet; run ./sglang-test.sh setup first."
  stop_server
  say "Starting $m ($(model_note "$m")) The first start can take 10-60 min."
  "run_$(engine "$m")" "$m"
  local waited=0
  until curl_in_docker -m 5 "http://$SERVER:30000/health" >/dev/null 2>&1; do
    if ! docker ps -q -f name="^${SERVER}$" | grep -q .; then
      docker logs --tail 60 "$SERVER" > "$RESULTS/$m-server-error.log" 2>&1 || true
      tail -n 15 "$RESULTS/$m-server-error.log"
      return 1
    fi
    sleep 15; waited=$((waited + 15))
    [ $((waited % 300)) -eq 0 ] && echo "   still starting ($((waited / 60)) min)..."
    [ "$waited" -ge 5400 ] && { warn "no answer after 90 min"; return 1; }
  done
  docker logs "$SERVER" 2>&1 | grep -iE "resident|paged|hot expert|placement" | tail -n 3 \
    > "$RESULTS/$m-resident.txt" || true
  ok "$m is up at http://localhost:$PORT/v1 as '$(model_name "$m")'"
  sed 's/^/   /' "$RESULTS/$m-resident.txt"
}

serve() {
  docker_ok
  [ -n "${1:-}" ] || die "say which model: ./sglang-test.sh serve edge0 (or nariq, next80, flash)"
  engine "$1" >/dev/null
  unload_ollama
  start_server "$1" || die "it didn't start; see results/$1-server-error.log"
  echo
  echo "   For Forge, add this backend to forge.toml (Settings > Backends) and restart Forge:"
  echo "     [[backends]]"
  echo "     name = \"bigmodel\""
  echo "     kind = \"openai\""
  echo "     url = \"http://localhost:$PORT/v1\""
  echo "     vram_gb = 32"
  echo "   Then pick model '$(model_name "$1")' on a task. Stop it with: ./sglang-test.sh stop"
}

unload_ollama() {
  curl_in_docker "$OLLAMA_URL_IN_DOCKER/api/ps" 2>/dev/null \
    | grep -o '"name":"[^"]*"' | cut -d'"' -f4 | while read -r name; do
      curl_in_docker "$OLLAMA_URL_IN_DOCKER/api/generate" \
        -d "{\"model\":\"$name\",\"keep_alive\":0}" >/dev/null 2>&1 || true
      echo "   unloaded $name from Ollama to free the GPU"
    done || true
  sleep 3
}

# ---------------------------------------------------------------- the test
bench() { # name kind url model note [extra args]
  local name="$1" kind="$2" url="$3" model="$4" note="$5"; shift 5
  in_image --network "$NET" \
    -v "$HERE/bench.py":/bench.py:ro -v "$RESULTS":/results \
    "$IMAGE" python3 -I /bench.py --name "$name" --kind "$kind" --url "$url" --model "$model" \
      --repeats "$REPEATS" --rate "$RATE" --note "$note" "$@"
}

test_all() {
  docker_ok
  if forge_running; then
    die "Forge is running and could load a model onto the GPU mid-test. Quit Forge from its tray \
icon (right-click > Quit), then run this again. Ollama can stay running."
  fi
  docker network inspect "$NET" >/dev/null 2>&1 || die "run setup first."

  local om
  for om in $OLLAMA_MODELS; do
    say "Ollama: $om"
    bench "ollama-$(slug "$om")" ollama "$OLLAMA_URL_IN_DOCKER" "$om" "Ollama, fully on the GPU." \
      || warn "the $om run failed; is Ollama running with it?"
    unload_ollama
  done

  local used
  used=$(in_image "$IMAGE" nvidia-smi --query-gpu=memory.used --format=csv,noheader,nounits | head -1)
  [ "${used:-0}" -lt 3000 ] || warn "${used} MB of VRAM is still in use by something else; results may suffer"

  local m
  for m in $MODELS; do
    downloaded "$m" || { warn "$m not downloaded; skipped"; continue; }
    say "$m"
    if start_server "$m"; then
      local k; k=$(tr '\n' ' ' < "$RESULTS/$m-resident.txt" | cut -c1-160)
      bench "$m" openai "http://$SERVER:30000/v1" "$(model_name "$m")" "$(model_note "$m") $k" \
        || warn "the $m bench stopped early"
    else
      warn "$m didn't start; see results/$m-server-error.log"
    fi
    stop_server
  done

  report
}

report() {
  say "Report"
  in_image -v "$HERE/bench.py":/bench.py:ro -v "$RESULTS":/results \
    "$IMAGE" python3 -I /bench.py --report
  echo "   Saved: $RESULTS/report.md (and one .json per model with every answer's numbers)"
}

status() {
  local m
  for m in edge0 nariq next80 flash; do
    if downloaded "$m"; then echo "   $m: downloaded ($(model_repo "$m"))"; else echo "   $m: not downloaded"; fi
  done
  [ -f "$RESULTS/host_gb" ] && echo "   pinned RAM budget for experts: $(host_gb) GB"
  docker ps -q -f name="^${SERVER}$" | grep -q . && echo "   a model is being served on port $PORT" || true
  echo "   free in Docker's disk: $(free_gb) GB"
}

clean() {
  read -r -p "Remove the downloaded models, caches and images (not the Ollama models)? [y/N] " yn
  case "$yn" in [yY]*) ;; *) return ;; esac
  stop_server
  docker volume rm "$HF_VOL" "$CACHE_VOL" "$MODELS_VOL" >/dev/null 2>&1 || true
  docker network rm "$NET" >/dev/null 2>&1 || true
  docker image rm "$IMAGE" "$NARI_IMAGE" "$EDGE0_IMAGE" >/dev/null 2>&1 || true
  rm -rf "$RESULTS"/.downloaded-* "$RESULTS/host_gb" "$HERE/.edge0-vllm"
  ok "removed. Results in $RESULTS were kept. Remove Bonsai from Ollama with: ollama rm <name>"
}

case "${1:-}" in
  all) setup; test_all ;;
  setup) setup ;;
  test) test_all ;;
  serve) serve "${2:-}" ;;
  stop) stop_server; ok "stopped" ;;
  report) report ;;
  status) docker_ok; status ;;
  restore-wsl) restore_wsl ;;
  clean) docker_ok; clean ;;
  *) sed -n '2,28p' "$0" | sed 's/^# \{0,1\}//' ;;
esac
