# Contributing to J-MOUNT

Thank you for looking. Bug reports, fixes and ideas are all welcome. I am not an expert, so if you see something
that could be done better, please say so or fix it.

## Ways to help

- **Report a bug:** open an issue. Remove passwords, tokens and server names from anything you paste.
- **Fix something:** fork, change, send a pull request. Small, focused changes are easiest for me to check.
- **Try it on a Mac or a server I do not have** and tell me what happened. Real FTP, WebDAV and SMB servers, macOS
  14 and 26, and Intel Macs are all untested.

AI-assisted contributions are welcome. Most of this project was written that way. You are responsible for what you
send: read it, run it, and say in the pull request what you tested.

By sending a contribution you agree that it is licensed under the same terms as the project (see `LICENSE`), and that Jens Madsen may also license it under other terms.

## How the project is built

- `app/j-mount/ui/` the windows: plain HTML, one `app.css`, one `app.js`. No build step for the interface.
- `app/j-mount/src-tauri/` the app in Rust (Tauri v2). `main.rs` holds the window table and most commands;
  `conn.rs` adding and changing drives; `uploads.rs`, `templates.rs`, `names.rs` upload templates; `safe.rs` the Keychain safe.
- `app/j-mount/finder/` the Finder extension (Swift). `app/j-mount/fileinfo/` a small Swift program that reads
  capture dates and camera data.
- `scripts/` the shell supervisor that runs one rclone per drive (`supervise.sh`, shared settings in `env.sh`).
- `docs/` design notes. Read before changing the matching area: `docs/ui-design.md` (screens),
  `docs/connections.md` (kinds of storage, caps, the Google-only fence), `docs/upload-templates.md`.

## Build and run

Prerequisites are in the README. The full build installs into `/Applications`:

```sh
app/j-mount/build-app.sh
```

To build without installing (your running J-MOUNT is left alone): `JM_NO_INSTALL=1 app/j-mount/build-app.sh`.

## Tests

```sh
cd app/j-mount/src-tauri
cargo test
```

Tests marked `e2e_` are ignored by default. They use a throwaway home folder and a local folder as a pretend
drive, and need the real rclone and the file reader that `build-app.sh` builds into `bin/` (from the repo folder, pass
`JM_RCLONE="$PWD/bin/rclone-jm"`). The comment above each one says how to run it.

The shell scripts have their own tests, each in a throwaway home folder:

```sh
bash scripts/tests/fence.sh
bash scripts/tests/mounted.sh
```

## Looking at the windows without the app

```sh
python3 app/j-mount/dev/preview.py 8765
```

Then open `http://127.0.0.1:8765/index.html` (or `add.html`, `settings.html` and so on) in a browser.
`dev/stub.js` stands in for the app and shows made-up data. Template screens need a debug build first
(`cargo build` in `src-tauri`). Stop the server when you are done. The preview shows the page in Chrome; the app
uses the web view of macOS, so check that a new CSS or JavaScript feature exists there.

## Rules that matter

These protect people's files and secrets. A change that breaks one will not be merged.

1. **Never lose a user's file.** Never delete a cache folder that may hold files not yet uploaded. Never kill
   rclone while uploads are pending. Anything that deletes a local file must first check that the copy on the drive
   is whole. If you are unsure, refuse and tell the user.
2. **No secrets in process arguments.** Passwords, keys and tokens must not appear in a command line, where `ps` can
   see them. Use rclone's control channel or the environment. Add a test that reads the process list when you
   add a new route.
3. **Touch the Keychain only through `safe.rs`.** Do not call `security` elsewhere. Never create, delete, unlock or
   reset a keychain, and never run `security` with a changed `HOME`. Tests use their own item
   (`JM_KEYCHAIN_SERVICE=jm-test-<pid>`) and must remove it.
4. **Do not test on real drives.** Use the sandbox tests: a local folder as the drive. Never point a test at someone's
   real cloud account.
5. **Drives must outlive the app.** Quitting or crashing J-MOUNT must not disconnect a drive, except where the
   user chose that.
6. **Say only what is true in the interface.** For example, do not claim a byte-exact check where a service gives no
   checksum.
7. **One word per thing in the interface** and the shared style in `app.css`. See `docs/ui-design.md`.

## Pull request checklist

- `cargo test` passes.
- Pages you changed: `node --check` on `app.js` and on each page's script, and a look in the preview.
- You wrote what you tested, and what you could not.
