#!/bin/bash
# The scripted part of the save test (docs/rclone-build.md) plus the drive's own server name. Sandbox only: a throwaway
# home, a local folder as the "server", the drive started by supervise.sh as J-MOUNT does. ~1 min.
#   bash scripts/tests/save.sh                 uses DATA_DIR/bin/rclone
#   JM_RCLONE=bin/rclone-jm bash scripts/tests/save.sh      a newly built rclone, before an install
# Checks: no item gets a low file id (2-15); the mount is "J-MOUNT:/<name>"; app-style saves (temp file + rename, new and over an existing file), a copy
# with tags, locks and extended attributes work; the server gets each file once, byte for byte, and no "._" or temporary
# file; a folder holding old "._" files can be deleted; with the named mount made to fail, the drive still mounts the
# old way ("localhost:/"); an eject (umount from outside) switches the drive off, also with a file waiting to upload,
# which arrives at the next start. Photoshop's Export is not covered: try it by hand after a change to rclone.
set -u
HERE="$(cd "$(dirname "$0")" && pwd)"
RC="${JM_RCLONE:-${JM_REAL_DATA_DIR:-$HOME/Library/Application Support/j-mount}/bin/rclone}"
case "$RC" in /*) ;; *) RC="$PWD/$RC";; esac
T="$(cd "$(mktemp -d "${TMPDIR:-/tmp}/jm-save.XXXXXX")" && pwd -P)"
export JM_DATA_DIR="$T/data" JM_MOUNTS_DIR="$T/mounts" RCLONE_PASSWORD_COMMAND=false
unset JM_RCLONE
source "$HERE/../env.sh"
[ -x "$RC" ] || { echo "need $RC"; exit 1; }
mkdir -p "$DATA_DIR/bin"; ln -sf "$RC" "$DATA_DIR/bin/rclone"
srv="$T/remote"; mkdir -p "$srv/old"; echo a > "$srv/old/f.txt"; echo junk > "$srv/old/._f.txt"
jp="$(printf '\xe5\x86\x99\xe7\x9c\x9f\xe3\x82\xab\xe3\x82\x99')"   # 写真ガ, decomposed (NFD) as macOS file names can be
mnt="$JM_MOUNTS_DIR/Save [Test] (1) $jp"; want_src="J-MOUNT:/Save [Test] (1) $jp"
pass=0; fail=0
ok()  { pass=$((pass+1)); echo "ok: $*"; }
bad() { fail=$((fail+1)); echo "FAIL: $*"; }
sup=""
start() {
  ( export MOUNT_DIR="$mnt" RC_PORT=5596 REMOTE="$srv" PROVIDER=smb MOUNT_TYPE=nfs PREWARM=0 VOLNAME=savetest JM_LAN_EVERY=9999
    exec bash "$HERE/../supervise.sh" sv ) >/dev/null 2>&1 &
  sup=$!
}
stop() {
  touch "$RUN_DIR/sv.stop"
  for _ in $(seq 1 60); do kill -0 "$sup" 2>/dev/null || break; sleep 1; done
  ! kill -0 "$sup" 2>/dev/null && ! is_mount_point "$mnt"
}
cleanup() {
  local p; p="$(cat "$RUN_DIR/sv.pid" 2>/dev/null)"
  [ -n "$sup" ] && kill "$sup" 2>/dev/null; tlimit 20 umount -f "$mnt" 2>/dev/null
  [ -n "$p" ] && is_rclone_for "$p" "$mnt" && kill "$p" 2>/dev/null
  rm -rf "$T"
}
trap cleanup EXIT
waitmount() { for _ in $(seq 1 40); do is_mount_point "$mnt" && [ -f "$mnt/old/f.txt" ] && return 0; sleep 1; done; return 1; }
waitany()   { for _ in $(seq 1 40); do is_mount_point "$mnt" && return 0; sleep 1; done; return 1; }
source_of() { mount | while IFS= read -r l; do l="${l% (*}"; case "$l" in *" on $mnt") printf '%s\n' "${l% on "$mnt"}";; esac; done; }

start; waitmount && ok "mounted" || bad "first mount"
[ "$(source_of)" = "$want_src" ] && ok "mount source is '$want_src'" || bad "mount source '$(source_of)'"
d="$mnt/a/b/c"; mkdir -p "$d"
head -c 300000 /dev/urandom > "$T/v1"; head -c 400000 /dev/urandom > "$T/v2"
# an app's save: write a temporary file, then rename it over the name (new, then over the existing file)
cp "$T/v1" "$d/.photo.jpg.tmp1" && mv "$d/.photo.jpg.tmp1" "$d/photo.jpg" && ok "save new (temp + rename)" || bad "save new"
cp "$T/v2" "$d/.photo.jpg.tmp2" && mv -f "$d/.photo.jpg.tmp2" "$d/photo.jpg" && ok "save over existing" || bad "save over"
# a Finder-style copy of a tagged file (ditto keeps extended attributes, so macOS writes them through "._")
cp "$T/v1" "$T/tagged.bin"; xattr -w com.apple.metadata:_kMDItemUserTags '("Red\n6")' "$T/tagged.bin"
ditto "$T/tagged.bin" "$d/tagged.bin" && ok "copy with a tag" || bad "copy with a tag"
xattr -w com.jmount.test hello "$d/photo.jpg" && [ "$(xattr -p com.jmount.test "$d/photo.jpg")" = hello ] && ok "extended attribute" || bad "extended attribute"
python3 -c "import fcntl,sys
f=open(sys.argv[1],'rb+'); fcntl.flock(f,fcntl.LOCK_EX|fcntl.LOCK_NB); f.close()
g=open(sys.argv[1],'rb+'); fcntl.lockf(g,fcntl.LOCK_EX|fcntl.LOCK_NB); g.close()" "$d/photo.jpg" \
  && ok "locks (flock, lockf)" || bad "locks"
[ "$(md5 -q "$d/photo.jpg")" = "$(md5 -q "$T/v2")" ] && ok "read back" || bad "read back"
# no item has a file id macOS keeps for itself (2-15; 2 = top of a disk: Photoshop's Export then saved to "/")
low="$(find "$mnt" -mindepth 1 -exec stat -f '%i %N' {} + 2>/dev/null | awk '$1 < 16')"
[ "$(stat -f %i "$mnt")" = 1 ] && [ -z "$low" ] && ok "file ids: top 1, every item 16 or more" || bad "low file ids: $low"
for _ in $(seq 1 30); do uploads_idle 5596 && [ -f "$srv/a/b/c/tagged.bin" ] && break; sleep 1; done
[ "$(cd "$srv/a/b/c" && ls -A | tr '\n' ' ')" = "photo.jpg tagged.bin " ] && ok "server has only the two files" || bad "server folder: $(ls -A "$srv/a/b/c" | tr '\n' ' ')"
[ "$(md5 -q "$srv/a/b/c/photo.jpg")" = "$(md5 -q "$T/v2")" ] && [ "$(md5 -q "$srv/a/b/c/tagged.bin")" = "$(md5 -q "$T/v1")" ] \
  && ok "byte for byte on the server" || bad "md5 on the server"
rm -rf "$mnt/old" && [ ! -e "$srv/old" ] && ok "folder with an old ._ file deleted" || bad "delete folder with old ._"
stop && ok "switched off" || bad "switch-off"

# Eject = switch off (2026-12-16): an unmount from outside ends the supervisor; the drive stays off and is marked
gone() { for _ in $(seq 1 60); do kill -0 "$sup" 2>/dev/null || return 0; sleep 1; done; return 1; }
start; waitany && [ ! -e "$RUN_DIR/sv.ejected" ] && ok "on again" || bad "on again"
rp="$(cat "$RUN_DIR/sv.pid")"; tlimit 20 umount "$mnt"
gone && ! is_mount_point "$mnt" && [ -e "$RUN_DIR/sv.ejected" ] && ! kill -0 "$rp" 2>/dev/null && ok "eject: switched off and marked" || bad "eject"
grep -q "ejected from outside" "$LOG_DIR/supervise-sv.log" && ok "eject logged" || bad "eject not logged"
[ "$(cat "$RUN_DIR/sv.ejected")" = "$(boot_time)" ] && [ -n "$(boot_time)" ] && ok "the mark holds this boot's time" || bad "mark content '$(cat "$RUN_DIR/sv.ejected")'"
sleep 8; ! is_mount_point "$mnt" && ok "eject: stays off" || bad "eject: came back"
# eject with a file waiting to upload: it stays in the cache and arrives at the next start
start; waitany && [ ! -e "$RUN_DIR/sv.ejected" ] && ok "on again (marker cleared)" || bad "on again 2"
chmod 555 "$srv/a/b/c"; head -c 200000 /dev/urandom > "$T/v3"; cp "$T/v3" "$d/pending.bin"
for _ in $(seq 1 20); do cache_dirty sv && break; sleep 1; done
cache_dirty sv && ok "a file waits to upload" || bad "no waiting file"
tlimit 20 umount "$mnt"
gone && ! is_mount_point "$mnt" && [ -e "$RUN_DIR/sv.ejected" ] && cache_dirty sv && [ ! -e "$srv/a/b/c/pending.bin" ] \
  && ok "eject with a waiting file: off, file kept in the cache" || bad "eject with a waiting file"
chmod 755 "$srv/a/b/c"; start; waitany
for _ in $(seq 1 40); do [ -f "$srv/a/b/c/pending.bin" ] && ! cache_dirty sv && break; sleep 1; done
[ "$(md5 -q "$srv/a/b/c/pending.bin" 2>/dev/null)" = "$(md5 -q "$T/v3")" ] && ok "the waiting file arrived after switching on" || bad "waiting file lost"
stop && ok "switched off" || bad "switch-off 2"
# logout/restart: macOS unmounts while the supervisor is being ended (TERM): no eject mark
start; waitany; tlimit 20 umount "$mnt"; kill -TERM "$sup"
gone && [ ! -e "$RUN_DIR/sv.ejected" ] && ok "ended by TERM while unmounted: no eject mark" || bad "TERM wrote an eject mark"
for _ in $(seq 1 20); do p="$(cat "$RUN_DIR/sv.pid" 2>/dev/null)"; [ -n "$p" ] && is_rclone_for "$p" "$mnt" || break; sleep 1; done

# the named mount made to fail: the drive mounts the old way
export JM_NFS_NAMED_FAIL=1; start
waitany && [ "$(source_of)" = "localhost:/" ] && ok "fallback: mounted as localhost:/" || bad "fallback mount '$(source_of)'"
grep -q "named NFS mount failed, using the mount command instead" "$LOG_DIR/sv.log" && ok "fallback logged" || bad "fallback not logged"
[ "$(md5 -q "$mnt/a/b/c/photo.jpg")" = "$(md5 -q "$T/v2")" ] && ok "fallback: read back" || bad "fallback read"
stop && ok "fallback switched off" || bad "fallback switch-off"
unset JM_NFS_NAMED_FAIL

echo "save: $pass passed, $fail failed"; [ "$fail" = 0 ]
