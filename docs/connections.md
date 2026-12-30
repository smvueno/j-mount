# Connections other than Google Drive

Design approved by the user 2026-12-13. READ before touching how a drive is added, the fence, Share/Copy link,
or anything that depends on what kind of storage a drive is.

## Why
J-MOUNT runs on rclone, and rclone speaks to about 60 storage systems (SFTP/SSH, FTP, WebDAV, SMB, S3, Dropbox,
OneDrive …). The user wants all of them available in J-MOUNT, with the same safety as Google Drive.

## Goals
- Every real storage type of the bundled rclone can be added as a drive.
- The common ones (SFTP, FTP, WebDAV, SMB, S3-type, Dropbox, OneDrive) get a short hand-made form.
- Everything else gets a form built from rclone's own catalogue (`rclone config providers`), under "More…".
- Google drives keep behaving exactly as before.

## Non-goals
- rclone's helper types that are not storage: alias, union, combine, crypt, chunker, compress, hasher, cache,
  archive, memory, local. Not offered.
- Share with people (Google permissions) for other services. Only a public link where the service has one.

## Must never happen
- A password, key or token visible in a process's arguments (`ps`). Applies to Google too.
- A menu item that fails because the service cannot do it. Hide it instead.
- The app claiming "byte-exact" where the service gives no checksum.
- Tests, benches or clean-ups against a drive the user added (hard rule of the maintainer, any type).

## Approaches considered
1. **Hand-made screens for a few types only.** Best looking, never reaches "all".
2. **Automatic forms only.** Reaches all at once, but SFTP alone has 49 fields; unusable for the common case.
3. **Both (chosen).** Hand-made short forms for the common types, automatic form for the rest. One code path
   underneath: a type name plus a map of field values handed to rclone.

## Rules of the design
- **A drive has a type.** `provider` in mounts.json is rclone's backend name (`drive`, `sftp`, `ftp` …). It already
  exists and is `drive` for every drive made so far. An entry without it counts as `drive`.
- **A drive knows what it can do.** `caps` in mounts.json, filled once from rclone itself
  (`rclone backend features <remote>:`), not from a hand-kept table:
  `link` (service makes public links), `people` (only `drive`), `hashes` (list, may be empty), `poll` (service
  reports changes by itself). An entry without `caps` gets it filled the next time the app sees the drive.
  The app, the pages and the Finder extension show or hide things by `caps`, never by comparing type names,
  except where the thing truly is Google's (the people-sharing page, the shared-drive picker, the fence).
- **The fence is Google's.** `assert_fence` (root folder id check) runs for type `drive` only, unchanged. Other
  types are held to their target by their own remote settings; the supervisor is told the type and skips the fence.
- **Secrets stay out of arguments.** Remotes are made through rclone's remote control (`config/create` with the
  values in the request body, passwords obscured by rclone), or another route proven by a test that reads the
  process list. Browser sign-in gets its client key through the environment.
- **Same drive twice.** Google keeps its account check. Other types: type + the fields that name the place
  (host, user, path/bucket), lower-cased where the service ignores case.
- **Names.** Remote `jm-<type><n>`. Finder volume name and shortcut file prefix keep "GDrive" for Google; other
  types use the drive's own name and "J-MOUNT".
- **Wording.** A page says "Google Drive" only for a Google drive; otherwise the drive's name or the service's name.
- **Warm-up of the folder list at connect:** on for `drive`, off for other types by default (a big server tree can
  take very long). A per-drive setting later, if asked.
- **Upload check:** where `hashes` is empty the copy is checked by size and date, and the app says so.
- **Link:** `rclone link` where `caps.link`; Google keeps its own link code.

## Stages
1. **Foundation.** Type and caps, fence by type, names, wording, Finder menu by caps, secrets out of arguments.
   No new screen. Proven with the sandbox test (local folder as a non-Google drive).
2. **Servers.** SFTP, FTP, WebDAV, SMB with the new "Add a drive" screen (mock-up first). Tested on this Mac with
   rclone playing the server (`rclone serve sftp|ftp|webdav`) from a throwaway folder.
3. **Browser sign-in clouds.** Dropbox, OneDrive, Box, pCloud … with rclone's built-in sign-in. Needs a real
   account of the user's to test.
4. **Everything else.** The automatic form, S3-type storage.
5. Notes and docs current.

## As built (stage 2)
- The window never writes a drive before its connection was tested (`conn_test` then `conn_create`).
- A folder inside a server: remote `jm-<type><n>` is an `alias` onto `jm-<type><n>-base:<folder>`; SMB always has one
  (the share). Removing or cancelling deletes both, and the SFTP identity file.
- The folder of an SFTP or FTP mount: a leading slash means from the top of the server (`/` is the whole server); without
  it the path starts in the sign-in's home folder. The two are different places, so `sub_path` must never drop the
  leading slash (until 2026-12-30 it did: `/workspace` was looked for inside the home folder, and `/` silently became
  the home folder). SMB always starts at the share.
- "Permission denied" while listing a folder is about the folder, not the sign-in; the two have their own sentence.
- Unused `jm-<type><n>` sign-ins are cleaned at the next test of that type, never when the drive list is unreadable.
- A service that does not report changes (`caps.poll` false) lists a folder again after 1 minute.
- Errors reach the user as one of five sentences (`conn::friendly`); add real error texts there with a test.

## Choosing the folder (2026-12-30)
A folder filled in on the form means the user knows the place: after the connection test the mount is added at once, no list
(user 2026-12-30); the button then says "Add mount" instead of "Connect". WebDAV always goes this way. With the folder left
empty the add window lists the server's folders and the user picks where the mount starts: "Home
folder" or "Whole server" (SMB: the share), down by clicking a folder, up with "Up" or the path. "Change…" has the same
list behind "Choose…" next to the folder field; it only fills the field, Save does the change. WebDAV has no list: its folder is part of the address.
- `conn_folders` lists only a sign-in that passed its test and is no mount yet; `conn_test_saved` makes one from a
  mount's saved password, and the page drops it with `wizard_cancel`.
- Another folder than the tested one: the sign-in is tested again with it before `conn_create`, so a mount never starts
  at a folder that was not opened once.
- A typed folder that is wrong opens the list instead of failing. Any other error is never tried twice (servers lock out).

## Sign-ins at rest
All sign-ins live in config/rclone.conf. With the Keychain safe on, the file is encrypted by rclone and the key is in
the login Keychain; every rclone gets it through RCLONE_PASSWORD_COMMAND. Code that makes or changes a sign-in goes
through `conn::create_remote` / `create_with` (rclone rcd), which works the same with the safe on or off.

## Changing a connection
`conn_info` / `conn_update`: new details are tried on a throwaway sign-in, then the drive's sign-in is rebuilt under the
same name (the cache is kept under that name). Kept passwords are copied in their stored form inside rclone, never
shown to the page. A different place needs the user's yes, nothing waiting to upload, and clears the cache.

## Servers on the local network (2026-12-14)
macOS 15 asks once whether rclone may use the local network; until it is allowed, connections fail. The permission
belongs to the app that started the program, and to that exact copy of it: every install of J-MOUNT (a build, an
update) withdraws it from the old copy (macOS log: `nehelper … Removing UUIDs for com.jmount.app`). Drives keep running
across an install, so a server drive started by the old copy then gets "no route to host" (or "no such host" for a
.local name) on every new connection while the Mac reaches the server; Finder waits ~8 s per request and macOS shows
"Server connections interrupted". Restarting rclone from the same supervisor cannot help: it still belongs to the old
copy. Proven 2026-12-14: every outage in 30 h began within a minute of an install, and an off/on in the current app
healed it at once.
supervise.sh checks server drives every 2 min and right after a sleep. When it sees the block twice, the server answers
ping and nothing waits to upload, it writes run/<id>.lanblock and keeps rclone running. The running app then reconnects
that drive (stop, then start from itself, like the user's off/on), at most once per 15 min per drive. If the blocked
drive was started by this same app copy, the permission itself is off: the app says once where to turn it on
(Privacy & Security → Local Network). Google drives are not checked (not on the local network). Rules: never reconnect
with uploads waiting, never force-unmount for it. Test: scripts/tests/lanblock.sh, with `e2e` a real sandbox mount.

## Left to the builder
The exact shape of `caps`, where the helper functions live, how the short-lived remote-control process is started
and stopped, test names.
