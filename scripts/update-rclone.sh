#!/bin/bash
# Moves J-MOUNT's change to rclone onto another rclone release. The change is patches/rclone-new/ (our own files) and
# patches/rclone-appledouble.patch (the few lines changed in rclone's files). See docs/rclone-build.md.
#   scripts/update-rclone.sh                       which release we are on and which is the newest
#   scripts/update-rclone.sh v1.77.0               apply our change to it, test, write the result into this repo
#   scripts/update-rclone.sh --finish v1.77.0 DIR  after fixing by hand, in DIR, what did not apply or pass
set -eu
REPO="$(cd "$(dirname "$0")/.." && pwd)"
URL=https://github.com/rclone/rclone.git
BUILD="$REPO/scripts/build-rclone.sh"
PATCH="$REPO/patches/rclone-appledouble.patch"
NEWFILES="$REPO/patches/rclone-new"
OLD="$(sed -n 's/^TAG=\([^ ]*\).*/\1/p' "$BUILD")"

if [ $# -eq 0 ]; then
  newest="$(git ls-remote --tags --refs "$URL" 'v*' | sed 's|.*refs/tags/||' | grep -E '^v[0-9]+\.[0-9]+\.[0-9]+$' | sort -V | tail -1)"
  echo "ours: $OLD   newest release: $newest"; exit 0
fi

if [ "$1" = --finish ]; then NEW="$2"; SRC="$3"; else NEW="$1"; SRC="$(mktemp -d)/src"; fi
stop() { echo; echo "$1"; echo "Fix it in $SRC, then run:  scripts/update-rclone.sh --finish $NEW $SRC"; exit 1; }

if [ "$1" != --finish ]; then
  git clone --quiet --depth 1 --branch "$NEW" -c advice.detachedHead=false "$URL" "$SRC"
  cd "$SRC"
  git fetch --quiet --depth 1 origin "refs/tags/$OLD:refs/tags/$OLD"   # the files our change was made against
  cp -R "$NEWFILES/." .
  git apply --3way "$PATCH" || stop "Our change does not fit $NEW as it is (look for <<<<<<< marks)."
fi
cd "$SRC"
go test ./cmd/serve/nfs/ || stop "The tests (rclone's NFS tests and ours) fail on $NEW."
go test ./vfs/ -run '^TestJM' || stop "Our file-id tests fail on $NEW."
go test ./cmd/nfsmount/ -run '^TestJM' || stop "Our named-mount tests fail on $NEW."   # not rclone's own: it mounts for real

git diff HEAD > "$PATCH"      # HEAD is the new release; our own files are untracked, so they are not in here
(cd "$NEWFILES" && find . -type f) | while read -r f; do cp "$f" "$NEWFILES/$f"; done
sed -i '' -e "s/^TAG=.*/TAG=$NEW/" -e "s/^COMMIT=[0-9a-f]*/COMMIT=$(git rev-parse HEAD)/" "$BUILD"
echo "Moved $OLD -> $NEW. Next: scripts/build-rclone.sh, the save test (docs/rclone-build.md), build-app.sh, commit."
