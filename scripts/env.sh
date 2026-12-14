# Shared settings for every script in this project. Source it, don't run it.
#   source "$(dirname "$0")/env.sh"

PROJECT="$(cd "$(dirname "${BASH_SOURCE[0]:-$0}")/.." && pwd)"   # code (git repo)
SCRIPTS_DIR="$PROJECT/scripts"
# Runtime data lives outside git (config incl. secrets, cache, logs, run, bin/rclone, results). Same path as data_dir() in main.rs.
DATA_DIR="${JM_DATA_DIR:-$HOME/Library/Application Support/j-mount}"
# Drives mount directly in ~/Mounts/<Drive Name> (no mnt/ subfolder).
MOUNTS_DIR="${JM_MOUNTS_DIR:-$HOME/Mounts}"
CONFIG_DIR="$DATA_DIR/config"; CACHE_DIR="$DATA_DIR/cache"; LOG_DIR="$DATA_DIR/logs"; RUN_DIR="$DATA_DIR/run"; RESULTS_DIR="$DATA_DIR/results"
mkdir -p "$CONFIG_DIR" "$CACHE_DIR" "$LOG_DIR" "$RUN_DIR" "$DATA_DIR/bin" "$MOUNTS_DIR"
export DATA_DIR MOUNTS_DIR
# NOTE: DATA_DIR contains a space. Never word-split paths: use vfs_args then "${VFS_ARGS[@]}".

# Project-local rclone config: isolates the Google Drive test remote from the
# user's personal ~/.config/rclone/rclone.conf (which holds NAS creds — never touch it).
export RCLONE_CONFIG="$CONFIG_DIR/rclone.conf"
# Sign-ins are encrypted with a key in the login Keychain. rclone runs this only when the
# file is encrypted. The Keychain is named explicitly with the home from the passwd database, so it is found even when HOME is
# something else; tests use their own item through JM_KEYCHAIN_SERVICE. A missing key fails at once, rclone never asks on a terminal.
JM_REAL_HOME="$(eval echo "~$(id -un)")"
export RCLONE_PASSWORD_COMMAND="${RCLONE_PASSWORD_COMMAND:-/usr/bin/security find-generic-password -s ${JM_KEYCHAIN_SERVICE:-j-mount-sign-ins} -a j-mount -w $JM_REAL_HOME/Library/Keychains/login.keychain-db}"
export RCLONE_ASK_PASSWORD=false

# Official rclone build (Homebrew's build cannot do `rclone mount` on macOS).
# Used for ALL methods so the comparison is the same rclone version.
RCLONE="$DATA_DIR/bin/rclone"

# The remote is scoped with root_folder_id to the user's test folder only.
REMOTE_NAME="${REMOTE_NAME:-gdrive-test}"
REMOTE="${REMOTE:-${REMOTE_NAME}:}"

# Method registry. RULE (user decision 2026-12-10): no kernel extensions.
#   A  rclone nfsmount          — built-in macOS NFS client, nothing to install
#   B  rclone mount + FUSE-T    — userspace; NFS backend on Sequoia, FSKit on macOS 26+
#   (C WebDAV and D macFUSE-FSKit were dropped for good and removed 2026-12-12)
method_dir()   { echo "$MOUNTS_DIR/$(method_name "$1")"; }
method_name()  { case "$1" in A) echo A-nfsmount;; B) echo B-fuse-t;; esac; }
method_label() { case "$1" in
  A) echo "A-nfsmount (rclone NFS server + macOS NFS client)";;
  B) echo "B-fuse-t (rclone mount via FUSE-T, userspace, no kext)";;
  *) echo "unknown";; esac; }
method_port()  { case "$1" in A) echo 5571;; B) echo 5572;; esac; }
METHODS="A"   # user decision 2026-12-11: A (nfsmount) chosen — most native, stays connected in outages

# Is this folder a mount point right now? The whole path must match, as plain text. `mount | grep " on $dir "` got two things
# wrong: "Drive" counted as mounted while only "Drive 2" was, and a name with [ ] . * was read as a pattern (a drive called
# "[Client] Files" was never seen as mounted, so the supervisor restarted it in a loop).
is_mount_point() {
  [ -n "${1:-}" ] || return 1
  local want=" on $1" line
  while IFS= read -r line; do
    line="${line% (*}"   # "<source> on <folder> (<options>)": cut the options; a folder name may hold " (" too, the options never do
    case "$line" in *"$want") return 0;; esac
  done < <(mount)
  return 1
}

# rclone control API (rc) password: random, local-only, readable only by this user. Without it any local program
# could drive rclone (read/delete files). J-MOUNT and the scripts read it from config/rc.secret.
RC_SECRET_FILE="$CONFIG_DIR/rc.secret"
if [ ! -s "$RC_SECRET_FILE" ]; then (umask 077; openssl rand -hex 24 > "$RC_SECRET_FILE"); fi
RC_USER=jm; RC_PASS="$(cat "$RC_SECRET_FILE")"
export RC_USER RC_PASS
# rclone reads these itself: the password never appears on a command line (`ps` shows arguments to every user)
export RCLONE_RC_USER="$RC_USER" RCLONE_RC_PASS="$RC_PASS"

# LOCAL-NETWORK BLOCK (2026-12-14). macOS 15 can stop letting a running program reach the home network (its "Local
# Network" permission stops working) while the Mac itself still reaches the server. rclone then gets "no route to host" on
# every try, Finder waits ~8 s per request and macOS shows "Server connections interrupted". A fresh rclone gets through
# again. supervise.sh uses these three to restart rclone, only when it is that block and nothing is waiting to upload.
# Prints the server address from such an error, only when it is on the local network (the only place macOS blocks):
#   "dial tcp [fe80::1%en0]:445: connect: no route to host" -> fe80::1%en0   "lookup nas.local: no such host" -> nas.local
lan_blocked_addr() {
  local s="$1" a
  case "$s" in
    *": connect: no route to host"*) a="${s%%: connect: no route to host*}"; a="${a##*dial tcp }"; a="${a%:*}"; a="${a#[}"; a="${a%]}";;
    *"lookup "*".local: no such host"*) a="${s##*lookup }"; a="${a%%: no such host*}";;
    *) return 1;;
  esac
  case "$a" in
    *" "*|"") return 1;;
    10.*|192.168.*|169.254.*|172.1[6-9].*|172.2[0-9].*|172.3[01].*|[fF][eE]80:*|[fF][cCdD]*:*|*.local) printf '%s\n' "$a";;
    *) return 1;;
  esac
}
# Does the server answer the Mac's own ping (which macOS does not block)? At most 4 s.
host_answers() {
  local p=ping; case "$1" in *:*) p=ping6;; esac
  perl -e 'alarm shift; exec @ARGV' 4 "$p" -c 1 "$1" >/dev/null 2>&1
}
# True only when rclone (rc on port $1) answers and has nothing queued or uploading. Unreadable = not idle.
uploads_idle() {
  local out n
  out="$(RCLONE_USER="$RC_USER" RCLONE_PASS="$RC_PASS" perl -e 'alarm shift; exec @ARGV' 10 "$RCLONE" rc --url "http://127.0.0.1:$1/" vfs/stats 2>/dev/null)" || return 1
  n="$(printf '%s\n' "$out" | sed -n -E 's/.*"(uploadsInProgress|uploadsQueued)": *([0-9]+).*/\2/p')"
  [ "$(printf '%s\n' "$n" | grep -c '^[0-9]')" = 2 ] && [ "$(printf '%s\n' "$n" | grep -c '^[1-9]')" = 0 ]
}

# Baseline VFS flags — IDENTICAL for every method so results are comparable.
# v1 (round1): 10G/24h cache, chunk 32M doubling to 512M, transfers 3.
# v2 (round2, 2026-12-10): 20G/2h cache (user policy), 8 parallel 8M read streams (faster previews), transfers 8 (~3 files/s).
# v3 (2026-12-10): as v2 but --drive-chunk-size 16M, --buffer-size 16M (v2 peaked ~650–770 MB RSS).
# v4 (2026-12-10): + fail-fast networking (--low-level-retries 5, --contimeout 15s, --timeout 60s). In v3 a
#     2-min outage made one Finder op block ~3.5 min; FUSE-T then dropped the mount and rclone exited (S5).
# Change these only deliberately, and record the reason in the commit message.
# Fills the array VFS_ARGS. Use: vfs_args "$m"; "$RCLONE" nfsmount ... "${VFS_ARGS[@]}"
vfs_args() {
  local m="$1"
  VFS_ARGS=(
    --vfs-cache-mode full
    --vfs-cache-max-size 20G
    --vfs-cache-max-age 2h
    --vfs-cache-min-free-space 50G
    --vfs-cache-poll-interval 1m
    --dir-cache-time 1000h
    --poll-interval 1m
    --vfs-read-chunk-size 8M
    --vfs-read-chunk-streams 8
    --buffer-size 16M
    --vfs-write-back 5s
    --drive-chunk-size 16M
    --transfers 8
    --low-level-retries 5
    --contimeout 15s
    --timeout 60s
    --filter-from "$SCRIPTS_DIR/filters.txt"
    --cache-dir "$CACHE_DIR/$m"
    --rc --rc-addr "127.0.0.1:${RC_PORT:-$(method_port "$m")}"
    --log-file "$LOG_DIR/$m.log" --log-level INFO
    --log-file-max-size 10M --log-file-max-backups 5 --log-file-compress
    --stats 0
  )
}

# SAFETY FENCE: refuse to touch Drive unless the remote is scoped to the test folder.
# (`rclone config reconnect` was seen to WIPE root_folder_id on 2026-12-10.)
# The id comes from the environment (J-MOUNT sets it per mount; an explicitly EMPTY value means "whole drive, no folder")
# or, for the test remote, from the first line of config/test-fence-id (written by scripts/setup-remote.sh).
# Neither set = no fence known: assert_fence then refuses (fails closed) instead of comparing empty with empty.
FENCE_UNSET=0
if [ -z "${EXPECTED_ROOT_FOLDER_ID+x}" ]; then
  EXPECTED_ROOT_FOLDER_ID=""
  if [ -s "$CONFIG_DIR/test-fence-id" ]; then IFS= read -r EXPECTED_ROOT_FOLDER_ID < "$CONFIG_DIR/test-fence-id"
  else FENCE_UNSET=1; fi
fi
assert_fence() {
  [ "${PROVIDER:-drive}" = drive ] || return 0   # the fence is Google's (root_folder_id); other types are held by their own settings
  case "$REMOTE" in "${REMOTE_NAME}:"*) ;; *) return 0;; esac   # local smoke-test remotes are fine
  local got; got="$("$RCLONE" config show "$REMOTE_NAME" 2>/dev/null | sed -n 's/^root_folder_id = //p')"
  if [ "$FENCE_UNSET" = 1 ]; then
    echo "REFUSING: no fence id set for $REMOTE_NAME. Create config/test-fence-id (first line = the folder id) or set EXPECTED_ROOT_FOLDER_ID." >&2
    return 1
  fi
  if [ "$got" != "$EXPECTED_ROOT_FOLDER_ID" ]; then
    echo "REFUSING: $REMOTE_NAME root_folder_id is '$got', expected $EXPECTED_ROOT_FOLDER_ID (test folder fence)." >&2
    echo "Fix: \$RCLONE config update $REMOTE_NAME root_folder_id $EXPECTED_ROOT_FOLDER_ID --non-interactive" >&2
    return 1
  fi
}
