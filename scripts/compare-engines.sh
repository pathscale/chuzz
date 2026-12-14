#!/usr/bin/env bash
# Launch the built Chuzz comparison tabs and the independent platform webview.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
bin="${CHUZZ_COMPARE_BIN_DIR:-${CARGO_TARGET_DIR:-$root/target}/debug}"
url="${1:-chuzz:compare}"
case "$url" in
    http://*|https://*|chuzz:compare) ;;
    *) echo "Expected an HTTP(S) URL or chuzz:compare" >&2; exit 2 ;;
esac
if (( $# > 1 )); then
    echo "usage: scripts/compare-engines.sh [URL]" >&2
    exit 2
fi
for program in chuzz-system chuzz-gui; do
    if [[ ! -x "$bin/$program" ]]; then
        echo "Missing $bin/$program. See README.md, Compare page engines." >&2
        exit 1
    fi
done
"$bin/chuzz-system" "$url" &
reference=$!
"$bin/chuzz-gui" --compare-engines "$url"
wait "$reference"
