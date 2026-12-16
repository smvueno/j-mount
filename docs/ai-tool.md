# AI access to J-MOUNT

An AI program on your Mac can use J-MOUNT: Claude Code, a local model, or a script you write. It can set up
and change mounts, share, make links and shortcuts, and read the status and history. It works through the same
functions as the J-MOUNT windows, so the same safety rules apply to the AI.

- **Local only.** There is no network port. The AI reaches J-MOUNT through a socket file that only your user can use.
- **Off by default.** A new install and an update start with AI access off. Nothing can reach J-MOUNT until you turn it on.
- **Files are not part of it.** The AI reads and writes files in `~/Mounts/<mount>` like any other program.

## Turning it on

Open J-MOUNT, then **App settings → AI on this Mac**, and choose a level:

| Level | What it means |
|---|---|
| **Off** | Nothing can reach J-MOUNT. This is the start state. |
| **Ask** | The AI runs reads and most changes. It asks you before anything that adds, removes or deletes. |
| **Trusted** (recommended) | The AI runs most things. It asks you only for the cases in the table below. |

Only you can switch the level on or up. The AI can only switch it off.

## Connecting an AI program

**Claude Code** (once):

```sh
claude mcp add --scope user jmount -- /Applications/J-MOUNT.app/Contents/MacOS/jmount mcp
```

An AI program sees only three tools, so J-MOUNT adds little to its tool list:

- `jmount_status`: the overview (mounts, uploads, waiting files, errors, the AI level). The AI starts here.
- `jmount_help`: the actions, one line each, grouped; or one action's details and inputs.
- `jmount_do`: runs one action, `{action, args}`. Slow actions return a job; the AI checks it with `job.wait`.

**Scripts and other programs** send one request per action. The arguments are JSON on standard input:

```sh
echo '{}' | /Applications/J-MOUNT.app/Contents/MacOS/jmount call status
/Applications/J-MOUNT.app/Contents/MacOS/jmount list    # every action with its inputs
```

- `jmount` exits with 0 when the answer is ok, and 1 otherwise.
- Arguments only come through standard input, never on the command line, so a password does not show in the
  list of running programs.
- If J-MOUNT is closed, `jmount` starts it and waits up to 20 seconds. Mounts stay connected without the
  window. Only the actions need J-MOUNT to be open.
- `JMOUNT_CLIENT` sets the name the log shows for the caller (default `cli`, or `mcp` for the MCP mode).

An answer is `{"ok":true,"result":…}` or `{"ok":false,"code":"…","error":"one sentence"}`. The codes are
`off`, `unknown_action`, `bad_input`, `refused` (a safety rule said no), `denied` (you said no), `busy` (another
change is running) and `failed`.

## What asks you

Some actions wait for you. In **Trusted**, the AI runs everything in the first rows and asks for the rest.
In **Ask**, it also asks for the rows marked "asks at Ask".

| What the AI wants to do | Trusted | Ask |
|---|---|---|
| Read status, lists, history, settings | runs | runs |
| Connect, disconnect, reload, test, rename, reorder mounts; change harmless settings | runs | runs |
| Remove a mount, empty its cache, start an upload | runs | asks |
| Add a mount (server or Google) | runs | asks |
| Delete a template, clear the history | runs (copy kept 30 days) | asks (copy kept 30 days) |
| Take access away from a person | runs | runs |
| Give access to a person on your approved list (viewer, commenter, editor) | runs | asks |
| Give access to anyone else, or an editor role to anyone not approved | asks | asks |
| Make a view-only "anyone with the link" on a Google Drive | runs, up to the daily limit (default 20, the user sets 0 to 1000), then asks | asks |
| Make a public link on another kind of server, or "anyone can edit" | asks | asks |
| Point a mount somewhere else (server, user, folder, key file), or give it a new password or key | asks | asks |
| Replace the Google sign-in key that is already set | asks | asks |
| Turn AI access off | runs | runs |

- **Approved people** are the email addresses you list in App settings. Sharing with them needs no question in Trusted.
- **View-only links** are on by default in Trusted ("AI may make view-only links"). J-MOUNT counts them per day; the limit is the app setting aiLinksPerDay, changed only by the user (the door refuses it). The read action logs.read gives the AI the end of a mount log (secrets scrubbed).
- Every AI action that changes something gives a notification, unless you have turned notifications off.

### When you are away from the Mac

- A question shows a window for 2 minutes.
- If you do not answer, the question stays in the panel as "N waiting for you" for 24 hours, with Allow and Deny.
- After 24 hours a question not answered counts as Deny.
- The AI gets the state "waiting" and can go on with other work.

## Passwords

Give the AI a password in one of three ways. Use the first two when you can.

- `{"from":"user"}`: J-MOUNT asks you in its own small window. The AI never sees the password.
- `{"from":"file","path":"…","delete":true}`: the AI writes the password to a private file (mode 600) in `/tmp` or
  `$TMPDIR`. J-MOUNT reads only those folders. With `"delete":true` it removes the file after reading.
- `{"from":"value","value":"…"}`: the password passes through the AI. Use it only when you have given the AI that
  password for this task.

Passwords are never written to answers, error texts or the log. The log shows `[secret]` where one was.

## What the AI can never do through this door

- Read a password, token, the Google key, the rclone secret file or the Keychain.
- Change the Keychain protection (App settings → Sign-ins).
- Quit or uninstall J-MOUNT, run "Fix permissions", or open arbitrary files, folders or web addresses.
- Run rclone commands or flags, or change internal settings: the cache folder, the remote name, the root folder,
  the mount type, what a mount can do, or a mount's id.
- Make a second mount for a place that already has one, or remove a mount while files wait to upload.
- Delete, purge, remove duplicates or sync anything on a mount.
- Raise its own level.

## Audit log and safety copies

- Every request is written to `~/Library/Application Support/j-mount/config/ai-log.jsonl` (mode 600) before the
  answer is sent. Each line has the time, the client name, the calling program, the action, the arguments with
  secrets removed, the level the action needed, whether you said yes, and the outcome.
- The log moves to a second file at 2 MB, and keeps one old file. **App settings → Open the AI log** shows it.
- Deleted templates and cleared history are kept for 30 days in `config/trash`.

## Limits

- This protects against an AI that makes a mistake, or that was misled by something it read. It does not protect
  against another program you run as your own user. Such a program can already read J-MOUNT's data folder.
- An AI that controls your screen could click J-MOUNT's question. If that worries you, use **Ask**.
- Only the decisions are tested for the approved-people and view-only-link rules. The first real use against
  Google is still to be checked.

## The actions

Scripts call an action by its name (`jmount call drive.connect`); an AI program runs it with `jmount_do`. Inputs
are listed by `jmount list` and `jmount_help`.

**Reading** (never changes anything)

- `status`: mounts, uploads and waiting files, errors, cache, the AI level, Keychain state
- `drive.list`, `drive.get`: mounts with type, what they can do, folder and settings (never sign-in data)
- `drive.connection`: server details of a server mount, and whether a password is kept (never the password)
- `drive.remove.check`: what would block removing a mount
- `setup.status`: what is still missing on this Mac
- `job.wait`: wait up to 50 seconds for a question or a sign-in to finish
- `actions.list`: every action with its inputs and level
- `key.google.status`: whether a Google sign-in key is set (never the key)
- `settings.get`: the settings the AI may read
- `template.list`, `template.try`, `upload.plan`: templates, a preview of where files would go, a dry run of an upload
- `share.info`: who can see an item on a Google Drive
- `history.list`: finished transfers and deletions
- `google.drives`, `google.folders`: after a Google sign-in, the Google Drives (My Drive and shared drives) and folders of the account

**Mounts**

- `drive.test`: try a server connection without adding it
- `drive.add`: add a server mount (asks in Ask)
- `drive.add_google`: add a Google Drive after sign-in (asks in Ask)
- `drive.connect`, `drive.disconnect`: connect; disconnect cleanly and wait until it is off
- `drive.reload`: re-read a connected mount from the cloud
- `drive.rename`: rename a mount
- `drive.settings.set`: change cache size and hours, minimum free space, read-only, connect at login, VPN only
- `drive.order`: put the mounts in a given order
- `drive.change`: change a server connection (asks when the place or a password changes)
- `drive.clear_cache`: empty a mount's cache, refused while files wait to upload (asks in Ask)
- `drive.remove`: remove a mount from J-MOUNT; never touches the cloud (asks in Ask)

**Sign-ins and keys**

- `key.google.set`: set the Google sign-in key (asks when it replaces one)
- `signin.google.start`: open the browser for your Google sign-in; you choose the account
- `signin.cancel`: cancel a sign-in that waits, or drop a finished one no mount uses

**Settings**

- `settings.set`: change notifications, VPN-only, the junk-file blocker, keeping mounts on quit, the bandwidth
  limit, or set the AI level to Off (never up)

**Templates and uploads**

- `template.save`: save an upload template
- `template.delete`: delete a template (asks in Ask; copy kept 30 days)
- `upload.start`: start an upload with a template (asks in Ask)
- `upload.cancel`: cancel the running upload

**Sharing, links and shortcuts**

- `share.change`: give, change or take away access on a Google Drive, under the rules above
- `link.get`: a link to an item. On a Google Drive it is the item's own link and never asks. On other servers it
  makes a public link and asks
- `shortcut.create`: make a J-MOUNT shortcut for an item on the Desktop

**History**

- `history.clear`: clear the history (asks in Ask; copy kept 30 days)
