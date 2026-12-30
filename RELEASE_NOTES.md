# v0.1.14: adding a server is quicker

## Changed

- **Know the folder already? The mount is added right away.** Fill in the folder when you add an SFTP, FTP or Windows
  share (just `/` is the whole server on SFTP and FTP), press Add mount, and it is added as soon as the connection is
  checked. Leave the folder empty and J-MOUNT shows the list to choose from, as before.
- If the folder you typed cannot be opened, the list opens so you can pick another one.
- WebDAV mounts are added right after the check too.

To update: quit J-MOUNT (your mounts stay connected), replace the app with this one, start it.

# v0.1.13: choose any folder on your server

## New

- **Pick the folder from a list.** After J-MOUNT connects to an SFTP, FTP or Windows share, it shows the folders there.
  Go up and down, start from your home folder or from the whole server, and choose where the mount starts.
- The same list is in Mount settings → Connection → Change…, behind "Choose…" next to the folder.

## Fixed

- **Folders outside your home folder work.** A path that starts with `/`, such as `/var/www`, is now taken from the top
  of the server, and just `/` is the whole server (SFTP and FTP). Before, the first `/` was dropped, so the folder was
  looked for inside your home folder and not found. An empty folder still means your home folder.
- A folder your user name may not open now says so, instead of "wrong user name or password".

To update: quit J-MOUNT (your mounts stay connected), replace the app with this one, start it.

# v0.1.12: USB disks keep their own icon

## Fixed

- **A USB disk no longer gets J-MOUNT's cloud symbol** in Finder's sidebar. Only the mounts J-MOUNT makes show it; an
  external disk looks like any external disk again. If a disk still shows the old symbol after the update, eject and
  reconnect it once.
- The J-MOUNT right-click menu (upload with a template) keeps working on external disks. It now comes from a second
  small Finder extension, "J-MOUNT Disks", which J-MOUNT switches on together with the first one. System Settings →
  Login Items & Extensions lists both.

To update: quit J-MOUNT (your mounts stay connected), replace the app with this one, start it.

# v0.1.11: questions you can always find

## Fixed

- **"Connect it and open this folder?"** (when you open a J-MOUNT shortcut to a mount that is off) is now a J-MOUNT
  window. It comes to the front, J-MOUNT shows in the Dock while it is open, and a click on J-MOUNT in the Dock brings
  it back if it got hidden behind other windows. Before, it could open behind other windows with no sign of J-MOUNT.
- A minimised J-MOUNT window comes back when you click J-MOUNT in the Dock.

To update: quit J-MOUNT (your mounts stay connected), replace the app with this one, start it.

# v0.1.10: notifications at once, Finder keeps focus

## Fixed

- **"Link copied" shows at once.** After right-click → Copy Google Drive Link (or Copy Link, Copy Path, Reload, Create
  Shortcut on Desktop) the notification appeared only after you clicked somewhere else. It now shows straight away.
- **Finder keeps focus.** Those right-click actions work quietly in the background, so Finder stays the app you are
  in. Share and Upload still bring their window to the front.
- The same for J-MOUNT shortcuts and links: their messages (for example "was not found") no longer wait for a click.

To update: quit J-MOUNT (your mounts stay connected), replace the app with this one, start it.

# v0.1.9: J-MOUNT's own icon in Finder's sidebar

## New

- **J-MOUNT's cloud in the sidebar.** Mounts you drag into Favorites in Finder now show J-MOUNT's own symbol, the
  cloud with the J you know from the right-click menu, tinted like every other sidebar icon. Before, they showed a
  plain network-drive icon.

To update: quit J-MOUNT (your mounts stay connected), replace the app with this one, start it. If the sidebar still
shows the old icon, restart Finder once (hold Option, right-click Finder in the Dock, Relaunch).

# v0.1.8: tidy in Finder, and a faster start

## New

- **One "J-MOUNT" entry in Finder.** Under Locations, Finder now shows one "J-MOUNT" entry with all your mounts in
  it, instead of a loose list (or none at all). Each mount has its own name there, so Finder no longer mixes them up.
- **Favourites that behave.** Drag a mount into Favorites in Finder's sidebar. While the mount is off its favourite
  is hidden, and when you switch it on it comes back at the same place. Rename a mount and its favourite follows;
  remove a mount and its favourite goes too. If you remove a favourite yourself, J-MOUNT leaves it removed.
- **The right icon.** Mounts in Favorites show a network-drive icon instead of a blank page.
- **Eject = switch off.** Ejecting a mount in Finder now switches it off in J-MOUNT. It stays off, also after a
  restart of J-MOUNT, until you switch it on. Files waiting to upload stay safe and go up when you switch it on.
- **"Mount" everywhere.** J-MOUNT connects much more than Google Drive, so the app now says "mount" (Add mount, Mount
  settings, Remove mount). Text that is only about Google Drive or a server says so.

## Fixed

- Opening a Google Drive mount right after connecting took 6 to 7 seconds. It now opens at once.
- Copies made in the first minute after connecting could fail with "Input/output error" or leave an empty file on
  Google Drive. Fixed.
- The J-MOUNT menu in Finder could be missing after a mount reconnected. It now comes back by itself, and it also
  works when you right-click a mount in the sidebar. "Copy Path" copies the item's path inside the mount.

## Good to know

- If a mount cannot get its own name (this should not happen), it still connects the old way. The panel then shows
  "Compatibility mode" and you get one notice. Favourites may mix up in that mode; please tell me if you see it.

To update: quit J-MOUNT (your mounts stay connected), replace the app with this one, start it. Then switch each
connected mount off and on once, so it gets its own name in Finder. Favourites you made before this version point to
the old shared name: remove them from the sidebar and drag the mounts in again.

# v0.1.7: the on/off switch shows what really happens

## Fixed

- Switching a drive off could look broken: the switch went off, the dot stayed green, the switch jumped back on for a
  moment and only then went off. Now the switch stays where you put it, and the row shows "Disconnecting…" (or
  "Connecting…") with a pulsing dot until the drive really is off (or on).
- Switching a drive on while it is still disconnecting now connects it once the disconnect has finished.
- A drive that Finder is still looking at disconnects sooner (about 2 seconds instead of 6 before it is done anyway).
  Files waiting to upload are never cut off.

To update: quit J-MOUNT (your drives stay connected), replace the app with this one, start it.

# v0.1.6: drives that freeze, the off switch, server drive memory

## Fixed

- A drive could freeze when its server never answered one request. Finder then hung on it, and no drive could be
  switched off, because macOS's disk service waited on the frozen drive. J-MOUNT no longer uses that service to
  disconnect, and every step of switching off has a time limit. Switching a drive off now always ends, in seconds
  normally and in about 2 minutes at worst for a frozen drive.
- J-MOUNT checks each drive once a minute. If a drive stops answering while its server still answers, and no file is
  waiting to upload, J-MOUNT reconnects it. During an internet outage nothing is done: the drive stays in Finder.
- "Reload" on a server drive (Windows share, SFTP, FTP, WebDAV) re-read the whole server ahead of time. On a big NAS this
  took hours and about 2 GB of memory. It now reads only the top folder again, and each other folder when you open it.
  Google drives are unchanged.
- The off switch also works when a drive was left connected by a J-MOUNT that had stopped.
- "Clear cache" no longer leaves the drive disconnected when it cannot finish. It connects the drive again.

A file waiting to upload is never cut off: a drive with such a file is not reconnected or ended by force.
To update: quit J-MOUNT (your drives stay connected), replace the app with this one, start it. Then switch each
connected drive off and on once, so it runs with the new checks.

# v0.1.5: new licence (free to use, not to sell)

## Changed

- J-MOUNT is now under the MIT licence with the Commons Clause. It is still free to use, change and share, also at
  work, with credit to Jens Madsen. Nobody else may sell it or charge for installing, hosting or supporting it without
  a deal with Jens Madsen. Every earlier version on this page now carries the same licence. The plain-words table is in
  the README.
- rclone inside the app, with our small changes to it, stays under rclone's own MIT licence.

Nothing else changed since v0.1.4. To update: quit J-MOUNT (your drives stay connected), replace the app with this one,
start it.

# v0.1.4: AI on this Mac can use J-MOUNT

## New

- An AI program on this Mac (Claude Code, or your own local AI) can use J-MOUNT as a tool: add and connect drives, set
  sign-ins, upload, make share links, read logs. It talks to J-MOUNT only on this Mac (no network port). Off until you
  switch it on in App settings → AI on this Mac: Off, Ask (every change asks you) or Trusted (only risky things ask).
- Things that delete or expose data ask you first. A question you do not answer within 2 minutes waits in the panel
  ("waiting for you") for up to 24 hours.
- Passwords: the AI can let J-MOUNT ask you in its own window, so the AI never sees the password.
- An AI program sees only three tools (status, help, do), so it adds little to its tool list.
- You choose how many view-only links the AI may make a day without asking (default 20; 0 = always ask).
- Everything the AI did is in App settings → "What AI did".
- Server drives reconnect by themselves after a J-MOUNT update (macOS blocked the old copy from the local network).

Connect Claude Code once: `claude mcp add --scope user jmount -- /Applications/J-MOUNT.app/Contents/MacOS/jmount mcp`.
Details: docs/ai-tool.md.

To update: quit J-MOUNT (your drives stay connected), replace the app with this one, start it.

## Not verified yet

- The approved-people list against Google, and the daily limit reached for real.

# v0.1.3: drives keep their place; drag to reorder

## Changed

- Drives in the menu-bar panel no longer jump around while they connect, show a problem or are switched off. They stay
  in your order; the coloured dot and the small line under the name show what each drive is doing.
- Drag a drive up or down in the panel to put it where you want it. The order is saved.
- With more than eight drives, the ones that are off fold into one line. That is now decided when you open the panel,
  so switching a drive off or on does not move it.

To update: quit J-MOUNT (your drives stay connected), replace the app with this one, start it.

## Not verified yet

- Scrolling the list while dragging a drive past the eighth row.

# v0.1.2: server drives recover from "Server connections interrupted"

## Fixed

- A drive on a server in your home network (Windows share, SFTP, FTP, WebDAV) could stop working while the Mac was
  awake, and macOS then showed "Server connections interrupted" when you came back. The cause is a macOS 15 bug: it can
  stop letting a running program reach the local network, while the Mac itself still reaches the server. J-MOUNT now
  notices this (every 2 minutes and right after the Mac wakes) and restarts that drive's connection by itself. It
  never does this while files wait to upload, and at most once every 15 minutes. Google drives are not affected.

To update: quit J-MOUNT (your drives stay connected), replace the app with this one, start it, then switch each server
drive off and on once so it uses the new check.

## Not verified yet

- The repair catching a real block on its own (tested with a simulated block on a test drive).

# v0.1.1: security fix, saving from apps, full history

**Please update.** v0.1.0 has a security hole: a web page could send a J-MOUNT shortcut link that made J-MOUNT
open any app on your Mac. Quit J-MOUNT (your drives stay connected), replace the app with this one, start it.
Switch each drive off and on once afterwards so it uses the new checks.

## Security and safety

- Shortcut links stay inside their drive and only ever open a plain folder. A file or an app on a drive is only
  shown, selected, in Finder: nothing on a drive is started by a link.
- "Is this drive connected?" matches the whole folder: a drive called "Drive" no longer counts as connected while only
  "Drive 2" is, and names with `[ ]` or `.` are recognised (they could make J-MOUNT restart a drive over and over).
- Before Remove and Uninstall, files still waiting to upload are found more reliably: a failed check no longer means
  "nothing waiting".
- Settings files are saved whole: a crash in the middle of a save cannot leave half a file.

Thanks to parkuhr94, whose fork found the first three.

## New

- Saving and exporting from apps (Photoshop and others) straight onto a drive works. For this, the rclone inside
  J-MOUNT is built with a small change of ours; see `docs/rclone-build.md`.
- History lists every transfer, however quick, and files and folders deleted from a drive.

## Not verified yet

- A shortcut link opened in the real app after this change (the checks are covered by tests).
- Export As from Photoshop onto a real drive (Save and Save for Web work).

# v0.1.0: first public preview

The first public version of J-MOUNT. It works and I use it every day, but it is young. Please read the limits.

## What works

- Google Drive, SFTP, FTP, WebDAV and Windows shares (SMB) as drives in Finder, under `~/Mounts`, using the NFS
  client built into macOS. No kernel extension and nothing else to install.
- Menu-bar panel: drives with on/off switches, uploads and queue with progress, history.
- Drives keep running when J-MOUNT is quit or crashes.
- Cache with limits (size, hours, free disk space) and a "Clear cache" that refuses while uploads are waiting.
- Finder right-click menu: share with people and copy link (Google Drive), copy link where the service has one,
  create shortcut, copy path, reload, upload with a template.
- Upload templates: folders built from names and dates, files sorted by type, capture date or camera, with preview.
- J-MOUNT shortcuts instead of Finder aliases.
- Junk-file blocker, read-only drives, connect over VPN only, speed limit, connect at login.
- Keychain safe: sign-ins encrypted with rclone's config encryption, key in the login Keychain.
- A drive's connection can be changed later.

## What I have not verified

- The reworked windows in the real app (checked in a browser preview and used daily in part).
- "Clear cache" on a large real Google Drive cache.
- Uploads of files and selections against Google Drive, and the template screens used from the app's own window.
- Reading CR3, NEF, RAF and DNG files (none at hand).
- FTP, WebDAV and SFTP against real servers (tested only against rclone's own pretend servers). One real
  Windows share has been used.
- SFTP sign-in with a key file.
- Switching the Keychain safe on for sign-ins that already exist, and the first connect after a restart of the Mac.
- A second Mac. Everything was tested on one machine.

## Known limits

- Apple Silicon only. Tested on macOS 15 only; the app asks for macOS 14 or newer.
- Not notarized. macOS asks you to allow it once (Privacy & Security, "Open Anyway").
- No automatic update.
- Not built yet: offline folders, Windows, Dropbox, OneDrive and other storage types.
- Google Drive needs your own Google OAuth client ID and secret (see the README).
- Cache contents are not encrypted on disk. The local NFS server has no password (it listens on your Mac only).

## How to install

1. Download `J-MOUNT.zip` below, unzip it and put J-MOUNT in Applications.
2. Open it. When macOS refuses, go to System Settings > Privacy & Security and click **Open Anyway**.
3. Follow the setup guide and switch on the **J-MOUNT Finder** extension.
4. Add a drive with the "+" button.

Found a bug? Please open an issue, and remove passwords and server names from any log. If you can fix it,
a pull request is very welcome.
