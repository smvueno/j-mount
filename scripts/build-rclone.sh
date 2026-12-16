#!/bin/bash
# Builds J-MOUNT's own rclone: the official source of one release, plus our own files in patches/rclone-new/, plus the
# few lines changed in rclone's files (patches/rclone-appledouble.patch). It keeps macOS's "._" files on this Mac and
# gives each drive its own NFS server name and no low file ids, see docs/rclone-build.md. Needs Go and the Xcode command line tools.
# To move to a newer rclone: scripts/update-rclone.sh
#   scripts/build-rclone.sh [output file]      default: bin/rclone-jm in this repo (not in git)
set -eu
TAG=v1.76.1
COMMIT=90b51bb9bccc1df9ab0edb9524b30345315ab00b   # what TAG pointed at when the patch was written
BUILD=jm4                      # raise when the patch changes; supervise.sh looks for "-jm"
REPO="$(cd "$(dirname "$0")/.." && pwd)"
OUT="${1:-$REPO/bin/rclone-jm}"
case "$OUT" in /*) ;; *) OUT="$PWD/$OUT";; esac   # the build runs in a temporary folder: a relative path would end up there
WORK="$(mktemp -d)"; trap 'rm -rf "$WORK"' EXIT
git clone --quiet --depth 1 --branch "$TAG" -c advice.detachedHead=false https://github.com/rclone/rclone.git "$WORK/src"
cd "$WORK/src"
[ "$(git rev-parse HEAD)" = "$COMMIT" ] || { echo "rclone tag $TAG is not the expected commit, not building" >&2; exit 1; }
cp -R "$REPO/patches/rclone-new/." .
git apply "$REPO/patches/rclone-appledouble.patch"
go test ./cmd/serve/nfs/
go test ./vfs/ -run '^TestJM'           # low file ids (vfs.go)
go test ./cmd/nfsmount/ -run '^TestJM'   # ours only: rclone's own nfsmount test mounts for real (and unmounts with diskutil)
mkdir -p "$(dirname "$OUT")"
# cgo stays on so that .local server names resolve as in the official build
CGO_ENABLED=1 go build -trimpath -ldflags "-s -w -X github.com/rclone/rclone/fs.Version=$TAG-$BUILD" -o "$OUT" .
"$OUT" version | head -1
