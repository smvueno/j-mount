#!/bin/bash
# Run this YOURSELF in Terminal.app (not through an agent):
#   bash scripts/setup-remote.sh <test-folder-id> [shared-drive-id]
# (without arguments it asks for them)
#
# It:
#  1. asks for your Google OAuth client ID + secret (hidden input, never shown or logged)
#  2. writes them ONLY into the project config  config/rclone.conf  (chmod 600)
#     — nothing goes into your personal ~/.config/rclone/rclone.conf, shell history, or process list
#  3. opens your browser for the Google login (log in with the Google account that can see the test folder)
#  4. verifies the remote only sees the test folder, and saves its id as the fence in config/test-fence-id
#  5. optionally installs FUSE-T (asks for your Mac password via sudo)
set -euo pipefail
source "$(dirname "$0")/env.sh"

ROOT_FOLDER_ID="${1:-}"      # the test folder: the safety fence
SHARED_DRIVE_ID="${2:-}"     # optional: the shared drive that holds the test folder
if [ -z "$ROOT_FOLDER_ID" ]; then
  read -r -p "Google Drive folder id of the test folder: " ROOT_FOLDER_ID
  read -r -p "Shared drive id that holds it (empty if it is in My Drive): " SHARED_DRIVE_ID
fi
[ -n "$ROOT_FOLDER_ID" ] || { echo "A test folder id is required (it is the safety fence)." >&2; exit 1; }

mkdir -p "$CONFIG_DIR"; chmod 700 "$CONFIG_DIR"
touch "$RCLONE_CONFIG"; chmod 600 "$RCLONE_CONFIG"
# This script writes the sign-in as plain text. An encrypted file (J-MOUNT's Keychain safe) must never get plain text appended.
if [ "$(head -n 1 "$RCLONE_CONFIG")" = "# Encrypted rclone configuration File" ]; then
  echo "The sign-ins are encrypted (Keychain safe), so this script cannot write into them." >&2
  echo "Add the drive in J-MOUNT (Add a drive), or use a separate RCLONE_CONFIG file for this test remote." >&2
  exit 1
fi

if "$RCLONE" listremotes | grep -qx "${REMOTE_NAME}:"; then
  read -r -p "Remote '$REMOTE_NAME' already exists. Replace it? [y/N] " a
  [[ "$a" =~ ^[Yy]$ ]] || { echo "Keeping existing remote."; exit 0; }
  "$RCLONE" config delete "$REMOTE_NAME"
fi

echo "Paste your Google OAuth credentials (input is hidden; press Enter after each)."
read -r -s -p "Client ID: " CID; echo
read -r -s -p "Client secret: " CSECRET; echo
[ -n "$CID" ] && [ -n "$CSECRET" ] || { echo "Both values are required."; exit 1; }
case "$CID" in *.apps.googleusercontent.com) ;; *) echo "Warning: client ID usually ends in .apps.googleusercontent.com";; esac

# Write the section directly (keeps secrets out of argv / `ps`).
{
  echo ""
  echo "[$REMOTE_NAME]"
  echo "type = drive"
  echo "client_id = $CID"
  echo "client_secret = $CSECRET"
  echo "scope = drive"
  [ -z "$SHARED_DRIVE_ID" ] || echo "team_drive = $SHARED_DRIVE_ID"
  echo "root_folder_id = $ROOT_FOLDER_ID"
} >> "$RCLONE_CONFIG"
unset CID CSECRET

echo
echo "Now the Google login. When asked 'Use web browser to automatically authenticate?' answer: y"
echo "Log in with the Google account that can see the test folder."
echo "If asked 'Configure this as a Shared Drive?', answer: n (it's already set)."
"$RCLONE" config reconnect "${REMOTE_NAME}:"
# reconnect can wipe root_folder_id — always restore the fence afterwards
"$RCLONE" config update "$REMOTE_NAME" root_folder_id "$ROOT_FOLDER_ID" ${SHARED_DRIVE_ID:+team_drive "$SHARED_DRIVE_ID"} --non-interactive >/dev/null
# the fence the other scripts check (env.sh, assert_fence)
(umask 077; printf '%s\n' "$ROOT_FOLDER_ID" > "$CONFIG_DIR/test-fence-id"); chmod 600 "$CONFIG_DIR/test-fence-id"

echo
echo "== Verifying =="
"$RCLONE" about "${REMOTE_NAME}:" >/dev/null && echo "auth OK"
echo "Contents of the remote root (should be the test folder contents, possibly empty):"
"$RCLONE" lsf "${REMOTE_NAME}:" --max-depth 1 | head -20
echo "(done)"

echo
read -r -p "Install FUSE-T now (needs your Mac password)? [y/N] " a
if [[ "$a" =~ ^[Yy]$ ]]; then
  brew install --cask macos-fuse-t/cask/fuse-t
  ls -la /usr/local/lib/libfuse-t.dylib && echo "FUSE-T installed."
fi
echo
echo "All set. Tell the agent: 'setup done'."
