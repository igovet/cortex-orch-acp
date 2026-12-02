#!/usr/bin/env bash
# Foreground, disposable checkout web loop. Ctrl-C (or driver exit) tears it down.
set -Eeuo pipefail
umask 022
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd -P)
cd "$root"
. "$root/scripts/build-storage.sh"
case ${1:-} in
  run) shift ;;
  *) echo "Usage: bash scripts/web-dev.sh run [--seed] [-- DRIVER [ARG ...]]" >&2; exit 2 ;;
esac
seed=0
if [[ ${1:-} == --seed ]]; then seed=1; shift; fi
if (($#)); then [[ $1 == -- ]] || { echo "Expected -- before driver" >&2; exit 2; }; shift; (($#)) || exit 2; fi
# Use the same bounded shared Cargo cache as other checkout builds.
CORTEX_WORKSPACE_CHANNEL=dev CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-2} timeout --kill-after=5 600 \
  "$root/scripts/with-build-storage.sh" "$HOME/.cargo/bin/cargo" build --locked --offline -p workspace-service --bin workspace-service
service="${CARGO_TARGET_DIR:-$root/target}/debug/workspace-service"
[[ -x $service ]] || { echo "Service binary not found: $service" >&2; exit 1; }
scratch=$(mktemp -d "/tmp/cortex-web-dev.XXXXXXXX")
chmod 700 "$scratch"
service_pid= web_pid=
cleanup() {
  local rc=$?
  trap - EXIT HUP INT TERM
  [[ -z $web_pid ]] || kill -- "-$web_pid" 2>/dev/null || :
  [[ -z $service_pid ]] || kill -- "-$service_pid" 2>/dev/null || :
  for ((i=0;i<50;i++)); do
    { [[ -z $web_pid ]] || ! kill -0 -- "-$web_pid" 2>/dev/null; } &&
    { [[ -z $service_pid ]] || ! kill -0 -- "-$service_pid" 2>/dev/null; } && break
    sleep .1
  done
  [[ -z $web_pid ]] || kill -KILL -- "-$web_pid" 2>/dev/null || :
  [[ -z $service_pid ]] || kill -KILL -- "-$service_pid" 2>/dev/null || :
  [[ -z $web_pid ]] || wait "$web_pid" 2>/dev/null || :
  [[ -z $service_pid ]] || wait "$service_pid" 2>/dev/null || :
  rm -rf --one-file-system -- "$scratch"
  exit "$rc"
}
trap cleanup EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM
mkdir -m 700 "$scratch"/{home,run,config,state,cache,data,projects}
mkdir -m 700 "$scratch/projects/example"
env HOME="$scratch/home" GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null git -C "$scratch/projects/example" init -q --template=
export HOME="$scratch/home" XDG_RUNTIME_DIR="$scratch/run" XDG_CONFIG_HOME="$scratch/config" XDG_STATE_HOME="$scratch/state" XDG_CACHE_HOME="$scratch/cache" XDG_DATA_HOME="$scratch/data"
export WEBDEV_SCRATCH="$scratch" WEBDEV_SOCKET="$scratch/run/cortex-workspace-dev/service.sock" TMPDIR="$scratch"
unset CORTEX_ROUTING CORTEX_WORKSPACE_DEV_EXTRACTED_PREFIX DBUS_SESSION_BUS_ADDRESS
start_service() {
  setsid env -i HOME="$HOME" PATH="$PATH" TMPDIR="$TMPDIR" LANG="${LANG:-C.UTF-8}" XDG_RUNTIME_DIR="$XDG_RUNTIME_DIR" XDG_CONFIG_HOME="$XDG_CONFIG_HOME" XDG_STATE_HOME="$XDG_STATE_HOME" XDG_CACHE_HOME="$XDG_CACHE_HOME" XDG_DATA_HOME="$XDG_DATA_HOME" CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}" "$service" "$scratch/projects" "$root" >"$scratch/service.out" 2>"$scratch/service.err" &
  service_pid=$!
  for ((i=0;i<600;i++)); do
    [[ -S $WEBDEV_SOCKET ]] && break
    kill -0 "$service_pid" 2>/dev/null || { echo 'Service exited during startup' >&2; cat "$scratch/service.err" >&2; exit 1; }
    sleep .1
  done
  [[ -S $WEBDEV_SOCKET ]] || { echo 'Service socket did not become ready' >&2; exit 1; }
}
start_service
if ((seed)); then
  node "$root/scripts/web-dev-seed.mjs" register
  kill -- "-$service_pid"
  wait "$service_pid" || :
  service_pid=
  rm -f -- "$WEBDEV_SOCKET"
  node "$root/scripts/web-dev-seed.mjs" store
  start_service
fi
setsid env -i HOME="$HOME" PATH="$PATH" TMPDIR="$TMPDIR" WEBDEV_SCRATCH="$WEBDEV_SCRATCH" WEBDEV_SOCKET="$WEBDEV_SOCKET" node "$root/scripts/web-dev-server.mjs" >"$scratch/web.out" 2>"$scratch/web.err" &
web_pid=$!
for ((i=0;i<300;i++)); do
  [[ -s $scratch/url ]] && break
  kill -0 "$web_pid" 2>/dev/null || { echo 'Web server exited during startup' >&2; cat "$scratch/web.err" >&2; exit 1; }
  sleep .1
done
[[ -s $scratch/url ]] || { echo 'Web server did not become ready' >&2; exit 1; }
echo "Private run: $scratch"
echo "Open the URL stored in $scratch/url; the fragment is a private capability. Stop with Ctrl-C."
if (($#)); then env -i HOME="$HOME" PATH="$PATH" TMPDIR="$TMPDIR" WEBDEV_SCRATCH="$WEBDEV_SCRATCH" WEBDEV_SOCKET="$WEBDEV_SOCKET" "$@"; else wait "$web_pid"; fi
