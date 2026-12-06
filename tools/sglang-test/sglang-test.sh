#!/usr/bin/env bash
# SGLang Paged Experts test: run big MoE models with their experts paged from
# RAM / NVMe on one GPU, and bench them against an Ollama model.
#
# Runs in WSL (any distro with Docker Desktop's WSL integration on). Everything
# heavy happens in Docker containers, so nothing is installed in WSL itself.
#
#   ./sglang-test.sh all        setup, then the test, then the report (unattended
#                               after the first question)
#   ./sglang-test.sh setup      check the PC, pull SGLang, download the models
#   ./sglang-test.sh test       bench Ollama, then each downloaded paged model
#   ./sglang-test.sh serve M    start one paged model on http://localhost:30000/v1
#                               for Forge (M = next80 or flash); `stop` ends it
#   ./sglang-test.sh report     rebuild results/report.md
#   ./sglang-test.sh status     what is downloaded and running
#   ./sglang-test.sh clean      remove the downloads, caches and image (asks first)
#
# Settings (environment variables): OLLAMA_MODEL (default qwen3.8:27b),
# MODELS (default "next80 flash"), REPEATS (3), NZD_PER_KWH (0.2955),
# WSL_MEMORY_GB (80), HF_TOKEN (only for gated models; none here need it).

set -euo pipefail

IMAGE="${SGLANG_IMAGE:-lmsysorg/sglang:v1.0.0}"
NET="sglang-test"
SERVER="sglang-test-server"
HF_VOL="sglang-test-hf"       # model downloads
CACHE_VOL="sglang-test-cache" # SGLang's expert cache and PLE table (on the NVMe)
PORT="${PORT:-30000}"
OLLAMA_URL_IN_DOCKER="${OLLAMA_URL:-http://host.docker.internal:11434}"
OLLAMA_MODEL="${OLLAMA_MODEL:-qwen3.8:27b}"
MODELS="${MODELS:-next80 flash}"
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
# repo | served name | GB to download | extra free GB for the expert cache
model_repo() { case "$1" in
  next80) echo "nvidia/Qwen3-Next-80B-A3B-Instruct-NVFP4" ;;
  flash)  echo "Qwen/Qwen3.8-Flash-Next-FP8" ;;
  *) die "unknown model '$1' (use next80 or flash)" ;; esac; }
model_name() { case "$1" in
  next80) echo "qwen3-next-80b-paged" ;;
  flash)  echo "qwen3.8-flash-next-paged" ;; esac; }
model_gb() { case "$1" in next80) echo 48 ;; flash) echo 186 ;; esac; }
model_cache_gb() { case "$1" in next80) echo 50 ;; flash) echo 160 ;; esac; }

# Launch flags. Both use the disk tier: when the experts fit the pinned RAM
# budget it only caches them for faster starts; when they don't, the rest is
# read from the NVMe. Context is 32k so Forge's usual window fits.
model_flags() {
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

in_image() { # run a one-off command in the SGLang image with the GPU
  docker run --rm --gpus all --ipc=host --ulimit memlock=-1 \
    -v "$HF_VOL":/root/.cache/huggingface -v "$CACHE_VOL":/cache \
    -e HF_TOKEN="${HF_TOKEN:-}" "$@"
}

free_gb() {
  docker run --rm -v "$HF_VOL":/x alpine:3 df -BG /x | awk 'NR==2 {gsub("G","",$4); print $4}'
}

forge_running() {
  command -v tasklist.exe >/dev/null || return 1
  tasklist.exe 2>/dev/null | grep -qiE '^(forged|forge-desktop)\.exe'
}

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
  echo "   Paged experts keep the model's experts in pinned RAM, and WSL only lets"
  echo "   about half of its memory be pinned. Raising WSL's limit to ${WSL_MEMORY_GB} GB lets"
  echo "   the 80B model run fully from RAM. It is a ceiling, not a reservation:"
  echo "   Windows gets the memory back when WSL doesn't use it."
  echo "   This edits $win_home\\.wslconfig (a backup is kept) and restarts WSL"
  echo "   and Docker Desktop. Undo any time with: ./sglang-test.sh restore-wsl"
  read -r -p "   Raise WSL's memory limit to ${WSL_MEMORY_GB} GB now? [y/N] " yn
  case "$yn" in [yY]*) ;; *) warn "left as is; the 80B model will use the NVMe for the rest"; return ;; esac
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

setup() {
  say "Docker and the GPU"
  docker_ok
  ok "Docker is running"
  check_wsl_memory

  say "SGLang image ($IMAGE, about 30 GB, once)"
  docker pull "$IMAGE"
  docker network inspect "$NET" >/dev/null 2>&1 || docker network create "$NET" >/dev/null
  docker volume create "$HF_VOL" >/dev/null
  docker volume create "$CACHE_VOL" >/dev/null
  docker run --rm -v "$CACHE_VOL":/cache alpine:3 mkdir -p /cache/ple
  in_image "$IMAGE" nvidia-smi --query-gpu=name,memory.total,driver_version --format=csv,noheader \
    || die "Docker can't see the GPU. Update the NVIDIA driver and Docker Desktop, then try again."
  ok "the container sees the GPU"

  say "How much RAM can be pinned (sets the expert budget)"
  local pinned
  local cap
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
  local host_gb=$(( pinned * 85 / 100 ))
  [ "$host_gb" -ge 8 ] || die "only ${pinned} GB could be pinned. Close other programs and try again."
  echo "$host_gb" > "$RESULTS/host_gb"
  ok "${pinned} GB can be pinned; the experts get ${host_gb} GB"
  if [ "$host_gb" -lt 42 ]; then
    warn "the 80B model's experts need 41 GB to run fully from RAM; the rest will come from the NVMe"
  fi

  say "Ollama, for the comparison"
  if docker run --rm curlimages/curl:latest -fsS \
      "$OLLAMA_URL_IN_DOCKER/api/tags" > "$RESULTS/.ollama-tags.json" 2>/dev/null; then
    if grep -q "\"$OLLAMA_MODEL\"" "$RESULTS/.ollama-tags.json"; then ok "Ollama has $OLLAMA_MODEL"
    else warn "Ollama is up but doesn't list $OLLAMA_MODEL; set OLLAMA_MODEL=<name> to compare another"; fi
  else
    warn "can't reach Ollama from Docker at $OLLAMA_URL_IN_DOCKER. Start Ollama before the test."
  fi

  say "Downloading the models (resumes if cut off)"
  for m in $MODELS; do
    if downloaded "$m"; then ok "$m already downloaded"; continue; fi
    local need free
    need=$(( $(model_gb "$m") + $(model_cache_gb "$m") + 10 ))
    free=$(free_gb)
    if [ "$free" -lt "$need" ]; then
      warn "skipping $m: it needs about ${need} GB free in Docker's disk and ${free} GB is free."
      warn "To make room, Docker Desktop > Settings > Resources > Advanced > Disk image location"
      warn "can move Docker's disk to a bigger NVMe drive (D:). Then run setup again."
      continue
    fi
    echo "   $m: $(model_repo "$m") (about $(model_gb "$m") GB)"
    in_image -e HF_HUB_ENABLE_HF_TRANSFER=1 "$IMAGE" bash -c \
      "command -v hf >/dev/null && hf download '$(model_repo "$m")' || huggingface-cli download '$(model_repo "$m")'" \
      >/dev/null || die "the $m download stopped; run setup again to resume it."
    touch "$RESULTS/.downloaded-$m"
    ok "$m downloaded"
  done

  say "Setup done"
  status
  echo
  echo "   Next: ./sglang-test.sh test   (takes 1 to 3 hours; leave the PC alone)"
}

# ---------------------------------------------------------------- serving
stop_server() { docker rm -f "$SERVER" >/dev/null 2>&1 || true; }

start_server() { # $1 = model key; waits until it answers
  local m="$1" host_gb flags
  downloaded "$m" || die "$m isn't downloaded yet; run ./sglang-test.sh setup first."
  host_gb=$(cat "$RESULTS/host_gb" 2>/dev/null || echo 36)
  flags=$(model_flags "$host_gb" "$m")
  stop_server
  say "Starting $m with paged experts (the first start builds the expert cache: can take 10-60 min)"
  # shellcheck disable=SC2086
  docker run -d --name "$SERVER" --gpus all --ipc=host --ulimit memlock=-1 --shm-size 16g \
    --network "$NET" -p "127.0.0.1:$PORT:30000" \
    -v "$HF_VOL":/root/.cache/huggingface -v "$CACHE_VOL":/cache \
    -e SGLANG_CACHE_DIR=/cache -e HF_HUB_OFFLINE=1 \
    -e PYTORCH_CUDA_ALLOC_CONF=expandable_segments:True \
    "$IMAGE" python3 -m sglang.launch_server --model-path "$(model_repo "$m")" \
      --served-model-name "$(model_name "$m")" --host 0.0.0.0 --port 30000 $flags >/dev/null
  local waited=0
  until docker exec "$SERVER" python3 -c "import urllib.request as u; u.urlopen('http://localhost:30000/health', timeout=5)" >/dev/null 2>&1; do
    if ! docker ps -q -f name="^${SERVER}$" | grep -q .; then
      docker logs --tail 40 "$SERVER" > "$RESULTS/$m-server-error.log" 2>&1 || true
      tail -n 15 "$RESULTS/$m-server-error.log"
      return 1
    fi
    sleep 15; waited=$((waited + 15))
    [ $((waited % 300)) -eq 0 ] && echo "   still starting ($((waited / 60)) min)..."
    [ "$waited" -ge 5400 ] && { warn "no answer after 90 min"; return 1; }
  done
  docker logs "$SERVER" 2>&1 | grep -iE "resident|paged" | tail -n 3 > "$RESULTS/$m-resident.txt" || true
  ok "$m is up at http://localhost:$PORT/v1 as '$(model_name "$m")'"
  sed 's/^/   /' "$RESULTS/$m-resident.txt"
}

serve() {
  docker_ok
  [ -n "${1:-}" ] || die "say which model: ./sglang-test.sh serve next80 (or flash)"
  unload_ollama
  start_server "$1" || die "it didn't start; see results/$1-server-error.log"
  echo
  echo "   For Forge, add this backend to forge.toml (Settings > Backends) and restart Forge:"
  echo "     [[backends]]"
  echo "     name = \"sglang\""
  echo "     kind = \"openai\""
  echo "     url = \"http://localhost:$PORT/v1\""
  echo "     vram_gb = 32"
  echo "   Then pick model '$(model_name "$1")' on a task. Stop it with: ./sglang-test.sh stop"
}

unload_ollama() {
  docker run --rm curlimages/curl:latest -fsS \
    "$OLLAMA_URL_IN_DOCKER/api/ps" 2>/dev/null \
    | grep -o '"name":"[^"]*"' | cut -d'"' -f4 | while read -r name; do
      docker run --rm curlimages/curl:latest -fsS \
        "$OLLAMA_URL_IN_DOCKER/api/generate" -d "{\"model\":\"$name\",\"keep_alive\":0}" >/dev/null 2>&1 || true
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
  ls "$RESULTS"/.downloaded-* >/dev/null 2>&1 || die "nothing is downloaded yet; run setup first."

  say "1/3 Ollama: $OLLAMA_MODEL"
  bench "ollama-${OLLAMA_MODEL//[:\/]/-}" ollama "$OLLAMA_URL_IN_DOCKER" "$OLLAMA_MODEL" \
    "Ollama, fully on the GPU" \
    || warn "the Ollama run failed; is Ollama running with $OLLAMA_MODEL?"
  unload_ollama

  local used
  used=$(in_image "$IMAGE" nvidia-smi --query-gpu=memory.used --format=csv,noheader,nounits | head -1)
  [ "${used:-0}" -lt 3000 ] || warn "${used} MB of VRAM is still in use by something else; results may suffer"

  local step=2
  for m in $MODELS; do
    downloaded "$m" || { warn "$m not downloaded; skipped"; continue; }
    say "$step/3 Paged experts: $m"
    if start_server "$m"; then
      local k; k=$(tr '\n' ' ' < "$RESULTS/$m-resident.txt" | cut -c1-160)
      bench "sglang-$m" openai "http://$SERVER:30000/v1" "$(model_name "$m")" \
        "SGLang paged experts. $k" || warn "the $m bench stopped early"
    else
      warn "$m didn't start; see results/$m-server-error.log"
    fi
    stop_server
    step=$((step + 1))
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
  for m in next80 flash; do
    if downloaded "$m"; then echo "   $m: downloaded ($(model_repo "$m"))"; else echo "   $m: not downloaded"; fi
  done
  [ -f "$RESULTS/host_gb" ] && echo "   pinned RAM budget for experts: $(cat "$RESULTS/host_gb") GB"
  docker ps -q -f name="^${SERVER}$" | grep -q . && echo "   a paged model is running on port $PORT" || true
  echo "   free in Docker's disk: $(free_gb) GB"
}

clean() {
  read -r -p "Remove the downloaded models, the expert cache and the SGLang image? [y/N] " yn
  case "$yn" in [yY]*) ;; *) return ;; esac
  stop_server
  docker volume rm "$HF_VOL" "$CACHE_VOL" >/dev/null 2>&1 || true
  docker network rm "$NET" >/dev/null 2>&1 || true
  docker image rm "$IMAGE" >/dev/null 2>&1 || true
  rm -f "$RESULTS"/.downloaded-* "$RESULTS/host_gb"
  ok "removed. Results in $RESULTS were kept."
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
  *) sed -n '2,20p' "$0" | sed 's/^# \{0,1\}//' ;;
esac
