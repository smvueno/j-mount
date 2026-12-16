# J-MOUNT's rclone

J-MOUNT carries rclone built from the official source of one release, with four changes of ours: two in the NFS
server (`._` files, deletions), one in `nfsmount` (each drive's own server name) and one in `vfs` (no low file ids).
Version string: `v1.76.1-jm4`.
Build: `scripts/build-rclone.sh` (needs Go). `build-app.sh` runs it when needed.

## Where the change lives
It is not a fork: this repo holds only the change, and the build fetches rclone itself.
- `patches/rclone-new/` — files that are ours, as ordinary Go files (the code and its tests).
- `patches/rclone-appledouble.patch` — the few lines changed in rclone's own files (the name is historical: it also
  holds the one line that hooks the named mount into `cmd/nfsmount/nfsmount.go`).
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

## Each drive's own server name (`cmd/nfsmount`, 2026-12-16)
Why: rclone mounts with `mount localhost:/ <dir>`, so every J-MOUNT drive had the same source `localhost:/`. Finder
takes a volume's identity from it (remount URL `nfs://localhost/`): sidebar favourites mixed drives up, showed the
wrong icon, came twice, and a favourite of a drive that was off opened another drive. Mountain Duck avoids this by
mounting with mount(2) itself under a name per drive; we do the same.

What (user's choice "V2", 2026-12-16, after trying six namings in Finder): with `JM_NFS_MNTFROM` set
(`supervise.sh` and `scripts/mount.sh` set `"J-MOUNT:/<drive folder name>"`), `nfsmount` on macOS asks its own NFS
server for the root file handle (MOUNT call over TCP, 10 s limit) and mounts with mount(2): source
`J-MOUNT:/<name>`, remount URL `nfs://J-MOUNT/<name>`. Finder lists ONE server "J-MOUNT" under Locations with every
drive in it (a requirement, user 2026-12-16), and each drive has its own identity. The path is only a name: what is
mounted is still the top of what rclone serves. The options are what the `mount` command passes today (tcp, port,
mountport, `locallocks` when given; nodev, nosuid) plus the handle, NFS v3 and "call UMNT on unmount" (rclone ends when
the drive is unmounted, as before). `nfsstat -m` is identical except `sec=sys` instead of `sec=none:sys` and
`proto=tcp` (IPv4 only, which is where rclone listens).
The name: split at the first `:`. Server part: `/` `@` become `-`, `[` `]` become `(` `)`. Path parts: `:` becomes `-`.
Control characters are dropped; spaces and Japanese (also decomposed, NFD) stay. `J-MOUNT:/<name>` is kept within 89
bytes (MNAMELEN 90): a longer name is cut on a whole character, never between a letter and its accent, and ends in `…`.
Fallback: if anything fails (no handle, mount(2) refused, a mount option other than `locallocks`, `--sudo`, not
macOS), rclone logs one line, `J-MOUNT: named NFS mount failed, using the mount command instead: <why>`, and mounts
the old way (`localhost:/`). A drive always mounts. Success logs `J-MOUNT: mounted "<dir>" as "J-MOUNT:/<name>"`.
`JM_NFS_NAMED_FAIL=1` forces the fallback (tests only).
Unchanged: unmounting (env.sh `unmount_dir`; rclone's own clean-up), and every check whether a folder is mounted is
a whole-path match on the `on <folder>` part (`is_mount_point`, `in_mount_table`), never the source.
Code: `patches/rclone-new/cmd/nfsmount/jmname*.go` (+ tests `TestJM*`). Do not run rclone's own `go test
./cmd/nfsmount/` on this Mac: its TestMount mounts for real and unmounts with diskutil; the scripts run `-run '^TestJM'`.
Plan and results: docs/plans/2026-12-16-named-nfs-mounts.md.

## No low file ids (`vfs/vfs.go`, -jm4, 2026-12-16)
rclone numbers files and folders 1, 2, 3… (the NFS "file id"). macOS keeps 2-15 for itself (HFS+ catalog ids below
16; 2 = the top of a disk): an item with such an id makes apps that work by id go wrong (Photoshop's Export created
its temporary file at `/`, 2026-12-13). `newInode()` now never hands out 2-15: the root keeps 1, the next item gets 16.
Before, supervise.sh used the low ids up after mounting with 16 rounds of `vfs/forget` + `vfs/refresh`. Those rounds made
a Google drive's first Finder open slow (6.6-7.4 s instead of under 1.5 s on the test drive, 25 s on a big shared drive)
and broke copies in that minute: a forget while a file is created leaves it in an orphaned folder record ("Error
applying attributes", "Input/output error", a 0-byte file on Drive). supervise.sh skips the rounds for `-jm4` and
later (version check, like `locallocks`); with an older rclone it still runs them. Tests: `go test ./vfs/ -run
'^TestJM'` (no id 2-15, also with many at once; a new file gets 16 or more), `scripts/tests/save.sh` (every item on a
fresh drive has id 16 or more, the top 1).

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
Scripted part first: `JM_RCLONE=bin/rclone-jm bash scripts/tests/save.sh` (sandbox, ~2 min: server name, file ids,
temp-file saves, a tagged copy, locks, attributes, nothing extra on the server, eject, the fallback). Then by hand:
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
