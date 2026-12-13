#!/bin/bash
# Draw all J-MOUNT icons again. Only needed after changing make-icons.js; commit the result. build-app.sh uses the
# finished icons as they are. icon.png is the drawn 1024 px original: the smaller sizes are made from it, never over it.
set -e
cd "$(dirname "$0")"
osascript -l JavaScript make-icons.js
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
npx --yes @tauri-apps/cli@2 icon src-tauri/icons/icon.png -o "$T" >/dev/null 2>&1
rm -rf "$T/icon.png" "$T/android" "$T/ios"
cp "$T"/* src-tauri/icons/
echo "icons made"
