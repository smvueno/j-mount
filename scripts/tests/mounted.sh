#!/bin/bash
# is_mount_point: the whole folder path must match, as plain text. Throwaway home, a made-up `mount` table.
#   bash scripts/tests/mounted.sh      -> "mounted: 19 passed"
set -u
HERE="$(cd "$(dirname "$0")" && pwd)"
T="$(mktemp -d "${TMPDIR:-/tmp}/jm-mounted.XXXXXX")"; trap 'rm -rf "$T"' EXIT
export HOME="$T" JM_DATA_DIR="$T/data" JM_MOUNTS_DIR="$T/mounts"
source "$HERE/../env.sh"
M=/Users/x/Mounts
mount() {
  echo "/dev/disk3s1s1 on / (apfs, sealed, local, read-only, journaled)"
  echo "localhost:/ on $M/Drive 2 (nfs, nodev, nosuid, mounted by x)"
  echo "localhost:/ on $M/Photos (NAS) (nfs, nodev, nosuid, mounted by x)"
  echo "localhost:/ on $M/[Client] Files (nfs, nodev, nosuid, mounted by x)"
  echo "localhost:/ on $M/a.b (nfs, nodev, nosuid, mounted by x)"
  # since 2026-12-16 each drive has its own name (docs/rclone-build.md): "J-MOUNT:/<name>"
  echo "J-MOUNT:/Share on $M/Share (nfs, nodev, nosuid, mounted by x)"
  echo "J-MOUNT:/Pics (NAS) on $M/Pics (NAS) (nfs, nodev, nosuid, mounted by x)"
  echo "J-MOUNT:/X (J-MOUNT) on $M/X (J-MOUNT) (nfs, nodev, nosuid, mounted by x)"
  echo "J-MOUNT:/写真ガ on $M/写真ガ (nfs, nodev, nosuid, mounted by x)"
}
pass=0; fail=0
# check <want rc> <folder>
check() {
  local rc=0; is_mount_point "$2" || rc=1
  if [ "$rc" = "$1" ]; then pass=$((pass+1)); else fail=$((fail+1)); echo "FAIL: '$2' (rc $rc, wanted $1)"; fi
}
check 0 "$M/Drive 2"
check 1 "$M/Drive"            # only "Drive 2" is mounted
check 0 "$M/Photos (NAS)"
check 1 "$M/Photos"
check 0 "$M/[Client] Files"   # not a pattern
check 1 "$M/C Files"
check 0 "$M/a.b"
check 1 "$M/axb"              # "." is a dot, not "any character"
check 1 ""
check 0 "$M/Share"
check 1 "$M/Shar"
check 0 "$M/Pics (NAS)"
check 1 "$M/Pics"
check 0 "$M/X (J-MOUNT)"
check 1 "$M/X"
check 1 "J-MOUNT:/Share"         # the source is not a folder
check 1 "/Share"
check 0 "$M/写真ガ"           # Japanese, decomposed (as macOS file names can be)
check 1 "$M/写真ガ 2"
echo "mounted: $pass passed"; [ "$fail" = 0 ]
