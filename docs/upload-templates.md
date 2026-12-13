# Upload templates: how they work

Agreed with the user on 2026-12-12 through a clickable mock-up. Read before changing
templates, name parts or sorting.

## Why
The old editor asked many questions at once, showed patterns such as `{year}/{session}`, and treated Capture One as a special
case nobody could copy. Simple things must be simple, and hard things possible without code.

Failure even if it works: a file lost or uploaded twice, a second look-alike folder on the drive, or a simple template that
needs more than a name and its folders.

## The model
- **Template**: name, drive, a path of folders, which files, what happens to existing files and to the files on the Mac, and
  where a shortcut goes. `config/templates.json`.
- **Folder**: text and name parts, joined. Folders sit inside each other; a file lands once, in the last one.
- **Name part**: text read at every upload. Built in: folder name, folder above, year/month/day (first date found in the
  names, else today), and file information (capture date, camera …). Own ones live in `config/nameparts.json`.
- **Own name part**: read from the folder, the folder above, or a file with a given ending (next to the folder first, then
  inside it). It keeps one or more bits; each bit has a rule learned from what the user dragged over. Rules are tried in
  order. A bit not found is left out; nothing found means the whole name. No such file: stop, or use the folder name.
- **Sorting** is the only thing that splits an upload: a folder for each file type / date / camera, or own rules. The first
  rule that fits decides, the rest goes to "All other files".

## Approaches considered
1. Keep the old editor and add options. Cheap, but more of what was overwhelming.
2. **A path of folders built from name parts (chosen).** One idea covers simple and hard templates.
3. A rule language or scripts. Most powerful, not for this user.

## Where things live
- `src/names.rs`: reading names (dates, rules, learning from examples). The only implementation; the pages ask it through
  commands. No I/O.
- `src/templates.rs`: template → folders, file types, filters, rclone arguments, moving old templates over. No I/O.
- `src/uploads.rs`: storage, commands, uploads.
- `fileinfo/main.swift` → `Resources/bin/jm-fileinfo`: reads capture date and so on with macOS's own readers. A separate
  process, so a broken file cannot take the app down.
- `dev/preview.py` runs the debug build's `--engine` for these commands, so the browser preview uses the real code.

## Safety rules (do not weaken)
- Always rclone copy or move, never sync. Move with "update if newer" is refused.
- A sorted upload is one rclone run per destination with an explicit file list. An empty list is never passed on.
- Before anything is sent: refuse when two files would get the same place (with Move, one would be lost).
- Destinations are made one after the other and must be visible on the drive before files go in, so Google cannot end up with
  two folders of the same name. A folder that exists in the other Unicode spelling (ガ as one or two characters) is reused.
- J-MOUNT's own `GDrive - ….inetloc` shortcuts are never uploaded.
- One destination and no sorting uses the old single run unchanged.

## How it is proven
`cargo test` covers names, folders, filters and refusals. The ignored `e2e_` tests (how to run: the comment above each) do
real uploads: `e2e_sorted_upload` in a throwaway home with a local folder as the drive (copy, move, a selection, refusal,
cancel, a destination that fails, look-alike folders); `e2e_google_no_double_folders` with five tiny files in
`gdrive-test:bench/`. Run both after any change to uploads.

## Limits to know
- Every destination costs a few seconds on Google (make the folder, wait until it shows, then upload).
- "What you get" looks at the first 300 files of a large folder, photos and documents first. Preview in the Upload window
  looks at all.
- Two naming styles need two rules; when no rule fits both, the page says so.

## Choices made by the agent
Files without a date go to "No date". Subfolders are kept inside each destination. Files keep their own names. Letter case is
ignored in filters (`*.psd` also means `.PSD`). The shortcut sits next to the uploaded folder (it used to sit next to the
session file). When files are sorted, it opens the last folder all files share.
