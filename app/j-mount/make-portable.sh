#!/bin/bash
# Make a copy of J-MOUNT for another Mac: dist/J-MOUNT.zip. Run build-app.sh first (this packs what it built).
# Signed ad-hoc ("-"): the local developer certificate means nothing on another Mac, and an untrusted certificate
# can make macOS refuse the Finder extension. Ad-hoc is accepted after "Open Anyway" in Privacy & Security.
set -e
cd "$(dirname "$0")"
SRC=src-tauri/target/release/bundle/macos/J-MOUNT.app
[ -d "$SRC/Contents/PlugIns/JMountFinder.appex" ] || { echo "run ./build-app.sh first"; exit 1; }
rm -rf dist; mkdir -p dist
cp -R "$SRC" dist/
APP=dist/J-MOUNT.app
# remove the builder's signature first: signing over it ad hoc leaves the old certificate (its name) in the files
for f in "$APP/Contents/Resources/bin/rclone" "$APP/Contents/Resources/bin/jm-fileinfo" \
         "$APP/Contents/PlugIns/JMountFinder.appex/Contents/MacOS/JMountFinder" "$APP/Contents/MacOS/j-mount" \
         "$APP/Contents/Helpers/J-MOUNT Disks.app/Contents/PlugIns/JMountDisks.appex/Contents/MacOS/JMountDisks" \
         "$APP/Contents/Helpers/J-MOUNT Disks.app/Contents/MacOS/J-MOUNT Disks" \
         "$APP/Contents/MacOS/jmount"; do
  codesign --remove-signature "$f"
done
codesign --force -s - "$APP/Contents/Resources/bin/rclone"
codesign --force -s - "$APP/Contents/Resources/bin/jm-fileinfo"
codesign --force -s - "$APP/Contents/MacOS/jmount"
codesign --force -s - --entitlements finder/ext.entitlements "$APP/Contents/PlugIns/JMountFinder.appex"
codesign --force -s - --entitlements finder/ext.entitlements "$APP/Contents/Helpers/J-MOUNT Disks.app/Contents/PlugIns/JMountDisks.appex"
codesign --force -s - "$APP/Contents/Helpers/J-MOUNT Disks.app"
codesign --force -s - "$APP"
codesign --verify --deep --strict "$APP"
(cd dist && ditto -c -k --keepParent J-MOUNT.app J-MOUNT.zip)
ls -lh dist/J-MOUNT.zip | awk '{print "made dist/J-MOUNT.zip (" $5 ")"}'
