#!/bin/bash
# Mount / unmount / inspect the test mounts.
#   scripts/mount.sh up A        mount method A
#   scripts/mount.sh down all    unmount everything
#   scripts/mount.sh status      show state of every method
# EXTRA_FLAGS="--vfs-cache-max-age 2m" scripts/mount.sh up A   # per-test flag overrides (later flags win)
# Override the remote (e.g. a local smoke-test remote): REMOTE=/some/dir scripts/mount.sh up A
set -u
source "$(dirname "$0")/env.sh"
mkdir -p "$LOG_DIR" "$RUN_DIR"

pidfile()   { echo "$RUN_DIR/$1.pid"; }
is_mounted(){ mount | grep -q " on $(method_dir "$1") "; }

up() {
  local m="$1" dir; dir="$(method_dir "$m")"
  if is_mounted "$m"; then
    local opid; opid="$(cat "$(pidfile "$m")" 2>/dev/null)"
    if [ -n "$opid" ] && kill -0 "$opid" 2>/dev/null; then echo "$m already mounted at $dir"; return 0; fi
    # Stale mount: rclone died (crash/kill) but the mount entry remains. Its dirty files are safe in the
    # cache and will upload once a fresh rclone starts — so clean the dead mount and start fresh.
    echo "$m: stale mount (rclone not running) — force-unmounting and restarting"
    diskutil unmount force "$dir" >/dev/null 2>&1 || umount -f "$dir" 2>/dev/null
    sleep 1
    is_mounted "$m" && { echo "could not clear stale mount $dir"; return 1; }
    rm -f "$(pidfile "$m")"
  fi
  [ -x "$RCLONE" ] || { echo "missing $RCLONE"; return 1; }
  assert_fence || return 1
  mkdir -p "$dir" "$CACHE_DIR/$m"
  vfs_args "$m"
  # ORPHAN GUARD: anything inside an UNMOUNTED mount point was written while the mount was dead → it is on the
  # Mac only and would be hidden by the next mount. Never mount over it; the user must rescue it first.
  if [ -n "$(ls -A "$dir" 2>/dev/null)" ]; then
    echo "REFUSING to mount $m: files exist in the unmounted folder $dir (written while the mount was down)."
    echo "Rescue them first (copy into the mount after it is up), then empty the folder."; return 1
  fi
  chmod 555 "$dir"   # lock: while unmounted, writes into the folder fail instead of silently landing on the Mac
  # NETCUT=1 → route this rclone through a local proxy on NETCUT_PORT (private safety tests: simulated connection drops)
  if [ "${NETCUT:-0}" = 1 ]; then export HTTPS_PROXY="http://127.0.0.1:${NETCUT_PORT:-18080}"; echo "($m via netcut proxy)"; fi
  local vol="GDrive-$(method_name "$m")"
  # shellcheck disable=SC2046
  case "$m" in
    A) nohup "$RCLONE" nfsmount "$REMOTE" "$dir" "${VFS_ARGS[@]}" ${EXTRA_FLAGS:-} --volname "$vol" \
         >>"$LOG_DIR/A.stdout" 2>&1 & ;;
    B) [ -e /usr/local/lib/libfuse-t.dylib ] || { echo "FUSE-T not installed"; return 1; }
       nohup "$RCLONE" mount "$REMOTE" "$dir" "${VFS_ARGS[@]}" ${EXTRA_FLAGS:-} --volname "$vol" \
         >>"$LOG_DIR/B.stdout" 2>&1 & ;;
    *) echo "unknown method $m"; return 1;;
  esac
  echo $! >"$(pidfile "$m")"
  for _ in $(seq 1 40); do is_mounted "$m" && break; sleep 0.5; done
  if is_mounted "$m"; then echo "UP   $(method_label "$m") -> $dir (pid $(cat "$(pidfile "$m")"))"
  else echo "FAILED to mount $m — see $LOG_DIR/$m.log and $m.stdout"; tail -5 "$LOG_DIR/$m.stdout" 2>/dev/null; return 1; fi
}

down() {
  local m="$1" dir; dir="$(method_dir "$m")"
  if is_mounted "$m"; then
    umount "$dir" 2>/dev/null || diskutil unmount "$dir" >/dev/null 2>&1 || diskutil unmount force "$dir" >/dev/null 2>&1 || umount -f "$dir"
  fi
  local pf; pf="$(pidfile "$m")"
  if [ -f "$pf" ]; then
    local pid; pid="$(cat "$pf")"
    if kill -0 "$pid" 2>/dev/null; then
      # SIGTERM lets rclone finish pending write-back uploads before exiting.
      kill "$pid"; for _ in $(seq 1 60); do kill -0 "$pid" 2>/dev/null || break; sleep 1; done
      kill -0 "$pid" 2>/dev/null && { echo "pid $pid still alive after 60s (uploads pending?) — not force-killing"; return 1; }
    fi
    rm -f "$pf"
  fi
  is_mounted "$m" && { echo "STILL MOUNTED: $dir"; return 1; }
  rmdir "$dir" 2>/dev/null       # test mount points do not linger in ~/Mounts (only removes an EMPTY folder)
  echo "DOWN $m"
}

status() {
  local m="$1" pid="-" state cache rss="-"
  [ -f "$(pidfile "$m")" ] && pid="$(cat "$(pidfile "$m")")"
  if is_mounted "$m"; then state=mounted; else state=down; fi
  if [ "$pid" != "-" ] && kill -0 "$pid" 2>/dev/null; then rss="$(( $(ps -o rss= -p "$pid") / 1024 ))MB"; else pid="-"; fi
  cache="$(du -sh "$CACHE_DIR/$m" 2>/dev/null | cut -f1)"
  printf "%-2s %-8s pid=%-7s rss=%-7s cache=%-6s %s\n" "$m" "$state" "$pid" "$rss" "${cache:-0}" "$(method_label "$m")"
}

cmd="${1:-status}"; target="${2:-all}"
[ "$target" = all ] && targets="$METHODS" || targets="$target"
for m in $targets; do
  case "$cmd" in
    up)     up "$m";;
    down)   down "$m";;
    status) status "$m";;
    *) echo "usage: $0 up|down|status [A|B|all]"; exit 2;;
  esac
done
