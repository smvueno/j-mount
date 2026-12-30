# J-MOUNT interface: design and rules

Agreed with the user on 2026-12-12 through mock-ups. Read this before changing anything in `app/j-mount/ui/`.

## Why
The app grew screen by screen. Features were hidden behind right-clicks, the same thing had three names, every page had
its own copy of colours and helpers, and windows opened at one size that was often too small. The user wants an app that
is easy to use, looks like current macOS, feels minimal, and is easy to extend.

## Goals
- Minimal: a screen shows what needs attention now; everything else is one click away.
- Consistent: one word per thing, one way to show "done", one way to show an error, one layout for every window.
- Easy to change: a new window is its content plus one line in the window table.
- Windows open at the right size, and remember a size the user chose.

Not goals: a framework or build step for the UI (plain HTML, one CSS file, one JS file), new features, Windows support.
Failure even if it works: more visible chrome than today, or any change to how mounts, uploads or sharing behave.

## Approaches considered
1. Restyle each page in place. Fast, but the copies stay and drift again.
2. **Shared files plus rules (chosen).** One `app.css`, one `app.js`, one window table in Rust, this page. No new tools.
3. Move to a UI framework (Svelte, React). Gives real components, but adds a build step and a rewrite of working screens
   for an app with ten small pages. Too heavy for "light on the system".

## Structure
- `ui/app.css`: colour tokens, base elements and every shared part (card, row `.f`, list `.item`, progress `.prog`,
  menu `#jm-menu`, dialog `#jm-dlg`, saved pill `#jm-saved`, fit button `#jm-fit`). A page's own `<style>` holds only
  what no other page uses. Colours come from tokens (`--acc --ok --warn --warn-strong --err --off --mut --line`), never hex.
- `ui/app.js`: loaded by every page as the only shared script. Holds `invoke`, `listen`, `$`, `esc`, `el`, `fmtSize`,
  `fmtEta`, `openWin`, `closeWin`, `showMenu`, `saved`, `jmConfirm`, the double-click guard and window sizing. Pages must
  not define these again (a second `const esc` in a page is a syntax error that blanks the page).
- The menu-bar panel (`index.html`) sets `window.JM_PANEL=true` before loading `app.js`; that switches window sizing and
  Escape-to-close off.
- Window table: `WINDOWS` in `src-tauri/src/main.rs` is the only place with a window's page, title, width and first
  height. Pages open a window with `openWin("name", "query")`; Rust uses `open_named`. To add a window: write
  `ui/<page>.html` (link `app.css`, load `app.js`), add one line to `WINDOWS`.

## Window sizing
- A window opens hidden, fits its height to its content (up to the screen height minus 80), is centred, then shown.
- It grows or shrinks when its content changes, until the user resizes it by hand.
- A size chosen by hand is remembered per window (`localStorage`, key `jm-size-<label>`) and used the next time.
- While a window has a hand-chosen size, a small fit button shows at the top right. It forgets the size and fits again.
- Long lists carry the class `grow`. Fitted, they are capped (`--grow-max`) and scroll inside. With a hand-chosen size
  they stretch to fill the window. A wrapper between `body` and a `grow` list needs the class `pane`.

## Words
| Thing | Word |
|---|---|
| What J-MOUNT connects and shows in Finder (Google Drive, SFTP, FTP, WebDAV, Windows share) | **mount** ("Add mount", "Mount settings", "Remove mount", "No mounts yet"). Changed 2026-12-16 (user): "drive" read as Google Drive. Google-only things say "Google Drive" ("Copy Google Drive Link", "Reload from Google Drive"), server things say "server". Never use "mount" as a verb in UI text. Code, config keys and the AI actions (`drive.*`) keep "drive". Finder menu: "Copy Path in <mount name>" |
| Turning it on and off | connect / disconnect |
| Files moving | activity ("Activity", "All activity"); past ones are "history" inside Activity |
| Removed from a mount | "deleted" (history filter "Deleted", ✕; a folder is one row with its file count) |
| Re-reading from Google | reload |
| The `.inetloc` link | J-MOUNT shortcut. The Finder kind is always "Finder alias" |
| Text read for a folder name at every upload | name part ("Session name", "Capture date") |
| Different folders for different files | sort ("Sort files…", "rule") |
| An AI program using J-MOUNT | "AI on this Mac" (App settings); levels Off / Ask / Trusted |
| An AI request that needs the user's yes | "waiting for you" block at the top of the panel, buttons Allow / Deny (Cancel in the question window); the log is "What AI did" / "Open log" |
| The logo | the cloud icon followed by MOUNT. Never a drawn cloud or "J-MOUNT" as logo text |

Buttons are a verb and an object in sentence case. Window titles are the plain name ("Activity"), without "J-MOUNT".

## Feedback
- Done: the green pill at the top (`saved("…")`). Nothing else.
- Error: one red line above the button row (`fail("…")`, `fail("")` clears it). Dialogs (`jmConfirm`) are for questions
  only. `alert()` is redirected to `fail()`.
- A question from the app itself (no window of ours open, e.g. a J-MOUNT shortcut to a mount that is off) opens the
  "ask" window (ask.rs, ui/ask.html: heading, one line, Cancel + the action; closing it or 2 minutes without an answer
  = Cancel). Never an osascript dialog: it is not J-MOUNT's, gets no Dock icon and can open behind other windows (user
  2026-12-16: while any J-MOUNT window or question is open, J-MOUNT is in the Dock so it can be found). The one
  exception is the message before the app runs at all (moved out of a download folder): osascript with `activate`.
- Settings apply as they are changed; no Save button. A note says when a change applies on the next connect.

## Panel
Three parts: header, mount list, activity. Width and the limits below are constants at the top of `ui/index.html`.
The panel is as tall as its content up to a maximum and never stretches for a menu or a question: those float over it
and may hang out below (the see-through window behind it grows, the panel does not).
- Header: cloud icon + MOUNT, "+" (add mount), "…" (Settings, Activity, Quit).
- Mount row: status dot (green connected, orange waiting, red problem, grey off), name, switch. A small second line
  appears only when there is something to say: a problem, waiting, or a cache ("3.2 GB cached · frees in 1 h 40 min").
  Clicking the name opens the mount in Finder. A "…" appears on hover with everything else for that mount.
- Compatibility mode (2026-12-16): a mount connected without its own name in Finder (rclone's named mount failed, or an
  older J-MOUNT connected it) shows "Compatibility mode" in red on its second line (tooltip and one notification per
  connect: "<Mount> connected in compatibility mode. Finder favourites may not work right. Switch it off and on to try
  again."). The line stays one line at the panel's width, so no cache size is added to it.
- The switch keeps the position the user clicked until the mount really is there (2026-12-16): the dot pulses orange with
  "Connecting…" or "Disconnecting…" meanwhile, and it never jumps back while a disconnect takes its seconds.
- Order: the user's own (user 2026-12-14). A mount never moves because of what it is doing (connecting, a problem, off);
  the dot and the second line show that. Drag a row up or down to move it; the order is kept in mounts.json, so the
  Finder menu and the other windows follow it. A drag never counts as a click. With many mounts the ones that are off
  fold into one line that opens in place; which ones fold is decided when the panel opens, so a switch does not move a
  row either. With very many a search field appears and also finds mounts that are off. No pagination. The list scrolls.
- Activity is always at the bottom. One status row: "Up to date" or "Uploading N files · time left" on the left, "All
  activity" on the right. Under it the moving files, newest on top, growing to a few rows and then scrolling, and
  shrinking as files leave. A finished file stays at 100% for a few seconds, then fades out, also one that was done
  before it was ever seen moving.
- Mounts in Finder's sidebar (2026-12-16): a mount favourite shows J-MOUNT's own symbol `jmount.cloud.fill` (filled
  cloud, J knocked out; user chose draft B). Finder takes it from the app's Info.plist (`CFBundleSymbolName`,
  src-tauri/Info.plist) because the Finder extension watches the mount; without a symbol the favourite showed a blank
  document. The symbol is a custom SF Symbol: assets/Assets.xcassets/jmount.cloud.fill.symbolset, drawn by
  make-symbols.py (drafts in symbols/), compiled by build-app.sh (actool) into Contents/Resources/Assets.car. Checked in
  the real Finder (dark mode); light mode not checked. Fallback if a macOS ignores it: `externaldrive.connected.to.line.below`.

## Menus
A menu closes on a choice, a click elsewhere, Escape, or a second press of the button that opened it. Pressing another
menu button switches to that menu.

## Cache
- Shown only when a mount has one: size in the panel row and in Mount settings; the timer ("frees in") is when the
  last cached file would be removed if nothing is touched, shown only while the mount is connected and nothing waits
  to upload.
- "Clear cache…" (mount menu, Mount settings) asks one question, disconnects the mount, deletes the copies on the Mac,
  reconnects. It refuses while any file has not reached Google Drive. This must stay true for any future change.

## Buttons and closing
- No Close or Done button: a window closes with the red button or Escape (user, 2026-12-12). Cancel stays where it
  backs out of something (a destructive question, an editor, a wizard).
- One exception: when a job in a window has finished, its main button becomes Close, so the window never keeps offering
  an action that is over.
- A window that does a job has stages, and each stage shows only its own controls (Upload: choose, running, done).

## Other screens
- Mount settings: grouped rows like System Settings, switches, the cache row, a "More" group (Upload templates,
  Remove mount).
- Remove mount: safety checks gate the button, then one question. No typing.
- Add mount: name, sign in, choose a Google Drive and folder; a server: details, then its folders in a list to choose where the mount
  starts, only when the folder was left empty (user 2026-12-30; the same list behind "Choose…" in Change connection). Template editor: J-MOUNT shortcut only.
- Upload: one line says what is being uploaded; pick a template (name, where it goes, what it does with existing
  files); Preview or Upload. While running: progress and Cancel upload only. When done: the result and Close (plus
  Upload again after a problem or a cancel).
- Upload templates: a list with "Templates" and "My name parts". New template starts from something close to it. The
  editor reads top to bottom: where it goes (each folder inside the one above it, text and name parts as chips), what
  you get (a real folder tried live, every file once), options folded to one line that says what each does now. A name
  part is taught by dragging over a real name, with other names shown at once. Escape goes one step back.
  How it all works: docs/upload-templates.md.

## Calls made by the agent (not discussed in detail)
- Fit button instead of taking over the green window button (macOS gives no clean hook for it).
- File sizes: one format everywhere (GB one decimal, MB one decimal below 10, KB and B whole).
- Numbers the user did not give (when off mounts fold, how long a finished file stays) are the agent's; the user's
  own numbers are the search threshold (more than 25 mounts) and room for about six files in the activity list.

## How this page is kept
It describes what exists and what was agreed, not the steps that led there (those are in the git history). When the
maintainer agrees to a new look, word or rule, change the section it belongs to. 
