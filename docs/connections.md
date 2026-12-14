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
- Unused `jm-<type><n>` sign-ins are cleaned at the next test of that type, never when the drive list is unreadable.
- A service that does not report changes (`caps.poll` false) lists a folder again after 1 minute.
- Errors reach the user as one of five sentences (`conn::friendly`); add real error texts there with a test.

## Sign-ins at rest
All sign-ins live in config/rclone.conf. With the Keychain safe on, the file is encrypted by rclone and the key is in
the login Keychain; every rclone gets it through RCLONE_PASSWORD_COMMAND. Code that makes or changes a sign-in goes
through `conn::create_remote` / `create_with` (rclone rcd), which works the same with the safe on or off.

## Changing a connection
`conn_info` / `conn_update`: new details are tried on a throwaway sign-in, then the drive's sign-in is rebuilt under the
same name (the cache is kept under that name). Kept passwords are copied in their stored form inside rclone, never
shown to the page. A different place needs the user's yes, nothing waiting to upload, and clears the cache.

## Servers on the local network (2026-12-14)
macOS 15 asks once whether rclone may use the local network; until it is allowed, connections fail. It can also stop
working later for a running rclone (a macOS bug): every connection gets "no route to host" while the Mac's own ping
reaches the server, Finder waits ~8 s per request and macOS shows "Server connections interrupted". A fresh rclone gets
through. supervise.sh therefore checks server drives every 2 min and right after a sleep, and restarts rclone when it sees
that block twice, the server answers ping, nothing waits to upload and the drive can be unmounted; at most once per
15 min. Google drives are not checked (not on the local network). Rules: never restart with uploads waiting, never
force-unmount for it. Test: scripts/tests/lanblock.sh, with `e2e` a real sandbox mount.

## Left to the builder
The exact shape of `caps`, where the helper functions live, how the short-lived remote-control process is started
and stopped, test names.
