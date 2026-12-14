#!/bin/bash
# AI access end to end: the real `jmount` program against a debug J-MOUNT core, in a throwaway HOME.
#   bash scripts/tests/ai.sh
# Needs Go-free pieces only: cargo, and the rclone in the real data folder (READ only, linked into the sandbox).
# Adds a drive (a local `rclone serve sftp`), connects it (a real NFS mount inside the sandbox), writes a file, sees it
# uploaded, shows removal refused while a file waits, disconnects, removes; at level "ask" an add waits for the user.
# Touches no drive of the user, never ~/Mounts, never the Keychain. Stops everything it started.
set -u
HERE="$(cd "$(dirname "$0")" && pwd)"
APP="$HERE/../../app/j-mount"
RCLONE="${JM_REAL_RCLONE:-$HOME/Library/Application Support/j-mount/bin/rclone}"
[ -x "$RCLONE" ] || { echo "need $RCLONE"; exit 1; }
( cd "$APP/cli" && cargo build -q ) || { echo "FAIL: jmount does not build"; exit 1; }
CLI="$(cd "$APP/cli/target/debug" && pwd)/jmount"
cd "$APP/src-tauri" || exit 1
# the unit tests of the program itself
( cd "$APP/cli" && cargo test -q 2>&1 | grep -E "test result|FAILED" )
JM_RCLONE="$RCLONE" JM_AI_E2E_CLI="$CLI" cargo test -q aichan::tests::e2e_flow -- --ignored --nocapture --test-threads=1 2>&1 | tail -40
rc=${PIPESTATUS[0]}
# nothing of the sandbox may stay behind
left="$(pgrep -f 'jm-ai-flow' | wc -l | tr -d ' ')"
mounted="$(mount | grep -c 'jm-ai-flow')"
[ "$left" = 0 ] && [ "$mounted" = 0 ] || { echo "FAIL: $left process(es) / $mounted mount(s) of the sandbox left"; rc=1; }
[ "$rc" = 0 ] && echo "ai.sh: passed" || echo "ai.sh: FAILED"
exit "$rc"
