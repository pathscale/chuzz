#!/bin/bash
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
app=${1:-"/Applications/Chuzz.app"}
qa_bin=${PS_QA_BIN:-$(command -v ps-qa || true)}

if [[ ! -x "$app/Contents/MacOS/chuzz-gui" ]]; then
  printf 'Chuzz executable is missing: %s\n' "$app/Contents/MacOS/chuzz-gui" >&2
  exit 1
fi
if [[ -z "$qa_bin" || ! -x "$qa_bin" ]]; then
  printf 'ps-qa is missing; install ps-qa or set PS_QA_BIN\n' >&2
  exit 1
fi

private_tmp=$(mktemp -d /tmp/chuzz-liveqa-XXXXXX)
qa_home=$(mktemp -d /tmp/chuzz-livehome-XXXXXX)
chmod 700 "$private_tmp" "$qa_home"
mkdir -p "$qa_home/Library/Application Support/ai.chuzz.browser"
printf '%s\n' '{"inspection":true,"profiling":false}' \
  > "$qa_home/Library/Application Support/ai.chuzz.browser/diagnostics.json"

app_pid=""
cleanup() {
  local status=$?
  trap - EXIT INT TERM
  if [[ -n "$app_pid" ]] && kill -0 "$app_pid" 2>/dev/null; then
    kill -TERM "$app_pid" 2>/dev/null || true
    sleep 0.3
    kill -KILL "$app_pid" 2>/dev/null || true
    wait "$app_pid" 2>/dev/null || true
  fi
  rm -rf "$private_tmp" "$qa_home"
  exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

TMPDIR="$private_tmp"
CHUZZ_CACHE_DIR="$private_tmp"
export TMPDIR CHUZZ_CACHE_DIR

HOME="$qa_home" "$app/Contents/MacOS/chuzz-gui" about:blank > "$private_tmp/chuzz.log" 2>&1 &
app_pid=$!

descriptor=""
descriptor_dir="$private_tmp/tmp/tauri-blitz-agent"
for _ in {1..200}; do
  candidate=$(find "$descriptor_dir" -maxdepth 1 -name "$app_pid-*.json" -print -quit 2>/dev/null || true)
  if [[ -n "$candidate" ]]; then
    descriptor=$candidate
    break
  fi
  kill -0 "$app_pid" 2>/dev/null || {
    printf 'Chuzz exited before publishing its control descriptor\n' >&2
    cat "$private_tmp/chuzz.log" >&2 || true
    exit 1
  }
  sleep 0.1
done
if [[ -z "$descriptor" ]]; then
  printf 'Chuzz published no control descriptor within 20s\n' >&2
  exit 1
fi

ready=0
for _ in {1..100}; do
  if "$qa_bin" --descriptor "$descriptor" find 'Search or enter address' --painted --count 2>/dev/null | grep -q 'matched: 1'; then
    ready=1
    break
  fi
  sleep 0.1
done
if (( ready != 1 )); then
  printf 'Chuzz did not become ready within 10s\n' >&2
  exit 1
fi

"$qa_bin" --descriptor "$descriptor" --app "$root/ps-qa.ron" qa \
  --checks "$root/tests/ps-qa-live" --require-paint-events
