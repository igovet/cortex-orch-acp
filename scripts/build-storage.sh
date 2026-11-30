# Sourced by local build launchers before starting Cargo or copying sources.
# A local Git setting is shared by the linked worktrees of this repository.
build_storage_mount=${CORTEX_BUILD_MOUNT:-$(git -C "$root" config --local --get cortex.buildMount 2>/dev/null || :)}
build_output="$root/.workspace-build"
if [ -n "$build_storage_mount" ]; then
    if ! mountpoint -q -- "$build_storage_mount" ||
       [ "$(realpath -e -- "$build_storage_mount")" != "$build_storage_mount" ]; then
        echo "Expected build filesystem is not mounted at $build_storage_mount" >&2
        exit 1
    fi
    common=$(git -C "$root" rev-parse --path-format=absolute --git-common-dir)
    key=$(printf '%s' "$common" | sha256sum | cut -d' ' -f1)
    build_base="$build_storage_mount/cortex-builds-$(id -u)"
    (umask 077; mkdir -p -- "$build_base")
    if [ "$(realpath -e -- "$build_base")" != "$build_base" ] ||
       [ "$(stat -c '%u:%a' -- "$build_base")" != "$(id -u):700" ]; then
        echo "Unsafe build storage at $build_base" >&2
        exit 1
    fi
    build_output="$build_base/$key/packages"
    build_tmp="$build_base/tmp"
    (umask 077; mkdir -p -- "$build_tmp")
    export TMPDIR="$build_tmp"
    export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$build_base/$key/target}"
    (umask 077; mkdir -p -- "$build_output")
fi

reserve_package_space() {
    [ -n "$build_storage_mount" ] || return 0
    # Hold the common lock through packaging and handoff, including across worktrees.
    exec 8< "$build_output"
    flock -x 8
    available=$(df -B1 --output=avail -- "$build_output" | awk 'NR==2 {print $1}')
    required=${CORTEX_BUILD_MIN_BYTES:-21474836480}
    case "$required" in ''|*[!0-9]*) echo "Invalid build reserve: $required" >&2; exit 1 ;; esac
    if ! [ "$available" -ge "$required" ]; then
        echo "Build requires $required available bytes on $build_storage_mount; found $available" >&2
        exit 1
    fi
}

publish_package() {
    channel_copy=$1
    if [ "$build_output" != "$root/.workspace-build" ]; then
        original="$root/.workspace-build/$build"
        mkdir -m 700 -- "$original"
        mkdir -- "$original/artifacts"
        cp -- "$build_output/$build/manifest.json" "$original/"
        for artifact in "$build_output/$build/artifacts/"*; do
            ln -- "$artifact" "$original/artifacts/" 2>/dev/null || cp -- "$artifact" "$original/artifacts/"
        done
        (cd "$original/artifacts"; jq -r '.artifacts[] | "\(.sha256)  \(.file)"' ../manifest.json | sha256sum --check --strict >&2)
    fi
    set -- "$root/.workspace-build/$build/artifacts/"*.deb
    if [ ! -f "$1" ]; then
        printf '%s\n' 'Builder produced no Debian archive.' >&2
        exit 1
    fi
    dest="$root/.workspace-build/local-$channel_copy/$build"
    mkdir "$dest"
    cp "$root/.workspace-build/$build/manifest.json" "$dest/"
    for archive do
        ln "$archive" "$dest/" || cp "$archive" "$dest/"
        printf '%s/%s\n' "$dest" "${archive##*/}"
    done
    if [ "$build_output" != "$root/.workspace-build" ]; then
        # The retained checkout copies follow the same per-channel policy.
        xtask clean-builds >&2
    fi
}
