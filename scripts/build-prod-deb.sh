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
                exec "$HOME/.cargo/bin/cargo" run --locked --quiet -p cortex-xtask -- build-deb --local-release "$@" ;;
        esac
    done
    if [ -L .workspace-build ] || [ -L .workspace-build/local-prod ]; then
        printf '%s\n' 'Build output must not be a symlink.' >&2
        exit 1
    fi
    mkdir -p .workspace-build/local-prod
    reserve_package_space
    mkdir -p -- "$build_output"
    build=$(xtask new-build-dir "$build_output")
    xtask build-deb --local-release --output-root "$build_output" --resume "$build" "$@"
    publish_package prod
}
main "$@"
