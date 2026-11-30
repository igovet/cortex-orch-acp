#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd -P)
cd "$root"
umask 022
. "$root/scripts/build-storage.sh"
# The build driver is the Rust cortex-xtask tool; no scripting runtime is involved.
xtask() { "$HOME/.cargo/bin/cargo" run --locked --quiet -p cortex-xtask -- "$@"; }

# The wrapper owns channel selection and a fresh, invocation-specific output.
main() {
    for arg do
        case "$arg" in
            --release|--release=*|--local-release|--local-release=*|--ci-dev|--ci-dev=*|--output-root|--output-root=*|--resume|--resume=*)
                printf '%s\n' 'Channel and --resume options are reserved by this wrapper.' >&2
                exit 2 ;;
            -h|--help)
                exec "$HOME/.cargo/bin/cargo" run --locked --quiet -p cortex-xtask -- build-deb "$@" ;;
        esac
    done
    if [ -L .workspace-build ] || [ -L .workspace-build/local-dev ]; then
        printf '%s\n' 'Build output must not be a symlink.' >&2
        exit 1
    fi
    mkdir -p .workspace-build/local-dev
    # Share the directory lock with Dev qualification cleanup. A directory FD does
    # not create or follow a separately replaceable lock-file path.
    exec 9< .workspace-build/local-dev
    flock -x 9
    # build-deb keeps the newest Dev builds after success; this wrapper already holds
    # the local-dev lock, so their local-dev copies are not in use by a qualification.
    export CORTEX_BUILD_LOCAL_DEV_LOCK_HELD=1
    reserve_package_space
    mkdir -p -- "$build_output"
    build=$(xtask new-build-dir "$build_output")
    printf 'Dev build directory: %s\n' "$build" >&2
    xtask build-deb --output-root "$build_output" --resume "$build" "$@"
    publish_package dev
}
main "$@"
