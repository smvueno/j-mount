#!/bin/bash
# SAFE cache removal for one method:  scripts/cache-clear.sh A
#
# The VFS cache is NOT just a cache: files written to a mount live ONLY in cache/<M>/vfs
# until rclone has uploaded them ("dirty" files). If rclone stops before uploading them
# (unmount, crash, shutdown), they are uploaded the next time the SAME method starts with
# the SAME --cache-dir and remote. Deleting the cache in that state = permanent file loss.
#
# This script refuses unless: the method is down AND no cached file is marked dirty.
set -u
source "$(dirname "$0")/env.sh"
m="${1:?usage: $0 A|B|<mount id>}"
dir="$CACHE_DIR/$m"
[ -d "$dir" ] || { echo "no cache for $m"; exit 0; }
if mount | grep -q " on $(method_dir "$m") "; then echo "REFUSING: $m is mounted"; exit 1; fi
if [ -f "$RUN_DIR/$m.pid" ] && kill -0 "$(cat "$RUN_DIR/$m.pid")" 2>/dev/null; then
  echo "REFUSING: rclone for $m still running"; exit 1; fi
dirty=$(grep -rl '"Dirty": *true' "$dir/vfsMeta" 2>/dev/null)
if [ -n "$dirty" ]; then
  echo "REFUSING: these files were never uploaded (dirty) — mount $m again and let them upload first:"
  echo "$dirty" | sed "s|$dir/vfsMeta/||"
  exit 1
fi
rm -rf "$dir" && echo "cache for $m removed (no un-uploaded files)"
