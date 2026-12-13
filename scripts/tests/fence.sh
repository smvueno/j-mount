#!/bin/bash
# assert_fence: only Google (PROVIDER unset or "drive") is held to its root_folder_id. Throwaway home, stub rclone.
#   bash scripts/tests/fence.sh      -> "fence: 8 passed"
set -u
HERE="$(cd "$(dirname "$0")" && pwd)"
T="$(mktemp -d "${TMPDIR:-/tmp}/jm-fence.XXXXXX")"; trap 'rm -rf "$T"' EXIT
printf '#!/bin/bash\n[ -n "${STUB_ID:-}" ] && echo "root_folder_id = $STUB_ID"\nexit 0\n' > "$T/rclone"; chmod +x "$T/rclone"
pass=0; fail=0
# "Never set" (no env, no config/test-fence-id) must fail closed for drive; an explicitly empty value is the app saying "whole drive".
# check <name> <want rc> <PROVIDER or -> <expected id> <id the remote reports>
check() {
  local rc
  ( export HOME="$T" JM_DATA_DIR="$T/data" JM_MOUNTS_DIR="$T/mounts" STUB_ID="$5"; unset PROVIDER EXPECTED_ROOT_FOLDER_ID; [ "$3" = - ] || export PROVIDER="$3"
    [ "$4" = UNSET ] || export EXPECTED_ROOT_FOLDER_ID="$4"   # UNSET = neither env nor config/test-fence-id
    source "$HERE/../env.sh"; RCLONE="$T/rclone"; REMOTE_NAME=r; REMOTE="r:"
    assert_fence >/dev/null 2>&1 )
  rc=$?
  if [ "$rc" = "$2" ]; then pass=$((pass+1)); else fail=$((fail+1)); echo "FAIL: $1 (rc $rc, wanted $2)"; fi
}
check "no type, same id"          0 -     abc abc
check "no type, other id"         1 -     abc xyz
check "drive, whole drive, empty" 0 drive ""  ""
check "drive, whole drive, got x" 1 drive ""  x
check "drive, id never set, empty" 1 drive UNSET ""
check "drive, id never set, got x" 1 drive UNSET x
check "sftp, id never set"        0 sftp  UNSET ""
check "sftp, no id"               0 sftp  abc ""
echo "fence: $pass passed"; [ "$fail" = 0 ]
