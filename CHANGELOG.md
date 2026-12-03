# Changelog

All notable changes to Bifold are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/). `scripts/release.sh` turns the
`Unreleased` section into a dated release.

## [Unreleased]

## [0.2.0] - 2026-12-03

### Added

- Every input line in the terminal UI is editable, not just append-at-the-end:
  `←`/`→` move the edit point (the terminal's own blinking cursor, also shown
  mid-line), `Home`/`End` and `Ctrl+A`/`E` jump to its ends, `Backspace` and
  `Delete` remove before and at it, `Ctrl+U` clears the line. A long line scrolls
  to keep the edit point visible, and multibyte characters (Russian, Polish) move
  whole. Works in every prompt: copy/move, rename, new folder/file, go to, run
  line and filter. In Go to, `Delete` keeps its meaning of forgetting a shortcut;
  the desktop inputs already had full editing.
- In the run line, `$f` stands for the entry under the cursor in the active pane
  (both front ends): `gzip -9 $f` becomes `gzip -9 'my file.txt'` — one quoted
  word, so names with spaces are safe. Every occurrence expands, and history
  recalls the raw line, so a remembered `$f` command works on whatever is under
  the cursor then.

### Fixed

- Desktop: the file list jumped around when walking through a long listing with the
  keyboard, and the cursor could leave the screen after about 200 entries. The list
  scrolled to a fixed spot on every key press and used the wrong row height. It now
  scrolls only when the cursor leaves the window, by one row of context (or centres
  it after a long jump), and PageUp/PageDown move by what the window actually shows.
- The desktop app showed egui's black "e" icon in Cmd+Tab and the Dock instead of the
  Bifold icon: eframe applies its own default icon at run time over the bundle's, so
  the app now passes its icon explicitly (`crates/gui/assets/icon.png`).

### Added

- Quick view (`v`, action `quick_view`, a **quick view** checkbox on the desktop):
  the passive pane stops listing its folder and instead previews the file under
  the active pane's cursor — text, or a hex dump for binary, through the
  configured previewer. The preview follows the cursor as the selection moves;
  `v` again brings the folder listing back. Session state only, not saved.
- The Go to dialog (`g`) has a shortcuts list: Home, every mounted volume, and your own
  folders from a new `[shortcuts]` table. Five rows show and a longer list scrolls;
  Up/Down pick, Ctrl+S saves the folder in the field as a shortcut, Delete forgets it
  (desktop: click, double-click, ✕ and a save button). Shortcuts are written into the
  config in place, one entry at a time.
- `e` (action `edit`, **Edit** button on the desktop) opens the file under the cursor in
  your editor. Terminal UI: the `editor` setting, `$VISUAL`, `$EDITOR`, then `vi`, on
  the real terminal; desktop: new `gui_editor` setting, else the system's text editor.
- `Up`/`Down` in the run line recall earlier commands (this session only, both front
  ends); the history is a core type, `bifold_core::history`.
- `!` (action `run_command`, and a **Run…** button on the desktop) runs any program or
  shell line in the current folder, on any entry; Enter on an executable still
  offers `./name` as before.

## [0.1.8] - 2026-11-22

### Added

- Project site at <https://lab18net.github.io/bifold/> (`site/`, deployed with GitHub
  Pages); the formulae and the cask now use it as their homepage. Its terminal
  screenshots are captured from the real TUI by `scripts/site-screens.py`.

### Fixed

- The release-metadata check no longer fails CI on man-page style warnings from the
  runner's `mandoc`; only real errors fail it, and the lint output is printed.

## [0.1.0] - 2026-11-22

First public release.

### Fixed

- Running the test suite rewrote the developer's real `~/.config/bifold/config.toml`
  (theme, sort, directories); config saving is now off unless the binary turns it on.

### Added

- Homebrew cask `bifold-app` that installs the prebuilt `Bifold.app` from the
  GitHub release (`brew install --cask lab18net/tap/bifold-app`).
- `Bifold.app` for macOS: `scripts/package-macos.sh` (or `make app`) bundles the
  desktop UI with its icon into an ad-hoc signed app and a zip; release builds
  attach the zip to the GitHub release.
- Two-pane file manager with two front ends on one shared core: a full-screen
  terminal UI (`bifold`) and a native desktop window (`bifold-gui`).
- Independent panes, navigation with history, sorting (name / size / time /
  kind, folders first, reversible), hidden-file toggle, quick filter with `*`
  and `?` globs, multi-select.
- Copy and move between panes in a background thread with progress and cancel;
  one transfer at a time; a name clash never overwrites; symlinks are copied as
  links and never followed.
- Delete goes to the trash (`~/.Trash`, or `$BIFOLD_TRASH_DIR`) by default,
  with confirmation; permanent deletion only when the config says so.
- Viewer in the lf style: text as text, binary files as a hex dump, or an
  external `previewer` command (same arguments as lf) with a time limit and
  output cap.
- Key bindings are data: one keymap for both front ends, rebindable in
  `[keys]` / `[viewer_keys]` of `~/.config/bifold/config.toml`
  (`--dump-keys` prints the effective map).
- Colour themes: `bifold`, `terminal`, `nord`, `gruvbox`, `gruvbox-light`,
  `solarized`, `solarized-light` (herdr palettes), plus user themes in
  `~/.config/bifold/themes/` with `extends`.
- `h` opens a tabbed one-screen help generated from the live keymap.
- Enter on an executable opens an editable run line; `Ctrl+O` switches to the
  real terminal (desktop: shows the last command's output).
- Tab completion in every text input (folders, names, paths with shell
  quoting, programs on `PATH`); `Shift+Tab` goes back.
- `H` hides the key-hint line (`show_hints` in the config).
- The config file is edited in place on exit: comments, unknown keys and
  ordering are preserved, only changed settings are written, and a file that
  does not parse is never overwritten.
- Man pages `bifold(1)` and `bifold-gui(1)`; Homebrew formulae for a tap.

[Unreleased]: https://github.com/lab18net/bifold/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/lab18net/bifold/compare/v0.1.8...v0.2.0
[0.1.8]: https://github.com/lab18net/bifold/compare/v0.1.0...v0.1.8
[0.1.0]: https://github.com/lab18net/bifold/releases/tag/v0.1.0
