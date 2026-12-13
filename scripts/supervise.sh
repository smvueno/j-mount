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
m="${1:-B}"; dir="${MOUNT_DIR:-$(method_dir "$m")}"; port="${RC_PORT:-$(method_port "$m")}"
log="$LOG_DIR/supervise-$m.log"; mkdir -p "$LOG_DIR" "$RUN_DIR" "$dir" "$CACHE_DIR/$m"
# keep the supervisor's own log small: past 1 MB, keep only the newest 2000 lines
if [ "$(stat -f %z "$log" 2>/dev/null || echo 0)" -gt 1048576 ]; then tail -n 2000 "$log" > "$log.tmp" && mv "$log.tmp" "$log"; fi
say() { echo "$(date '+%F %T') $*" | tee -a "$log"; }
is_mounted(){ is_mount_point "$dir"; }
rm -f "$RUN_DIR/$m.stop"
export JM_DELETED_LOG="$RUN_DIR/$m.deleted"   # our rclone notes deletions there, J-MOUNT reads them into its history
backoff=5

while true; do
  [ -f "$RUN_DIR/$m.stop" ] && { say "stop requested"; break; }
  assert_fence >>"$log" 2>&1 || { say "fence check failed — not mounting"; sleep 60; continue; }
  if is_mounted; then say "stale mount found — force-unmounting"; diskutil unmount force "$dir" >/dev/null 2>&1 || umount -f "$dir"; sleep 1; fi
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
  case "$mt" in
    nfs) "$RCLONE" nfsmount "$REMOTE" "$dir" ${nfs_opts[@]+"${nfs_opts[@]}"} "${VFS_ARGS[@]}" ${EXTRA_FLAGS:-} --volname "${VOLNAME:-GDrive-$m}" & ;;
    *) "$RCLONE" mount    "$REMOTE" "$dir" "${VFS_ARGS[@]}" ${EXTRA_FLAGS:-} --volname "${VOLNAME:-GDrive-$m}" & ;;
  esac
  pid=$!; echo "$pid" > "$RUN_DIR/$m.pid"; started=$(date +%s)
  for _ in $(seq 1 60); do is_mounted && break; kill -0 "$pid" 2>/dev/null || break; sleep 0.5; done
  # rclone numbers items 1, 2, 3… as it meets them, but macOS keeps the low numbers for itself (2 = "top of the disk").
  # A folder or file with such a number makes apps save into the wrong place (Photoshop Export: "Could not write the
  # file", empty files). Reading the top folder afresh 16 times uses those numbers up. Nothing is written to the drive.
  if is_mounted && [ "$mt" = nfs ]; then
    for _ in $(seq 1 16); do
      if [ -f "$RUN_DIR/$m.stop" ] || [ $(( $(date +%s) - started )) -gt 60 ]; then break; fi
      for call in vfs/forget vfs/refresh; do
        RCLONE_USER="$RC_USER" RCLONE_PASS="$RC_PASS" "$RCLONE" rc --url "http://127.0.0.1:$port/" "$call" >/dev/null 2>&1
      done
    done
  fi
  if is_mounted && [ "${PREWARM:-1}" = 1 ]; then
    say "mounted (pid $pid) — pre-warming directory cache"
    ( RCLONE_USER="$RC_USER" RCLONE_PASS="$RC_PASS" "$RCLONE" rc --url "http://127.0.0.1:$port/" vfs/refresh recursive=true _async=true >/dev/null 2>&1 ) &
  fi
  # stop handling: watch for the stop file while rclone runs
  while kill -0 "$pid" 2>/dev/null; do
    if [ -f "$RUN_DIR/$m.stop" ]; then
      say "stopping: unmounting (pending uploads stay safe in cache)"
      umount "$dir" 2>/dev/null || diskutil unmount "$dir" >/dev/null 2>&1; kill "$pid" 2>/dev/null; wait "$pid"; break 2
    fi
    # FUSE-T bug (macos-fuse-t/fuse-t#123): the volume can unmount while rclone keeps running → restart it
    if ! is_mounted; then say "mount vanished while rclone alive — restarting rclone"; kill "$pid" 2>/dev/null; break; fi
    sleep 2
  done
  wait "$pid"; rc=$?
  ran=$(( $(date +%s) - started ))
  say "rclone exited (rc=$rc after ${ran}s) — restarting in ${backoff}s"
  [ "$ran" -gt 300 ] && backoff=5 || backoff=$(( backoff < 60 ? backoff * 2 : 60 ))
  sleep "$backoff"
done
chmod 555 "$dir" 2>/dev/null; rm -f "$RUN_DIR/$m.pid" "$RUN_DIR/$m.stop"; say "supervisor exit"
