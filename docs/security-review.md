# J-MOUNT security & robustness review (2026-12-11)

| # | Topic | Risk | Status |
|---|---|---|---|
| 1 | rclone control API (rc) on 127.0.0.1 had no password → any local program could read/delete files through it | High | **Fixed**: random password in config/rc.secret (600), --rc-user/--rc-pass; app + scripts use Basic auth (verified 401/200) |
| 2 | Permissions lost/stuck after updates (TCC tied to code signature) | Medium | **Fixed**: stable signing identity (`SIGN_ID`, see build-app.sh); setup guide detects real drive access (EPERM) and "Fix" = `tccutil reset` + restart |
| 3 | Google token + OAuth client secret stored in plain text in config/rclone.conf (file is 600, FileVault protects at rest) | Medium | **Built 2026-12-13, switched on by the user in App settings (safe.rs)**: rclone config encryption with the password kept in the macOS Keychain (`--password-command "security find-generic-password …"`) |
| 4 | NFS server per mount listens on 127.0.0.1 without auth → other local users/processes could mount it | Low (single-user Mac) | Accepted for now; revisit if the Mac gets multiple users |
| 5 | `jmount://` links can be triggered by any app or web page | Medium (was rated Low) | Actions only open a window/copy a link for paths **inside** a mount (validated); nothing destructive without a click. **Fixed 2026-12-13**: a shortcut link (`jmount://open`) with a path starting with `/` replaced the drive folder, so a web page could make J-MOUNT `open` any app on the Mac. Now: leading `/` dropped, `..` refused, the resolved path must stay inside the drive (links on the drive cannot lead out), and only a plain folder is opened; a file or a bundle (.app, .pkg, .workflow …, or anything with a Contents folder) is only shown selected in Finder, because `open` runs it (`open -a Finder` too) |
| 6 | App depends on the project folder (~/Mounts: scripts, bin/rclone, config) | Robustness | **Planned**: move config/cache/scripts into the app + ~/Library/Application Support/J-MOUNT |
| 7 | Logs grow forever and contain file names (A.log ~40 MB) | Privacy/disk | **Planned**: log level NOTICE for daily use + rotation (keep 7 days) |
| 8 | Cache holds file contents unencrypted on disk | Low | Covered by FileVault; cache auto-cleans (2 h / 20 GB / 50 GB free) |
| 9 | Same Drive folder mounted twice (two mounts, or J-MOUNT + Mountain Duck) → conflicting writes, duplicates | Medium | **Fixed (J-MOUNT side)**: wizard blocks adding the same drive/folder twice unless explicitly confirmed. Mountain Duck overlap can't be detected — rule: don't mount the same folder in both |
| 10 | Junk blocker deletes `.DS_Store`, `._*`, `Thumbs.db`, `desktop.ini` in mounts | Low | Exact names only; switch in Settings |
| 11 | VPN detection is a heuristic (default route via tunnel) | Low | Fails safe in practice (no tunnel → VPN-only mounts stay off); test with the user's VPN |
| 12 | Uninstall | — | Refuses while uploads pending; never touches cloud data |
| 13 | Updates | — | No auto-update yet; signed builds keep permissions. Developer ID + notarization needed only if distributed to others |
| 14 | OAuth scope `drive` (full Drive access) | Inherent | Needed for browsing/sharing; token never leaves the Mac except to Google |
| 15 | "Is it connected?" read `mount` with a plain text search | Medium | **Fixed 2026-12-13**: "Drive" counted as connected while only "Drive 2" was, and a name with `[ ] . *` was a grep pattern (never seen as connected → supervisor restart loop). Now the whole folder path must match, as plain text (`in_mount_table` in main.rs, `is_mount_point` in env.sh; tests in main.rs and scripts/tests/mounted.sh) |
| 16 | "Files waiting to upload?" before Remove/Uninstall used `grep`; a grep that failed meant "none" | High (file loss) | **Fixed 2026-12-13**: `dirty_files()` reads the cache's meta files itself; a file it cannot parse but that says Dirty counts as waiting |
| 17 | Settings files written in place: a reader or a crash could see half a mounts.json | Medium | **Fixed 2026-12-13**: `write_json` writes a temporary file with the old file's mode, then renames it over |
