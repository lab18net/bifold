# ADR-007: Shortcuts in the Go to dialog

## Context

Go to was a bare path field with Tab completion. Reaching another disk meant
typing `/Volumes/…`, and there was no way to keep a folder you visit often. The
request: a list under the field, scrolling when longer than five rows, mounted
volumes by default, and a way to add your own.

## Decision

1. **The model is in core** (`core::places`): `Place`, `PlaceKind` (Home, Volume,
   Custom), `PlaceList` (selection and scroll over the items, `VISIBLE = 5`) and the
   discovery functions. Both front ends only draw it, so they pick, scroll and
   stop at the ends the same way.
2. **Volumes are read when the dialog opens**, not at startup: macOS lists
   `/Volumes` (folders and links to folders, minus dotfiles and `com.apple.*`
   plumbing such as Time Machine snapshots); Linux parses `/proc/mounts` and keeps
   real block devices (not `/dev/loop*`, not `/boot`, not `/snap`) and network file
   systems, deduplicated by mount point. Both parsers take their input as a
   parameter, so tests use fixtures, not the machine's real mounts.
3. **Custom shortcuts are a `[shortcuts]` table in `config.toml`**
   (`label = "path"`), so they can be written by hand and travel with the dotfiles.
   The app adds or removes one entry at a time with `toml_edit`, in place, through
   the same atomic write as the view settings (`Config::set_shortcut_in`,
   `remove_shortcut_in`). That keeps invariant 13: comments and unrelated keys
   stay, a file that does not parse or a `shortcuts` that is not a table is never
   overwritten, and the write happens only when `persist` is on (`--no-config` keeps
   a shortcut for the session). The write is immediate, not at exit, so a crash does
   not lose it.
4. **Adding takes what is in the field.** Ctrl+S saves the folder the field
   names (pre-filled with the current folder, or typed, or Tab-completed), labelled
   with its folder name, numbered when the label is taken, and refused when the
   folder already has a shortcut or does not exist. No second prompt for a label;
   rename it in the file if you want another.
5. **Keys are dialog keys**: Up/Down pick (and put the path in the field, so Enter
   needs no special case), Ctrl+S saves, Delete forgets, like Tab and the run-line
   history; they are not in `[keys]` (invariant 9 lists them). Typing in the field
   drops the pick.

## Consequences

- Custom shortcuts sort alphabetically after the volumes: the config table has no
  stable order for a reader that returns a map. A `Vec` of tables would keep your
  order but is harder to write by hand.
- A shortcut whose folder disappears stays in the list; opening it shows the usual
  "not found" error.
- Home and volumes cannot be removed or hidden. A user who dislikes a volume cannot
  silence it yet.
- Nothing is cached: reading `/Volumes` or `/proc/mounts` is cheap, and a slow or
  stuck network mount could stall `read_dir` on the dialog opening (macOS only
  stats entries of `/Volumes`; Linux only reads a text file).
