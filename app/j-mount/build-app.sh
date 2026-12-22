#!/bin/bash
# Build J-MOUNT.app (Tauri, release) + embed the Finder extension, sign ad-hoc, install to /Applications.
set -e
# Signing identity: set SIGN_ID to the name of a code-signing certificate in your Keychain. A stable identity makes macOS remember
# permissions across rebuilds. Unset, or not found: ad-hoc signature "-" (changes every build).
SIGN_ID="${SIGN_ID:--}"
[ "$SIGN_ID" = "-" ] || security find-identity -v -p codesigning | grep -qF "\"$SIGN_ID\"" || SIGN_ID="-"
cd "$(dirname "$0")"
# keep this Mac's home folder name out of the binary (it is handed to other people)
export RUSTFLAGS="--remap-path-prefix=$HOME=/home"
npx --yes @tauri-apps/cli@2 build 2>&1 | grep -E "error|Finished|Bundling" || true
APP=src-tauri/target/release/bundle/macos/J-MOUNT.app
EXT="$APP/Contents/PlugIns/JMountFinder.appex"
mkdir -p "$EXT/Contents/MacOS" "$EXT/Contents/Resources"
swiftc -O -module-name JMountFinder -application-extension -framework Cocoa -framework FinderSync \
  -Xlinker -e -Xlinker _NSExtensionMain finder/FinderSync.swift -o "$EXT/Contents/MacOS/JMountFinder"
cp finder/Info.plist "$EXT/Contents/Info.plist"
cp finder/menuicon-dark.png finder/menuicon-light.png "$EXT/Contents/Resources/"
# the same extension a second time, for external disks. Finder takes the sidebar symbol from the app an extension sits
# in, so this one sits in its own tiny helper app that names the standard disk symbol (docs/finder.md rule 9).
HELP="$APP/Contents/Helpers/J-MOUNT Disks.app"
EXTD="$HELP/Contents/PlugIns/JMountDisks.appex"
mkdir -p "$HELP/Contents/MacOS" "$EXTD/Contents/MacOS" "$EXTD/Contents/Resources"
cp finder/Info-disks-app.plist "$HELP/Contents/Info.plist"
echo 'int main(void){return 0;}' | clang -x c - -O -target arm64-apple-macos14.0 -o "$HELP/Contents/MacOS/J-MOUNT Disks"
swiftc -O -D DISKS -module-name JMountDisks -application-extension -framework Cocoa -framework FinderSync \
  -Xlinker -e -Xlinker _NSExtensionMain finder/FinderSync.swift -o "$EXTD/Contents/MacOS/JMountDisks"
cp finder/Info-disks.plist "$EXTD/Contents/Info.plist"
cp finder/menuicon-dark.png finder/menuicon-light.png "$EXTD/Contents/Resources/"
# Everything the app needs at run time travels inside it (see res() in main.rs): no dependency on this repo folder.
RES="$APP/Contents/Resources"
mkdir -p "$RES/scripts"
cp ../../scripts/env.sh ../../scripts/supervise.sh ../../scripts/filters.txt "$RES/scripts/"
# licence texts travel with the binaries (rclone is inside the app)
cp ../../LICENSE ../../THIRD-PARTY-NOTICES.md "$RES/"
# the sidebar symbol (a custom SF Symbol named in src-tauri/Info.plist) is compiled into Assets.car
ACT=$(mktemp -d); xcrun actool assets/Assets.xcassets --compile "$ACT" --platform macosx --minimum-deployment-target 14.0 --output-partial-info-plist "$ACT/p.plist" >/dev/null 2>&1; cp "$ACT/Assets.car" "$RES/Assets.car"; rm -rf "$ACT"
# rclone travels inside the app too; the app copies it into its data folder (ensure_rclone)
# source: JM_RCLONE_SRC (path to an rclone binary), else our own build, made again when the patch or its script changed
RC="${JM_RCLONE_SRC:-../../bin/rclone-jm}"
if [ -z "${JM_RCLONE_SRC:-}" ] && { [ ! -x "$RC" ] || [ -n "$(find ../../patches ../../scripts/build-rclone.sh -newer "$RC")" ]; }; then ../../scripts/build-rclone.sh "$RC"; fi
mkdir -p "$RES/bin"; cp "$RC" "$RES/bin/rclone"
# the small program that reads capture dates and so on (also kept in the repo's bin/ for the debug build and the tests)
mkdir -p ../../bin; swiftc -O -target arm64-apple-macos14.0 -suppress-warnings fileinfo/main.swift -o ../../bin/jm-fileinfo
cp ../../bin/jm-fileinfo "$RES/bin/jm-fileinfo"; codesign --force -s "$SIGN_ID" "$RES/bin/jm-fileinfo"
# the small command-line helper jmount (own crate in cli/): it sits beside the app's executable in Contents/MacOS
(cd cli && cargo build --release --quiet)
cp cli/target/release/jmount "$APP/Contents/MacOS/jmount"; codesign --force -s "$SIGN_ID" "$APP/Contents/MacOS/jmount"
codesign --force -s "$SIGN_ID" --entitlements finder/ext.entitlements "$EXT"
codesign --force -s "$SIGN_ID" --entitlements finder/ext.entitlements "$EXTD"
codesign --force -s "$SIGN_ID" "$HELP"
codesign --force -s "$SIGN_ID" "$APP"
# JM_NO_INSTALL=1: stop here, leaving the app in the build folder (the running J-MOUNT and /Applications are not touched)
if [ -n "${JM_NO_INSTALL:-}" ]; then echo "built (not installed): app/j-mount/$APP"; exit 0; fi
pkill -f "J-MOUNT.app/Contents/MacOS" || true; sleep 1
rm -rf /Applications/J-MOUNT.app && cp -R "$APP" /Applications/
pluginkit -a /Applications/J-MOUNT.app/Contents/PlugIns/JMountFinder.appex
sleep 2; pluginkit -a /Applications/J-MOUNT.app/Contents/PlugIns/JMountFinder.appex; pluginkit -e use -i com.jmount.app.finder || true
# The extension inside the helper app is only accepted once macOS knows the helper app, and that takes a moment
# (pluginkit -a straight after lsregister is dropped again). The app repeats this at its start (heal_finder_ext).
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "/Applications/J-MOUNT.app/Contents/Helpers/J-MOUNT Disks.app" || true
sleep 3
pluginkit -a "/Applications/J-MOUNT.app/Contents/Helpers/J-MOUNT Disks.app/Contents/PlugIns/JMountDisks.appex"; pluginkit -e use -i com.jmount.app.disks || true
open /Applications/J-MOUNT.app
echo "installed"
