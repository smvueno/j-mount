# J-MOUNT's rclone

J-MOUNT carries rclone built from the official source of one release, with two changes of ours (both in the
NFS server). Version string: `v1.76.1-jm2`. Build: `scripts/build-rclone.sh` (needs Go). `build-app.sh` runs it when needed.

## Where the change lives
It is not a fork: this repo holds only the change, and the build fetches rclone itself.
- `patches/rclone-new/` — files that are ours, as ordinary Go files (the code and its tests).
- `patches/rclone-appledouble.patch` — the few lines changed in rclone's own files.
- `scripts/build-rclone.sh` — the release it is built on (`TAG`, `COMMIT`).

## Why
rclone's NFS server has no lock service. Without the mount option `-o locallocks` every file lock and every
extended-attribute write fails, and some apps (Photoshop's Export / Save for Web) then cannot save onto a drive.
With the option, macOS stores those attributes in `._name` files, which stock rclone uploads: one junk file for
every copied or saved file. rclone's filter rules do not stop writes through a mount.

## What the change does (only `cmd/serve/nfs`)
- A **new** `._name` file is kept in rclone's memory. It never reaches the VFS, the cache or the remote, and is not
  listed. It behaves like a file for the Mac (read, write, rename, delete).
- A `._name` file that is **already on the drive** is an ordinary file, listed and editable, so that its folder can
  still be deleted and nothing on the drive is hidden.
- Memory is capped at 64 MB and 20000 files; the ones used longest ago are dropped first.

## Deletions
rclone keeps no list of what is deleted (a delete is not a "transfer" and is not logged). With `JM_DELETED_LOG` set
(`supervise.sh` sets `run/<id>.deleted`), our rclone writes one JSON line per file or folder removed through the mount:
`{"ts","name","size","dir"}`. A file deleted while open is renamed to `.nfs…` by macOS first; the real name is noted.
The app takes the file over into its history once it has been quiet for 5 s (`record_deletions` in main.rs): a folder
is one line, apps' temporary files and junk are left out, and so is anything that exists again (it was replaced).

## Limits
- Finder tags, comments and other extended attributes set on a drive file last only until the drive is disconnected.
  The same goes for old-style resource forks: a copy onto a drive succeeds but the fork is not kept.
- `supervise.sh` turns `-o locallocks` on only for a version ending `-jm…`. With any other rclone it stays off.
- This build has no `rclone mount` (FUSE); J-MOUNT uses `nfsmount` only.

## Updating rclone
1. `scripts/update-rclone.sh` shows our release and the newest one.
2. `scripts/update-rclone.sh v1.77.0` puts our change on it (git merges around upstream edits), runs rclone's NFS
   tests and ours, and writes the new patch, `TAG` and `COMMIT` into the repo.
3. If it cannot, it says where the work copy is. Fix it there, then `scripts/update-rclone.sh --finish v1.77.0 <dir>`.
4. `scripts/build-rclone.sh`, the save test below, `app/j-mount/build-app.sh`, commit.

### The save test (after every change to rclone)
Expected: Save, Save As and Export (Save for Web), new and over an existing file, all work; the drive ends up with one
file, byte for byte the same, and no `._` or temporary file; a folder that already holds old `._` files can be deleted;
an upload still waiting while rclone is replaced arrives intact.
How: connect a throwaway local folder as a drive through `scripts/supervise.sh`, export from Photoshop (or any app
that saves through a temporary file) into a folder three levels deep, and list that folder. Then the same on a
throwaway folder of a real cloud drive. Also try a Finder copy, a copy over an existing file, and open + Save.

Edit our own files directly in `patches/rclone-new/`. To change lines in rclone's files, edit them in a work copy and
run `--finish` on it. Raise `BUILD` in the build script when the change itself changes.

Checked 2026-12-13: a round trip on v1.76.1 changes nothing; the change applies and passes on rclone's development
branch; on v1.68.0 it stops with a conflict and leaves the repo alone.
