#!/bin/sh
# Build (if needed) and run the Rust cortex-xtask tool: generators, package stamp, pins check, bounded no-paid suite (test-fast) and the build driver.
# Usage: scripts/cortex-xtask.sh <command> [args...]
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd -P)
. "$root/scripts/build-storage.sh"
umask 022
command -v cargo >/dev/null 2>&1 || PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
"$HOME/.cargo/bin/cargo" build --locked --offline --quiet --manifest-path "$root/Cargo.toml" -p cortex-xtask
if [ "${1:-}" = build-deb ] && [ -n "$build_storage_mount" ]; then
    case " $* " in *" --output-root "*) ;; *) set -- "$@" --output-root "$build_output" ;; esac
    reserve_package_space
fi
exec "${CARGO_TARGET_DIR:-$root/target}/debug/cortex-xtask" "$@"
