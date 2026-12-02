#!/usr/bin/env bash
# Run a command with the configured compiler cache and private temporary files.
set -Eeuo pipefail
umask 022
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd -P)
caller_tmp=${TMPDIR:-/tmp}
. "$root/scripts/build-storage.sh"
isolated=no
if [[ ${1:-} == --worktree ]]; then isolated=yes; shift; fi
[[ $# -gt 0 ]] || { echo 'Usage: with-build-storage.sh [--worktree] COMMAND [ARG ...]' >&2; exit 2; }
if [[ -z $build_storage_mount ]]; then
    [[ $isolated == no ]] || { echo 'Configure cortex.buildMount for temporary worktrees.' >&2; exit 1; }
    exec "$@"
fi
runs="$build_base/$key/runs"
evidence="$build_base/$key/evidence"
(umask 077; mkdir -p "$runs" "$evidence")

# An inherited lock protects foreground work and surviving descendants. A client
# can die while Docker still owns its bind mount, so check the daemon separately.
retire() (
    local path=$1 mounts engine ids sources source held
    [[ -d $path && ! -L $path && -f $path/managed-v1 ]] || return 0
    exec 7< "$path" || return 0
    flock -n -x 7 || return 0
    mounts=$(findmnt -rn -o TARGET) || return 1
    while IFS= read -r held; do
        [[ $held != "$path" && $held != "$path/"* ]] || return 0
    done <<< "$mounts"
    for engine in docker podman; do
        command -v "$engine" >/dev/null || continue
        ids=$("$engine" ps -q --no-trunc) || return 1
        [[ -n $ids ]] || continue
        sources=$("$engine" inspect --format '{{range .Mounts}}{{println .Source}}{{end}}' $ids) || return 1
        while IFS= read -r source; do
            [[ -z $source || $source != "$path" && $source != "$path/"* && $path != "$source/"* ]] || return 0
        done <<< "$sources"
    done
    if [[ -d $path/work ]]; then
        [[ $(git -C "$path/work" rev-parse --path-format=absolute --git-common-dir) == "$common" ]] || return 1
        # The shared package store retains completed archives and manifests.
        # Preserve qualification evidence and partial evidence from interrupted runs.
        if [[ -d $path/work/.workspace-build ]]; then
            mv -- "$path/work/.workspace-build" "$evidence/${path##*/}/checkout-builds" || return 1
        fi
        git -C "$root" worktree remove "$path/work" || return 1
    fi
    local bytes
    bytes=$(du -s -B1 -- "$path" | cut -f1) || return 1
    rm -rf --one-file-system -- "$path/tmp" || return 1
    rm -f -- "$path/managed-v1"
    rmdir -- "$path" || return 1
    echo "retired scratch: $path ($bytes allocated bytes before removal)" >&2
)
exec 6< "$runs"; flock -x 6
for old in "$runs"/run.????????; do
    [[ -d $old ]] || continue
    retire "$old" || echo "retained scratch for inspection: $old" >&2
done
# Count ongoing managed runs against the admission reserve under the catalogue lock.
active=$(find "$runs" -mindepth 1 -maxdepth 1 -type d -name 'run.????????' | wc -l)
reserve=${CORTEX_BUILD_MIN_BYTES:-21474836480}
[[ $reserve =~ ^[0-9]{1,14}$ ]] || { echo 'Invalid build reserve.' >&2; exit 1; }
available=$(df -B1 --output=avail -- "$runs" | awk 'NR==2 {print $1}')
(( available >= 10#$reserve * (active + 1) )) || { echo "Insufficient build space at $runs" >&2; exit 1; }
run=$(mktemp -d "$runs/run.XXXXXXXX")
exec 8< "$run"; flock -x 8
export CORTEX_BUILD_EVIDENCE="$evidence/${run##*/}"
mkdir -m 700 -- "$CORTEX_BUILD_EVIDENCE" "$run/tmp"
printf '%s\n' "$$" > "$run/managed-v1"
exec 6<&-
test_tmp=
cleanup() {
    local rc=$?
    if [[ -n $test_tmp ]]; then
        rm -rf --one-file-system -- "$test_tmp" || echo "retained test scratch: $test_tmp" >&2
    fi
    cd "$root"
    exec 8<&-
    retire "$run" || echo "retained scratch: $run" >&2
    exit "$rc"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
export TMPDIR="$run/tmp"
if [[ $isolated == yes ]]; then
    git -C "$root" worktree add --quiet --detach "$run/work" HEAD
    cd "$run/work"
elif [[ ${1##*/} == cargo && ${2:-} == test ]]; then
    # Share compiler artifacts, not the fsync-heavy fixture databases. Keep
    # direct Cargo tests in private scratch under the caller's temporary root.
    test_tmp=$(mktemp -d -- "${caller_tmp%/}/ct.XXXXXXXX")
    export TMPDIR="$test_tmp"
fi
echo "Build evidence: $CORTEX_BUILD_EVIDENCE" >&2
"$@"
