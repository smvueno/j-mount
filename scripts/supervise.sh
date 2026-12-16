#!/bin/bash
# Self-healing mount for daily use (and the S5/S2 self-heal tests).
#   scripts/supervise.sh B            run in foreground (launchd runs it like this; KeepAlive as a 2nd safety net)
#   touch "$RUN_DIR"/B.stop                  ask the supervisor to unmount cleanly and exit
#
# Loop: clear a stale mount → refuse if orphaned files exist → start rclone in the foreground → pre-warm the
# directory cache (fast browsing, offline browsing) → if rclone exits for ANY reason, log it and restart after a
# short backoff. Pending uploads in the cache resume automatically on each restart.
set -u
source "$(dirname "$0")/env.sh"
# J-MOUNT passes MOUNT_DIR, RC_PORT, REMOTE_NAME, MOUNT_TYPE, EXPECTED_ROOT_FOLDER_ID, PROVIDER (and VOLNAME, PREWARM=0 for non-Google types) for user-added mounts
m="${1:-B}"; mt_hint="${MOUNT_TYPE:-}"; [ -z "$mt_hint" ] && { [ "$m" = B ] && mt_hint=fuse || mt_hint=nfs; }; dir="${MOUNT_DIR:-$(method_dir "$m")}"; port="${RC_PORT:-$(method_port "$m")}"
log="$LOG_DIR/supervise-$m.log"; mkdir -p "$LOG_DIR" "$RUN_DIR" "$dir" "$CACHE_DIR/$m"
# keep the supervisor's own log small: past 1 MB, keep only the newest 2000 lines
if [ "$(stat -f %z "$log" 2>/dev/null || echo 0)" -gt 1048576 ]; then tail -n 2000 "$log" > "$log.tmp" && mv "$log.tmp" "$log"; fi
say() { echo "$(date '+%F %T') $*" | tee -a "$log"; }
is_mounted(){ is_mount_point "$dir"; }
# disconnect PID: unmount (forced when needed, never through diskutil: see env.sh), then end rclone.
disconnect() {
  unmount_dir "$dir" || say "could not unmount $dir"
  stop_rclone "$1" "$m" || say "rclone ($1) has not ended and files wait to upload — left running, they stay safe in the cache"
}
# `supervise.sh <id> stop`: J-MOUNT runs this when a drive is switched off but no supervisor runs for it any more (it
# ended or was killed while rclone kept the drive mounted). Without it the switch did nothing. Disconnects what is left.
if [ "${2:-}" = stop ]; then
  say "stop without a supervisor: disconnecting what is left"
  old="$(cat "$RUN_DIR/$m.pid" 2>/dev/null)"
  if [ -n "$old" ] && is_rclone_for "$old" "$dir"; then disconnect "$old"; else unmount_dir "$dir" || say "could not unmount $dir"; fi
  if [ -n "$old" ] && is_rclone_for "$old" "$dir"; then exit 1; fi
  rm -f "$RUN_DIR/$m.pid" "$RUN_DIR/$m.stop"; chmod 555 "$dir" 2>/dev/null; say "stopped"; exit 0
fi
rm -f "$RUN_DIR/$m.stop" "$RUN_DIR/$m.lanblock" "$RUN_DIR/$m.ejected"   # started = wanted on (also after an eject)
# EJECT = SWITCH OFF (user decision 2026-12-16). A drive that disappears while rclone runs was unmounted from outside
# (Finder's Eject, `umount`, macOS's "disconnect" button). Before, the supervisor took that for an accident and mounted
# it again, so the drive popped back. Now it is switched off like the off switch: rclone is ended gently (files waiting
# to upload stay safe in the cache), run/<id>.ejected tells J-MOUNT it is off and must not be connected again (also not
# after a J-MOUNT restart) until the user switches it on. Our own unmounts (stop, frozen-drive reconnect) are not ejects.
# At logout, shutdown or restart macOS may unmount the drives before this supervisor is ended: that is no eject. So the
# mark holds the boot time (J-MOUNT ignores and removes a mark from an earlier boot), and a supervisor being ended
# (TERM, HUP, INT) never writes it: the traps end it at once, as before.
ending=0
trap 'ending=1; exit 143' TERM
trap 'ending=1; exit 129' HUP
trap 'ending=1; exit 130' INT
eject_off() {
  if [ "$ending" = 1 ]; then disconnect "$1"; return; fi
  say "the drive was ejected from outside (Finder, umount) — switching it off; files waiting to upload stay safe in the cache"
  boot_time > "$RUN_DIR/$m.ejected"
  disconnect "$1"
}
export JM_DELETED_LOG="$RUN_DIR/$m.deleted"   # our rclone notes deletions there, J-MOUNT reads them into its history
# Our rclone mounts as "J-MOUNT:/<drive name>" instead of "localhost:/" (docs/rclone-build.md): Finder shows one server
# "J-MOUNT" under Locations with the drives in it, and every drive has its own identity, so favourites never mix drives up.
export JM_NFS_MNTFROM="J-MOUNT:/${dir##*/}"
backoff=5
lan_every="${JM_LAN_EVERY:-120}"; lan_retry="${JM_LAN_RETRY:-20}"   # seconds; the tests make them short
probe="$RUN_DIR/$m.probe"
alive="$RUN_DIR/$m.alive"; alive_every="${JM_ALIVE_EVERY:-60}"; alive_limit="${JM_ALIVE_LIMIT:-45}"   # seconds
# Server drives only (Google is not on the local network). Background job: ask rclone to reach the server; prints the
# server's address when macOS blocks rclone from it while the Mac itself still gets an answer, else nothing.
watch_lan=0; [ "${PROVIDER:-drive}" != drive ] && [ "$mt_hint" != fuse ] && watch_lan=1
lan_probe() {
  local out a
  out="$(RCLONE_USER="$RC_USER" RCLONE_PASS="$RC_PASS" tlimit 15 "$RCLONE" rc --url "http://127.0.0.1:$port/" operations/about fs="$REMOTE" 2>&1)"
  a="$(lan_blocked_addr "$out")" && host_answers "$a" && printf '%s\n' "$a"
}

while true; do
  [ -f "$RUN_DIR/$m.stop" ] && { say "stop requested"; break; }
  assert_fence >>"$log" 2>&1 || { say "fence check failed — not mounting"; sleep 60; continue; }
  # An rclone from before (this supervisor's last one that would not end, or one left by a supervisor that was killed)
  # must be gone before a new one starts: two rclones on one cache folder could lose files.
  old="$(cat "$RUN_DIR/$m.pid" 2>/dev/null)"
  if [ -n "$old" ] && is_rclone_for "$old" "$dir"; then
    say "an earlier rclone ($old) still serves this drive — ending it first"
    disconnect "$old"
    if is_rclone_for "$old" "$dir"; then sleep 30; continue; fi
  fi
  if is_mounted; then say "stale mount found — force-unmounting"; tlimit 20 umount -f "$dir" 2>/dev/null; sleep 1; fi
  if [ -n "$(ls -A "$dir" 2>/dev/null)" ]; then
    say "ORPHANED FILES in unmounted $dir — refusing to mount until rescued"; osascript -e 'display notification "Files were saved while the Drive mount was down. Open Mounts folder to rescue them." with title "Drive mount"' 2>/dev/null
    sleep 60; continue
  fi
  chmod 555 "$dir"
  say "starting rclone ($m)"
  mt="${MOUNT_TYPE:-}"; [ -z "$mt" ] && { [ "$m" = B ] && mt=fuse || mt=nfs; }
  vfs_args "$m"
  # rclone's NFS server has no lock service, so locks (and with them file tags, and Photoshop Export) need
  # -o locallocks. macOS then stores tags in "._" files; only our own rclone (version …-jm, see docs/rclone-build.md)
  # keeps those off the drive. With any other rclone the option stays off. Locks count on this Mac only.
  nfs_opts=(); case "$("$RCLONE" version 2>/dev/null | head -1)" in *-jm*) nfs_opts=(-o locallocks);; esac
  # rclone's NFS server remembers every file and folder macOS has asked about, up to 1 000 000 by default: on a big NAS
  # that grew to well over 1 GB (issue #7). 200 000 keeps it near 200 MB at most; an old entry dropped is only asked again.
  nfs_opts+=(--nfs-cache-handle-limit 200000)
  case "$mt" in
    nfs) "$RCLONE" nfsmount "$REMOTE" "$dir" ${nfs_opts[@]+"${nfs_opts[@]}"} "${VFS_ARGS[@]}" ${EXTRA_FLAGS:-} --volname "${VOLNAME:-GDrive-$m}" & ;;
    *) "$RCLONE" mount    "$REMOTE" "$dir" "${VFS_ARGS[@]}" ${EXTRA_FLAGS:-} --volname "${VOLNAME:-GDrive-$m}" & ;;
  esac
  pid=$!; echo "$pid" > "$RUN_DIR/$m.pid"; started=$(date +%s); self_unmount=0
  for _ in $(seq 1 60); do is_mounted && break; kill -0 "$pid" 2>/dev/null || break; sleep 0.5; done
  mounted_once=0; is_mounted && mounted_once=1
  # rclone numbers items 1, 2, 3… as it meets them, but macOS keeps the low numbers for itself (2 = "top of the disk").
  # A folder or file with such a number makes apps save into the wrong place (Photoshop Export: "Could not write the
  # file", empty files). Our rclone from -jm4 on never hands them out (docs/rclone-build.md). For an older one, reading
  # the top folder afresh 16 times uses them up; that made the first minute slow and could fail copies ("Input/output
  # error", 2026-12-16), so it is skipped whenever the rclone has the fix. Nothing is written to the drive either way.
  jmv="$("$RCLONE" version 2>/dev/null | head -1 | sed -n 's/.*-jm\([0-9][0-9]*\).*/\1/p')"
  if is_mounted && [ "$mt" = nfs ] && [ "${jmv:-0}" -lt 4 ]; then
    for _ in $(seq 1 16); do
      if [ -f "$RUN_DIR/$m.stop" ] || [ $(( $(date +%s) - started )) -gt 60 ]; then break; fi
      for call in vfs/forget vfs/refresh; do
        RCLONE_USER="$RC_USER" RCLONE_PASS="$RC_PASS" tlimit 10 "$RCLONE" rc --url "http://127.0.0.1:$port/" "$call" >/dev/null 2>&1
      done
    done
  fi
  if is_mounted && [ "${PREWARM:-1}" = 1 ]; then
    say "mounted (pid $pid) — pre-warming directory cache"
    ( RCLONE_USER="$RC_USER" RCLONE_PASS="$RC_PASS" "$RCLONE" rc --url "http://127.0.0.1:$port/" vfs/refresh recursive=true _async=true >/dev/null 2>&1 ) &
  fi
  # stop handling: watch for the stop file while rclone runs
  last=$(date +%s); next_probe=$(( last + lan_every )); probe_pid=""; strikes=0; told=0
  next_alive=$(( last + alive_every )); alive_pid=""; frozen=0; frozen_told=0
  while kill -0 "$pid" 2>/dev/null; do
    if [ -f "$RUN_DIR/$m.stop" ]; then
      say "stopping: unmounting (pending uploads stay safe in cache)"
      [ -n "$alive_pid" ] && kill "$alive_pid" 2>/dev/null
      disconnect "$pid"; break 2
    fi
    # FUSE-T bug (macos-fuse-t/fuse-t#123): the volume can unmount while rclone keeps running → restart it
    if ! is_mounted; then
      if [ "$mt" = nfs ] && [ "$mounted_once" = 1 ]; then   # it was up, now it is gone: ejected
        [ -n "$alive_pid" ] && { kill "$alive_pid" 2>/dev/null; wait "$alive_pid" 2>/dev/null; }
        eject_off "$pid"; break 2
      fi
      say "mount vanished while rclone alive — restarting rclone"; kill "$pid" 2>/dev/null; break
    fi
    # Local-network block (see env.sh): look every 2 min, and at once after the Mac slept. Two blocked looks 20 s apart.
    # Cause: macOS ties the permission to the J-MOUNT copy that started rclone; an install drops the old copy's, and this
    # supervisor outlives installs. Restarting rclone here cannot help (it stays the old copy's), so only report it in
    # run/<id>.lanblock; the running app reconnects the drive, and that new supervisor belongs to the current copy.
    now=$(date +%s)
    # the Mac slept: look for a local-network block at once; give the network 2 min before judging "does it answer"
    [ $(( now - last )) -gt 30 ] && { next_probe=$now; next_alive=$(( now + 120 )); frozen=0; }; last=$now
    if [ "$watch_lan" = 1 ] && [ -z "$probe_pid" ] && [ "$now" -ge "$next_probe" ]; then
      rm -f "$probe"; ( lan_probe > "$probe.tmp"; mv "$probe.tmp" "$probe" ) & probe_pid=$!
    fi
    if [ -n "$probe_pid" ] && ! kill -0 "$probe_pid" 2>/dev/null; then
      wait "$probe_pid" 2>/dev/null; probe_pid=""; addr="$(cat "$probe" 2>/dev/null)"; rm -f "$probe"
      if [ -z "$addr" ]; then strikes=0; told=0; rm -f "$RUN_DIR/$m.lanblock"; next_probe=$(( now + lan_every ))
      else
        strikes=$(( strikes + 1 )); next_probe=$(( now + lan_retry ))
        if [ "$strikes" -ge 2 ]; then
          next_probe=$(( now + lan_every ))
          if ! uploads_idle "$port"; then
            [ "$told" = 1 ] || say "macOS blocks rclone from $addr — not asking J-MOUNT to reconnect while files wait to upload"; told=1
          else
            [ -f "$RUN_DIR/$m.lanblock" ] || say "macOS blocks rclone from $addr (the Mac reaches it) — asking J-MOUNT to reconnect the drive"; told=1
            printf '%s\n' "$addr" > "$RUN_DIR/$m.lanblock.tmp" && mv "$RUN_DIR/$m.lanblock.tmp" "$RUN_DIR/$m.lanblock"
          fi
        fi
      fi
    fi
    # FROZEN DRIVE (2026-12-16): rclone can wait forever on one request to the server. macOS then waits on the drive
    # forever too: Finder hangs, the drive cannot be switched off, and macOS's disk service hangs for EVERY drive.
    # Each minute, ask the drive about a name that does not exist (goes through macOS's NFS client to rclone, never
    # answered from a cache). No answer within 45 s twice in a row, while a fresh rclone reaches the server (so it is not
    # an outage: a drive must stay mounted while offline), and no file waits to upload → reconnect the drive.
    if [ "$mt" = nfs ] && [ -z "$alive_pid" ] && [ "$now" -ge "$next_alive" ]; then
      rm -f "$alive"; ( tlimit "$alive_limit" stat "$dir/.jm-alive-$RANDOM$RANDOM" >/dev/null 2>&1; [ $? -le 1 ] && echo ok > "$alive" ) & alive_pid=$!
    fi
    if [ -n "$alive_pid" ] && ! kill -0 "$alive_pid" 2>/dev/null; then
      wait "$alive_pid" 2>/dev/null; alive_pid=""; next_alive=$(( now + alive_every ))
      if [ -s "$alive" ]; then frozen=0; frozen_told=0; else frozen=$(( frozen + 1 )); fi
      rm -f "$alive"
      if [ "$frozen" -ge 2 ]; then
        if cache_dirty "$m"; then
          [ "$frozen_told" = 1 ] || say "drive does not answer — files wait to upload, so not reconnecting"; frozen_told=1
        elif tlimit 30 "$RCLONE" lsf --max-depth 1 --contimeout 10s "$REMOTE" >/dev/null 2>&1; then
          say "drive stopped answering although the server answers — reconnecting it"
          self_unmount=1; disconnect "$pid"; break
        else
          [ "$frozen_told" = 1 ] || say "drive does not answer and the server cannot be reached (outage?) — waiting"; frozen_told=1
        fi
      fi
    fi
    sleep 2
  done
  [ -n "${alive_pid:-}" ] && { kill "$alive_pid" 2>/dev/null; wait "$alive_pid" 2>/dev/null; }; rm -f "$alive"
  [ -n "${probe_pid:-}" ] && { kill "$probe_pid" 2>/dev/null; wait "$probe_pid" 2>/dev/null; }; rm -f "$probe" "$probe.tmp"
  if kill -0 "$pid" 2>/dev/null; then rc="left running"; else wait "$pid"; rc=$?; fi
  # rclone ended by itself because the drive was unmounted from outside (it ends when macOS says "unmounted"): an eject
  if [ "$mt" = nfs ] && [ "$mounted_once" = 1 ] && [ "$self_unmount" = 0 ] && [ ! -f "$RUN_DIR/$m.stop" ] && ! is_mounted; then
    eject_off "$pid"; break
  fi
  ran=$(( $(date +%s) - started ))
  say "rclone exited (rc=$rc after ${ran}s) — restarting in ${backoff}s"
  [ "$ran" -gt 300 ] && backoff=5 || backoff=$(( backoff < 60 ? backoff * 2 : 60 ))
  sleep "$backoff"
done
[ -n "${probe_pid:-}" ] && kill "$probe_pid" 2>/dev/null
# keep the pid file while an rclone that would not end (files to upload) still runs: the next start ends it first
is_rclone_for "${pid:-0}" "$dir" || rm -f "$RUN_DIR/$m.pid"
chmod 555 "$dir" 2>/dev/null; rm -f "$RUN_DIR/$m.stop" "$RUN_DIR/$m.lanblock" "$RUN_DIR/$m.lanblock.tmp" "$probe" "$probe.tmp"; say "supervisor exit"
