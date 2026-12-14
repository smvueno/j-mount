#!/bin/bash
# Local-network block self-repair (env.sh lan_blocked_addr / uploads_idle, supervise.sh flag). Throwaway home.
#   bash scripts/tests/lanblock.sh        -> unit checks only
#   bash scripts/tests/lanblock.sh e2e    -> also a real sandbox mount (needs bin/rclone in the data folder and a
#                                            home router that answers ping; takes ~2 min). Touches no real drive.
set -u
HERE="$(cd "$(dirname "$0")" && pwd)"
REAL_RCLONE="${JM_REAL_DATA_DIR:-$HOME/Library/Application Support/j-mount}/bin/rclone"
T="$(cd "$(mktemp -d "${TMPDIR:-/tmp}/jm-lan.XXXXXX")" && pwd -P)"   # the real path: the mount table shows /private/var/…, not /var/…
export JM_DATA_DIR="$T/data" JM_MOUNTS_DIR="$T/mounts" RCLONE_PASSWORD_COMMAND=false
source "$HERE/../env.sh"
pass=0; fail=0
ok()  { pass=$((pass+1)); }
bad() { fail=$((fail+1)); echo "FAIL: $*"; }

# lan_blocked_addr <want> <error text>   (want "-" = not a local-network block)
addr() { local got; got="$(lan_blocked_addr "$2")" || got="-"; [ "$got" = "$1" ] && ok || bad "addr '$2' -> '$got', wanted '$1'"; }
addr "fe80::1234:56ff:fe78:9abc%en0" 'couldn'"'"'t connect SMB: dial tcp [fe80::1234:56ff:fe78:9abc%en0]:445: connect: no route to host'
addr "192.168.1.10" '{"error": "about call failed: couldn'"'"'t connect SMB: dial tcp 192.168.1.10:445: connect: no route to host"}'
addr "10.0.0.5"     'dial tcp 10.0.0.5:22: connect: no route to host'
addr "172.20.1.1"   'dial tcp 172.20.1.1:21: connect: no route to host'
addr "fd12::1"      'dial tcp [fd12::1]:445: connect: no route to host'
addr "nas.local"   'couldn'"'"'t connect SMB: dial tcp: lookup nas.local: no such host'
addr "-"            'dial tcp 203.0.113.9:443: connect: no route to host'        # internet: not macOS's block
addr "-"            'dial tcp 172.32.0.1:443: connect: no route to host'         # just outside 172.16/12
addr "-"            'dial tcp 192.168.1.10:445: connect: connection refused'     # server is there, service is not
addr "-"            'dial tcp: lookup example.com: no such host'
addr "-"            ''

# uploads_idle with a stand-in rclone that prints vfs/stats
mkdir -p "$T/stub"; RCLONE="$T/stub/rclone"
idle() { printf '#!/bin/bash\n%s\n' "$2" > "$RCLONE"; chmod +x "$RCLONE"; local r=0; uploads_idle 1 || r=1; [ "$r" = "$1" ] && ok || bad "uploads_idle '$2' -> $r, wanted $1"; }
idle 0 'printf "{\n \"diskCache\": {\n  \"uploadsInProgress\": 0,\n  \"uploadsQueued\": 0\n }\n}\n"'
idle 1 'printf "{\n \"diskCache\": {\n  \"uploadsInProgress\": 0,\n  \"uploadsQueued\": 3\n }\n}\n"'
idle 1 'printf "{\n \"diskCache\": {\n  \"uploadsInProgress\": 10,\n  \"uploadsQueued\": 0\n }\n}\n"'
idle 1 'printf "{}\n"'              # no numbers = can't tell = not idle
idle 1 'exit 1'                     # rclone not answering
echo "lanblock unit: $pass passed"

if [ "${1:-}" = e2e ]; then
  gw="$(route -n get default 2>/dev/null | awk '/gateway:/{print $2}')"
  [ -x "$REAL_RCLONE" ] && [ -n "$gw" ] && host_answers "$gw" || { echo "e2e skipped: need $REAL_RCLONE and a router that answers ping"; rm -rf "$T"; exit 1; }
  # rclone stand-in: the real one, except that about fails like macOS's block while $T/BLOCK exists,
  # and vfs/stats reports a queued upload while $T/UPLOADS exists.
  cat > "$DATA_DIR/bin/rclone" <<EOF
#!/bin/bash
case " \$* " in
  *" operations/about "*) [ -f "$T/BLOCK" ] && { echo '{"error": "about call failed: dial tcp $gw:445: connect: no route to host"}'; exit 1; };;
  *" vfs/stats "*) [ -f "$T/UPLOADS" ] && { printf '{\n "diskCache": {\n  "uploadsInProgress": 0,\n  "uploadsQueued": 1\n }\n}\n'; exit 0; };;
esac
exec "$REAL_RCLONE" "\$@"
EOF
  chmod +x "$DATA_DIR/bin/rclone"
  mkdir -p "$T/remote"; echo hi > "$T/remote/a.txt"; mnt="$JM_MOUNTS_DIR/lan test"
  slog="$LOG_DIR/supervise-lt.log"
  ( export MOUNT_DIR="$mnt" RC_PORT=5598 REMOTE="$T/remote" PROVIDER=smb MOUNT_TYPE=nfs PREWARM=0 VOLNAME=lantest JM_LAN_EVERY=4 JM_LAN_RETRY=2
    exec bash "$HERE/../supervise.sh" lt ) >/dev/null 2>&1 &
  sup=$!; trap 'kill "$sup" 2>/dev/null' EXIT
  waitfor() { for _ in $(seq 1 "$1"); do grep -q "$2" "$slog" 2>/dev/null && return 0; sleep 1; done; return 1; }
  waitmount() { for _ in $(seq 1 30); do is_mount_point "$mnt" && [ -f "$mnt/a.txt" ] && return 0; sleep 1; done; return 1; }
  waitmount && ok || bad "e2e: first mount"
  pid1="$(cat "$RUN_DIR/lt.pid")"
  sleep 8; grep -q "macOS blocks" "$slog" && bad "e2e: acted while not blocked" || ok
  touch "$T/BLOCK" "$T/UPLOADS"
  waitfor 30 "not asking J-MOUNT to reconnect while files wait" && ok || bad "e2e: no 'files wait' line"
  [ ! -e "$RUN_DIR/lt.lanblock" ] && [ "$(cat "$RUN_DIR/lt.pid")" = "$pid1" ] && is_mount_point "$mnt" && ok || bad "e2e: flag or restart with uploads waiting"
  rm -f "$T/UPLOADS"
  for _ in $(seq 1 30); do [ -s "$RUN_DIR/lt.lanblock" ] && break; sleep 1; done
  [ "$(cat "$RUN_DIR/lt.lanblock" 2>/dev/null)" = "$gw" ] && ok || bad "e2e: no lanblock flag with the address once uploads were done"
  sleep 6
  [ "$(cat "$RUN_DIR/lt.pid")" = "$pid1" ] && is_mount_point "$mnt" && [ -f "$mnt/a.txt" ] && ok || bad "e2e: rclone was restarted or unmounted"
  [ "$(grep -c 'asking J-MOUNT to reconnect the drive' "$slog")" = 1 ] && ok || bad "e2e: reconnect line not exactly once"
  rm -f "$T/BLOCK"
  for _ in $(seq 1 30); do [ ! -e "$RUN_DIR/lt.lanblock" ] && break; sleep 1; done
  [ ! -e "$RUN_DIR/lt.lanblock" ] && ok || bad "e2e: flag not removed after the block ended"
  touch "$RUN_DIR/lt.stop"; t0=$(date +%s)
  for _ in $(seq 1 30); do kill -0 "$sup" 2>/dev/null || break; sleep 1; done
  ! kill -0 "$sup" 2>/dev/null && ! is_mount_point "$mnt" && ok || bad "e2e: stop did not unmount and exit"
  [ $(( $(date +%s) - t0 )) -le 20 ] && ok || bad "e2e: stop took over 20 s"
  [ ! -e "$RUN_DIR/lt.probe" ] && [ ! -e "$RUN_DIR/lt.lanblock" ] && ok || bad "e2e: probe or lanblock file left behind"
  echo "--- supervisor log"; cat "$slog"
  echo "lanblock e2e+unit: $pass passed"
fi
is_mount_point "$JM_MOUNTS_DIR/lan test" || rm -rf "$T"
[ "$fail" = 0 ]
