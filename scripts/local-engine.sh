#!/usr/bin/env bash
# Run a cargo command against the engine working checkouts instead of the pins.
#
#     scripts/local-engine.sh check -p chuzz
#     scripts/local-engine.sh run -p chuzz --bin chuzz-gui -- example.com
#
# Cargo arguments are passed through, with an internal config and temporary
# manifest path added by the wrapper. Set CHUZZ_LOCAL_ENGINE_CONFIG to use
# another Cargo config instead of the checkout's .cargo/local-engine.toml.
#
# This is opt-in on purpose, and the reason is written in this repository's
# history. The engine used to be a `path = "../ps-blitz/..."` dependency, which
# meant every build was already redirected and no ordinary build ever fetched
# the revision a release would use. The revision lived somewhere else entirely,
# in a `BLITZ_REF` env var in release.yml, and it sat 44 commits behind before
# anyone noticed — because the only thing that resolves it is the release job,
# and by then it had been broken for days.
#
# Now the default exercises the pins in Cargo.toml and this is reached for only
# while engine work is in flight.
#
# Ported from AgencyZero's scripts/local-renderer.sh, which solved the same
# problem for the same reason.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
config="${CHUZZ_LOCAL_ENGINE_CONFIG:-$root/.cargo/local-engine.toml}"
workspace_manifest="$root/Cargo.toml"
app_manifest="$root/apps/chuzz/Cargo.toml"
# Keep outputs usable after the disposable manifests are removed. Respect a
# caller's explicit target directory when one is already set.
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/target}"
# A caller can supply a command runner for resource and concurrency policy.
# It must forward every supplied argument to Cargo with the same boundaries
# and order, including the generated --manifest-path and --config, wait for
# Cargo to finish, and propagate Cargo's status. It must not substitute a
# checkout manifest or separately run Cargo against the checkout.
run_cargo() {
    if [[ -n "${CHUZZ_CARGO_RUNNER:-}" ]]; then
        "$CHUZZ_CARGO_RUNNER" "$@"
    else
        cargo "$@"
    fi
}

if [[ ! -f "$config" ]]; then
    cat >&2 <<MSG
$config does not exist.

It is deliberately untracked: it names paths that exist on one machine, and
committing them fails every build everywhere else. Create it with a [patch]
table per git source, pointing at your checkouts. For Ekojit, point the patches
at crates/ekojit and crates/blitz-script-ekojit inside your Ekojit checkout.

[patch.crates-io]
ps-blitz-dom = { path = "../ps-blitz/packages/blitz-dom" }
ps-blitz-html = { path = "../ps-blitz/packages/blitz-html" }
ps-blitz-net = { path = "../ps-blitz/packages/blitz-net" }
ps-blitz-paint = { path = "../ps-blitz/packages/blitz-paint" }
ps-blitz-script = { path = "../ps-blitz/packages/blitz-script" }
ps-blitz-traits = { path = "../ps-blitz/packages/blitz-traits" }

ps-dioxus-native = { path = "../ps-blitz/packages/dioxus-native" }
izumo = { path = "../izumo/crates/izumo" }

Patch only what you are actually working on. Every entry you add is a crate
whose pin stops being tested.
MSG
    exit 1
fi

# Only this disposable workspace knows about the private engine. The public
# Cargo graph must resolve without a private registry, even with all features.
overlay="$(mktemp -d "${TMPDIR:-/tmp}/chuzz-local-engine.XXXXXX")"
cleanup() {
    rm -rf "$overlay"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
root_snapshot="$overlay/source-Cargo.toml"
app_snapshot="$overlay/source-chuzz-Cargo.toml"
cp "$workspace_manifest" "$root_snapshot"
cp "$app_manifest" "$app_snapshot"
overlay_root="$overlay/Cargo.toml"
overlay_app="$overlay/apps/chuzz/Cargo.toml"

# Recreate the workspace layout with copied manifests and symlinked package
# contents. Cargo therefore reads the injected declarations from temporary
# manifests while Rust sources and other package files remain the real ones.
# The members are the workspace's own list, so a new crate needs no edit here.
read -r -a members <<< "$(sed -n 's/^members = \[\(.*\)\]$/\1/p' "$workspace_manifest" | tr -d '",')"
if (( ${#members[@]} == 0 )); then
    echo "local-engine: cannot read the workspace members from $workspace_manifest" >&2
    exit 1
fi
for member in "${members[@]}"; do
    mkdir -p "$overlay/$member"
    find "$root/$member" -mindepth 1 -maxdepth 1 ! -name Cargo.toml \
        -exec ln -s {} "$overlay/$member/" \;
    [[ "$member" == apps/chuzz ]] || cp "$root/$member/Cargo.toml" "$overlay/$member/Cargo.toml"
done

ekojit_dir="${CHUZZ_EKOJIT_DIR:-$root/../ekojit}"
if [[ ! -d "$ekojit_dir/crates/ekojit" || ! -d "$ekojit_dir/crates/blitz-script-ekojit" ]]; then
    printf 'No Ekojit checkout at %s; set CHUZZ_EKOJIT_DIR.\n' "$ekojit_dir" >&2
    exit 1
fi
ekojit_dir="$(cd "$ekojit_dir" && pwd)"
cp "$root_snapshot" "$overlay_root"
awk -v dir="$ekojit_dir" '
    /^\[features\]/ {
        print
        print "ekojit = [\"dep:blitz-script-ekojit\", \"dep:ekojit\"]"
        found++
        next
    }
    /^javascript = \[/ {
        print
        print "  \"ekojit\","
        found++
        next
    }
    /^\[dependencies\]/ {
        print
        print "blitz-script-ekojit = { package = \"ps-blitz-script-ekojit\", path = \"" dir "/crates/blitz-script-ekojit\", optional = true }"
        print "ekojit = { path = \"" dir "/crates/ekojit\", optional = true }"
        found++
        next
    }
    { print }
    END { if (found != 3) exit 42 }
' "$app_snapshot" > "$overlay_app" || {
    printf 'Could not create the local Ekojit workspace manifest overlay.\n' >&2
    exit 1
}
extra_configs=()
taffy_dir="${CHUZZ_TAFFY_DIR:-$root/../ps-taffy}"
if [[ -f "$taffy_dir/Cargo.toml" ]]; then
    taffy_dir="$(cd "$taffy_dir" && pwd)"
    extra_configs+=(--config "patch.crates-io.ps-taffy.path=\"$taffy_dir\"")
fi

# Cargo uses the generated manifest and writes its lockfile into the overlay
# unless the selected config redirects it with resolver.lockfile-path.
command="$1"
shift
if [ "$command" = fmt ]; then
    run_cargo --config "$config" "${extra_configs[@]}" "$command" --manifest-path "$overlay/Cargo.toml" "$@"
else
    run_cargo "$command" --config "$config" "${extra_configs[@]}" --manifest-path "$overlay/Cargo.toml" "$@"
fi
