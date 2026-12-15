#!/bin/bash
# A frozen drive must never hang the Mac or the off switch (2026-12-16: a WebDAV drive froze on a server request, macOS's
# disk service then hung, and neither it nor a Windows-share drive could be switched off). Sandbox only: a throwaway home, a local
# folder as the "server", the real rclone. A frozen drive is made by pausing rclone (kill -STOP). Takes ~8 min.
#   bash scripts/tests/freeze.sh
# Checks: 1 the watchdog reconnects a frozen drive   2 the off switch works on a frozen drive
#         3 a file waiting to upload stops the watchdog (no hard kill)   4 "stop" without a supervisor (orphan rclone)
set -u
HERE="$(cd "$(dirname "$0")" && pwd)"
REAL_RCLONE="${JM_REAL_DATA_DIR:-$HOME/Library/Application Support/j-mount}/bin/rclone"
T="$(cd "$(mktemp -d "${TMPDIR:-/tmp}/jm-frz.XXXXXX")" && pwd -P)"
export JM_DATA_DIR="$T/data" JM_MOUNTS_DIR="$T/mounts" RCLONE_PASSWORD_COMMAND=false
source "$HERE/../env.sh"
[ -x "$REAL_RCLONE" ] || { echo "need $REAL_RCLONE"; exit 1; }
mkdir -p "$DATA_DIR/bin"; ln -sf "$REAL_RCLONE" "$DATA_DIR/bin/rclone"
mkdir -p "$T/remote"; echo hi > "$T/remote/a.txt"; mnt="$JM_MOUNTS_DIR/freeze test"; slog="$LOG_DIR/supervise-fz.log"
pass=0; fail=0
ok()  { pass=$((pass+1)); echo "ok: $*"; }
bad() { fail=$((fail+1)); echo "FAIL: $*"; }
sup=""
start() {
  ( export MOUNT_DIR="$mnt" RC_PORT=5597 REMOTE="$T/remote" PROVIDER=smb MOUNT_TYPE=nfs PREWARM=0 VOLNAME=freezetest \
      JM_ALIVE_EVERY=3 JM_ALIVE_LIMIT=4 JM_LAN_EVERY=9999
    exec bash "$HERE/../supervise.sh" fz "$@" ) >/dev/null 2>&1 &
  sup=$!
}
cleanup() {
  local p; p="$(cat "$RUN_DIR/fz.pid" 2>/dev/null)"; [ -n "$p" ] && kill -CONT "$p" 2>/dev/null
  [ -n "$sup" ] && kill "$sup" 2>/dev/null; tlimit 20 umount -f "$mnt" 2>/dev/null
  [ -n "$p" ] && is_rclone_for "$p" "$mnt" && kill -9 "$p" 2>/dev/null
  rm -rf "$T"
}
trap cleanup EXIT
waitfor()   { for _ in $(seq 1 "$1"); do grep -q "$2" "$slog" 2>/dev/null && return 0; sleep 1; done; return 1; }
waitmount() { for _ in $(seq 1 40); do is_mount_point "$mnt" && [ -f "$mnt/a.txt" ] && return 0; sleep 1; done; return 1; }
rpid()      { cat "$RUN_DIR/fz.pid" 2>/dev/null; }
nlines()    { grep -c "$1" "$slog" 2>/dev/null; }

# 1 frozen drive, nothing to upload, server reachable -> reconnected, with a new rclone
start; waitmount && ok "mounted" || bad "first mount"
p1="$(rpid)"; kill -STOP "$p1"
waitfor 150 "drive stopped answering although the server answers" && ok "frozen drive seen" || bad "frozen drive not seen"
for _ in $(seq 1 150); do [ "$(rpid)" != "$p1" ] && waitmount && break; sleep 1; done
[ "$(rpid)" != "$p1" ] && [ -f "$mnt/a.txt" ] && ok "reconnected (rclone $p1 -> $(rpid))" || bad "not reconnected"
kill -0 "$p1" 2>/dev/null && bad "frozen rclone $p1 still exists" || ok "frozen rclone ended"

# 3 frozen drive WITH a file waiting to upload -> left alone, never killed hard
p2="$(rpid)"; mkdir -p "$CACHE_DIR/fz/vfsMeta/x"; echo '{"Dirty": true}' > "$CACHE_DIR/fz/vfsMeta/x/pending.bin"
kill -STOP "$p2"
waitfor 150 "files wait to upload, so not reconnecting" && ok "waiting upload blocks the reconnect" || bad "no wait message"
kill -0 "$p2" 2>/dev/null && [ "$(rpid)" = "$p2" ] && ok "rclone kept" || bad "rclone was ended with a file waiting"
rm -rf "$CACHE_DIR/fz/vfsMeta/x"; kill -CONT "$p2"; sleep 8
[ -f "$mnt/a.txt" ] && ok "drive answers again after unfreezing" || bad "drive dead after unfreezing"

# 2 off switch on a frozen drive -> supervisor ends, drive gone, within 3 min
kill -STOP "$p2"; t0=$(date +%s); touch "$RUN_DIR/fz.stop"
for _ in $(seq 1 180); do kill -0 "$sup" 2>/dev/null || break; sleep 1; done
el=$(( $(date +%s) - t0 ))
! kill -0 "$sup" 2>/dev/null && ! is_mount_point "$mnt" && ! kill -0 "$p2" 2>/dev/null && ok "frozen drive switched off in ${el}s" || bad "switch-off of frozen drive (${el}s)"

# 4 supervisor killed, rclone left mounted -> "stop" disconnects it
start; waitmount || bad "remount for 4"
p4="$(rpid)"; kill -9 "$sup"; sleep 1
is_mount_point "$mnt" && kill -0 "$p4" 2>/dev/null && ok "orphan rclone $p4 left mounted" || bad "orphan setup"
( export MOUNT_DIR="$mnt" RC_PORT=5597 REMOTE="$T/remote" PROVIDER=smb; exec bash "$HERE/../supervise.sh" fz stop ) >/dev/null 2>&1
! is_mount_point "$mnt" && ! kill -0 "$p4" 2>/dev/null && ok "stop without a supervisor disconnected it" || bad "stop without a supervisor"
grep -q diskutil "$slog" && bad "diskutil used" || ok "no diskutil"
echo "--- supervisor log"; cat "$slog"
echo "freeze: $pass passed, $fail failed"; [ "$fail" = 0 ]
