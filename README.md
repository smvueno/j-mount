<p align="center">
  <img src="docs/screenshots/icon.png" width="96" alt="J-MOUNT icon">
</p>

<h1 align="center">J-MOUNT</h1>

<p align="center"><b>Your cloud storage and servers as mounts in Finder, and in your AI's hands.</b><br>
Google Drive, SFTP, FTP, WebDAV and Windows shares as normal folders on your Mac. Light, no kernel extension, built on rclone.
Then let Claude or any AI agent add mounts, upload and share for you. Safely.</p>

<p align="center">
  <a href="https://github.com/smvueno/j-mount/releases/latest"><b>Download</b></a> ·
  <a href="https://smvueno.github.io/j-mount/">Web page</a> ·
  <a href="#for-your-ai-hand-it-your-mounts">Connect your AI</a> ·
  <a href="#security">Security</a> ·
  <a href="#support-the-project">Support</a>
</p>

<p align="center">
  <img src="docs/screenshots/promo/hero.gif" width="860" alt="The J-MOUNT panel drops down from the macOS menu bar: mounts with switches, files moving, a mount switched on.">
</p>

<p align="center">
  <a href="https://ko-fi.com/jensmadsen"><img src="https://ko-fi.com/img/githubbutton_sm.svg" alt="Support me on Ko-fi"></a>
</p>

## For you: your mounts, right in Finder

J-MOUNT is a small menu-bar app for macOS. It puts Google Drive, SFTP, FTP, WebDAV and Windows shares (SMB)
in Finder as normal folders, under `~/Mounts`. Files are downloaded when you open them and uploaded when you
copy them in. Free to use and share. Apple Silicon, macOS 15 tested.

- **Fast.** Folders are remembered and opened files stay close, so big, deep folders browse quickly.
- **Connects more.** Finder has no SFTP and cannot write over FTP. Here they are all normal folders.
- **Light.** One small menu-bar app, no kernel extension, no macFUSE, nothing else to install.
- **Your cache, your rules.** Set the size, how long unused files stay, and clear it with one click.

<table>
<tr>
<td width="33%"><img src="docs/screenshots/promo/add-drive.gif" alt="The Add mount window: choose SFTP, fill in the server, connect, and the mount appears in the panel."><br><sub><b>Add a mount</b> in a minute. The connection is tested first.</sub></td>
<td width="33%"><img src="docs/screenshots/promo/templates.gif" alt="The upload templates window builds a path of folders from name parts such as Clients, Year and Session name."><br><sub><b>Upload templates</b> build the folders for you.</sub></td>
<td width="33%"><img src="docs/screenshots/promo/finder-share.gif" alt="A Finder window of a connected mount. Right-click a folder, choose J-MOUNT, Copy link."><br><sub><b>Right-click in Finder</b> to copy a link or share.</sub></td>
</tr>
</table>

## For your AI: hand it your mounts

J-MOUNT has a built-in local MCP server. Tell an AI agent what you want in plain words: it can add and connect mounts,
upload with your templates, make share links and read the status and logs. I tested it with Claude Code. Any MCP
client that can start a local program should work. Connect Claude Code once:

```sh
claude mcp add --scope user jmount -- /Applications/J-MOUNT.app/Contents/MacOS/jmount mcp
```

The agent sees only three tools (status, help, do), so your tool list stays short. AI access is off until you
switch it on in App settings. Details: [docs/ai-tool.md](docs/ai-tool.md).

<p align="center">
  <img src="docs/screenshots/promo/ai-chat.gif" width="640" alt="An AI agent chat: the user asks to connect a NAS, upload today's shoot with a template and make a view-only link. The agent runs the steps and answers with the link.">
</p>

## You stay in control

- **Passwords stay with you.** If you let J-MOUNT ask, you type them in its own window and the AI only learns that a password is kept.
- **It asks before risky things.** Sharing with new people, links past your daily limit, pointing a mount somewhere else. In Ask mode it also asks before adding or removing a mount, uploading or clearing a cache.
- **Only on your Mac.** The AI reaches J-MOUNT through a local socket, not a network port. No cloud, no account. Off until you switch it on.
- **Everything is logged.** You see what each AI did, when, and what you allowed. J-MOUNT's AI tools have no delete command. Your mounts are normal folders, so an AI that can run Terminal commands could still delete files there, like anywhere on your Mac.
- Away from the Mac? A question waits in the panel for 24 hours.

<p align="center">
  <img src="docs/screenshots/promo/control.gif" width="640" alt="J-MOUNT asks whether an AI agent may add a mount, opens its own password window, and lists the question in the panel as waiting for you.">
</p>

## Made by Jens Madsen

<img src="docs/screenshots/jens.png" width="96" align="left" alt="Jens Madsen">
Hi, I'm Jens. I'm a photographer who builds free tools in my spare time. I made J-MOUNT because I needed it every day.
[ko-fi.com/jensmadsen](https://ko-fi.com/jensmadsen) · [github.com/smvueno](https://github.com/smvueno)
<br clear="left">

## For businesses

Using J-MOUNT in your own company is free. Selling it, bundling it, or charging clients for installing, hosting or
supporting it needs a commercial licence. Good deals are welcome:
[email Jens](mailto:jens@harudigi.com?subject=J-MOUNT%20commercial%20licence).

## In more detail

### What it is

J-MOUNT is a small menu-bar app for macOS. It puts Google Drive, SFTP, FTP, WebDAV and Windows shares (SMB)
in Finder as normal folders, under `~/Mounts`. Files are downloaded when you open them and uploaded when you
copy them in.

It is a friendly face for [rclone](https://rclone.org). rclone does the real work. J-MOUNT starts it, watches
it, keeps your sign-ins safe and shows you what is moving.

There is nothing to install except the app. It uses the NFS client that is already part of macOS, so there is
no kernel extension, no macFUSE and no FUSE-T.

## Why you might want it

- **It feels fast.** Folders are remembered after the first look, and files you opened stay on your Mac for a while,
  so browsing big, deep folders is quick. In my daily work it is much faster than Finder's own "Connect to Server",
  and faster than Google's own Drive app. This is my experience, not a published benchmark. Try it on your own
  folders and tell me what you see.
- **It connects things Finder cannot.** Finder has no SFTP, cannot write over FTP, and has no Google Drive without
  Google's app. Here they are all normal folders, side by side.
- **You are in control of the cache.** You see how much each mount keeps on your Mac, you set the limit and how long
  unused files stay, and you can clear it with one click.
- **It is light.** The app uses about 70 MB of memory, and each mounted Google Drive runs its own rclone (about 60 to 300 MB). With three mounts connected and nothing happening, everything used under 3% of one CPU core. Measured on my MacBook Pro (M1 Pro, macOS 15.7) with J-MOUNT 0.1.5, December 2026. Your numbers will differ.

## Why I made it

I am Jens Madsen, a photographer. I used Mountain Duck for years. It slowly became heavy on my Mac.

I have known rclone for many years and I like it. What I wanted was a proper, light Mac interface for it that is
still secure. That is why there is a Keychain safe for your sign-ins. I could not find that, so I built it,
mostly for myself, and now I share it.

## What it does today

- **Mounts in Finder.** Google Drive, SFTP, FTP, WebDAV (Nextcloud, ownCloud, SharePoint) and Windows shares
  (SMB). Add one from the "+" button in the panel.
- **Menu-bar panel.** Every mount with an on/off switch, and what is uploading or waiting, with progress and
  time left. A history of past transfers is one click away.
- **Mounts stay up.** The mounts run in their own background processes. If you quit or restart J-MOUNT, or it
  crashes, the mounts stay connected (you can change this in Settings).
- **A cache with a limit.** Files are cached on your Mac only as long as you set: a maximum size, a number of
  hours unused, and a minimum of free disk space. "Clear cache" refuses to run while any file has not yet reached
  the mount.
- **Right-click menu in Finder.** On Google Drive: share with named people, copy a link, open in the browser. On
  other services that can make links: copy a link. Everywhere: create a shortcut, copy the path inside the mount, reload.
- **Tidy in Finder.** Under Locations, one "J-MOUNT" entry holds all your mounts. Drag a mount into Favorites and
  it keeps its own place: hidden while the mount is off, back when it is on, and it follows a rename. Eject in Finder
  switches the mount off.
- **Upload with a template.** Choose a folder or some files, pick a template, and J-MOUNT builds the folders on
  the mount for you from names, dates and parts of the name. Files can be sorted by type, capture date or camera.
  You can preview first. This is made for photographers and is the part I have tested least in the real app.
- **J-MOUNT shortcuts.** Small shortcut files that open a place on a mount. Unlike Finder aliases they do not
  freeze Finder when a mount is off.
- **Junk-file blocker.** `.DS_Store`, `._` files, `Thumbs.db` and `desktop.ini` are removed from the upload queue (a setting, on by default).
- **Options per mount.** Read-only, connect at login, connect only over VPN, speed limit, cache size.
- **Keychain safe.** Your saved sign-ins are encrypted. See [Security](#security).
- **AI access (off by default).** An AI program on your Mac, such as Claude Code, can set up and check mounts through a
  local door with three levels you choose. See [docs/ai-tool.md](docs/ai-tool.md).

## Status

> **Work in progress, usable today. I use it every day.**
>
> - It is an early public preview, version 0.1.12.
> - Apple Silicon only. I have tested on macOS 15 (Sequoia) only. The app is set to need macOS 14 or newer, but I
>   have not tried 14 or 26.
> - It is not notarized by Apple, so macOS asks you once to allow it. See below.
> - There is no automatic update. You download a new version yourself.
> - It is mostly vibe-coded with Claude: most of the code was written by an AI and directed by me. See [Credits](#credits).
> - Be careful with files you cannot afford to lose, as with any new tool. J-MOUNT refuses to clear a cache or remove a
>   mount while files wait to upload. But it is young.

## Download and first start

1. Download `J-MOUNT.zip` from the [Releases page](https://github.com/smvueno/j-mount/releases/latest).
   You need a Mac with Apple Silicon (M1 or newer).
2. Unzip it and drag **J-MOUNT** into your Applications folder.
3. Open it. macOS will say it cannot check the app. This is because it is not notarized. Click **Done**, then
   open **System Settings > Privacy & Security**, scroll down to the Security part, and click **Open Anyway**
   next to J-MOUNT. Confirm. You only do this once.
4. J-MOUNT lives in the menu bar (the cloud icon). A setup guide lists the one-time steps and ticks each one off.
5. **Turn on the Finder extension.** In System Settings, find Extensions and switch on **J-MOUNT Finder** and **J-MOUNT Disks** (the second one puts the menu on external disks). This
   gives you the J-MOUNT entry when you right-click inside a mount. The setup guide has a button for it.
6. Add your first mount with the "+" button. For Google Drive, read the next section first.

If a mount is on your own network (a NAS, for example), macOS may ask whether J-MOUNT may find devices on the
local network. Say yes. The question names rclone, because rclone makes the connection.

## Bring your own keys

J-MOUNT has no server and no account. Nothing you do is sent to me or anywhere except to the service you connect to.

- **Google Drive** needs your own Google OAuth client ID and secret. Google limits how many people can share one,
  and a shared key would also be shared trouble. Making one takes about ten minutes and is free. Follow
  rclone's guide: <https://rclone.org/drive/#making-your-own-client-id>. Then paste the two values into J-MOUNT's
  "Google sign-in key" window (it opens from the setup guide or when you add a Google Drive mount). You sign in with
  Google in your browser as usual. Set your Google app to published ("In production"), otherwise Google's
  sign-in expires after a week. Expect Google's "unverified app" screen once when you sign in.
- **SFTP, FTP, WebDAV and Windows shares** use your own account details: server, user name, and a password or
  (for SFTP) a key file.

## Security

What J-MOUNT does:

- **Sign-ins are encrypted at rest.** J-MOUNT turns on rclone's own config encryption. The key lives in your
  macOS login Keychain, in an item called `j-mount-sign-ins`. A new install does this at the first sign-in. If you
  already had mounts, switch it on in Settings > Sign-ins > "Protect now…".
- **Secrets are not passed as program arguments.** Passwords and keys are given to rclone through a short-lived
  local control channel or through the environment, so they do not show up in a process list.
- **rclone's control interface is password-protected** and listens on your Mac only.
- **SFTP remembers the server's identity** per mount.
- **Uninstall never touches your cloud files**, and refuses while uploads are waiting.

Honest limits:

- If the Keychain safe is not switched on, sign-ins are only scrambled (rclone's standard hiding), not encrypted.
- The cache holds file contents unencrypted on your disk. If that matters to you, FileVault protects it.
- The local NFS server that serves each mount listens on `127.0.0.1` without a password. On a Mac with several
  users, another user could in principle reach it.
- Google Drive access uses the full `drive` permission, which browsing and sharing need.
- The app is signed ad hoc, not with an Apple Developer ID, and it has not had an outside security review.

More notes: [docs/security-review.md](docs/security-review.md).

## Build from source

You need an Apple Silicon Mac and:

- Xcode (or the Command Line Tools) for `swiftc`, which builds the Finder extension and the file reader
- Rust and Cargo
- Node.js (the build runs `npx @tauri-apps/cli@2`)
- Go (`brew install go`). The build makes J-MOUNT's own rclone from the official source plus one small change,
  see [docs/rclone-build.md](docs/rclone-build.md). To use a binary you already have instead, set `JM_RCLONE_SRC`
  to its path (with an official rclone, apps cannot export to a mount).

Then:

```sh
app/j-mount/build-app.sh
```

This builds the app and the Finder extension, signs them, **installs the result into `/Applications`, quits any
running J-MOUNT and opens the new one.** To only build, run `JM_NO_INSTALL=1 app/j-mount/build-app.sh`: the app
stays in `app/j-mount/src-tauri/target/release/bundle/macos/`. The first build downloads rclone's source from
GitHub and the Rust and Node packages, so it needs the internet and takes a few minutes. It signs with the code-signing certificate named in `SIGN_ID` if you
set it (for example `SIGN_ID="My Dev Cert" app/j-mount/build-app.sh`) and with an ad hoc signature otherwise. To make a zip for other Macs, run
`app/j-mount/make-portable.sh` afterwards.

Tests and the interface preview are described in [CONTRIBUTING.md](CONTRIBUTING.md).

## Found a bug?

Please [open an issue](https://github.com/smvueno/j-mount/issues/new/choose). Or, if you can see the fix, fix it
and send a pull request. Both are welcome. Before you paste a log, remove passwords and server names from it.

## Contributing

I am not an expert, and I know it. If you know better, I would be glad if you fixed and improved things.
See [CONTRIBUTING.md](CONTRIBUTING.md) for how to build, test and where things live. Help written with AI is welcome
too, as long as you have read and tested it.

## Support the project

I built J-MOUNT mainly for myself, and I want to keep it open so everybody can use it. Claude costs me quite a lot
every month, and that is what keeps the work going. If J-MOUNT saves you some trouble, a coffee would help me keep
working on it. No pressure at all. The app is free either way, and a bug report is a great gift too.

<p align="center">
  <a href="https://ko-fi.com/jensmadsen"><img height="40" src="https://storage.ko-fi.com/cdn/kofi3.png?v=6" alt="Buy me a coffee at ko-fi.com"></a>
</p>

<p align="center">Ko-fi takes cards and PayPal, once or monthly, and you need no account. <a href="https://paypal.me/smvueno">PayPal directly</a> works too.</p>

## Roadmap

Not built yet, so please do not count on them:

- Offline folders (two-way sync of a folder, with "make available offline" and "remove offline")
- Windows (the idea is rclone with WinFsp)
- More kinds of storage: Dropbox, OneDrive, S3 and the rest of what rclone speaks
- Notarization and automatic updates
- Intel Macs

## Credits

- **[rclone](https://rclone.org)** by Nick Craig-Wood and contributors does all the real work. J-MOUNT is not
  affiliated with or endorsed by the rclone project. A copy of rclone is inside the app. See
  [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
- **[Tauri](https://tauri.app)** is the app shell.
- Built together with **Claude** (Anthropic). Most of the code was written by Claude and directed by me. I have read
  parts of it, but I am not a programmer by trade.

## Licence

Free to use, change and share. Not free to sell. In plain words:

| You want to | Allowed? |
|---|---|
| Use J-MOUNT at home or at work | Yes |
| Install it on all computers in your own company | Yes |
| Change it and share your version for free, keeping the credit to Jens Madsen | Yes |
| Sell J-MOUNT or a renamed copy | No |
| Charge people to install, set up, host or support it for them | No |

The legal text is in [LICENSE](LICENSE) (MIT with the Commons Clause). Copyright (c) 2026 Jens Madsen. The programs J-MOUNT ships with, such as rclone, keep their own licences ([THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md)).

**Want to sell it or build a paid service on it?** Good deals are welcome. [Email Jens Madsen](mailto:jens@harudigi.com?subject=J-MOUNT%20commercial%20licence).
