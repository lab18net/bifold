//! UI-agnostic application state plus the keyboard contract for the TUI.

use std::path::PathBuf;

use bifold_core::complete::{Completer, InputKind, Tab};
use bifold_core::error::Result;
use bifold_core::fsops::{self, DeleteMode};
use bifold_core::help;
use bifold_core::history::Recall;
use bifold_core::keys::{Action, Key, KeySpec, ViewerAction};
use bifold_core::places::{self, PlaceKind, PlaceList};
use bifold_core::preview::{Preview, PreviewKind};
use bifold_core::session::Session;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptKind {
    Filter,
    GoTo,
    MkDir,
    NewFile,
    Rename,
    CopyTo,
    MoveTo,
    /// Command line to run in the active folder (Enter on an executable).
    Run,
}

impl PromptKind {
    fn title(self) -> &'static str {
        match self {
            Self::Filter => "Filter",
            Self::GoTo => "Go to",
            Self::MkDir => "New folder",
            Self::NewFile => "New file",
            Self::Rename => "Rename",
            Self::CopyTo => "Copy to",
            Self::MoveTo => "Move to",
            Self::Run => "Run",
        }
    }

    /// What Tab completes in this prompt.
    pub fn input_kind(self) -> InputKind {
        match self {
            Self::GoTo | Self::CopyTo | Self::MoveTo => InputKind::Dir,
            Self::Run => InputKind::Command,
            Self::Filter | Self::MkDir | Self::NewFile | Self::Rename => InputKind::Path,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Filter => "pattern",
            Self::GoTo => "path",
            Self::MkDir | Self::NewFile | Self::Rename => "name",
            Self::CopyTo | Self::MoveTo => "destination",
            Self::Run => "$",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Prompt {
    pub kind: PromptKind,
    pub value: String,
    pub title: String,
    /// Tab completion state, and what the last Tab press has to show.
    pub completer: Completer,
    pub tab: Tab,
    /// Up/Down through earlier commands (the run line only).
    pub recall: Recall,
    /// The shortcuts list under the Go to field (Go to only).
    pub places: Option<PlaceList>,
    /// A line for the dialog's footer: what Ctrl+S / Delete just did.
    pub notice: Option<String>,
    /// Where the edit point sits in `value`: a byte index on a char boundary
    /// (== `value.len()` when at the end). Editing happens here, not at the end.
    pub cursor: usize,
}

impl Prompt {
    /// The text was edited by hand: no shortcut is picked and the footer note is stale.
    fn forget_pick(&mut self) {
        if let Some(list) = self.places.as_mut() {
            list.clear_selection();
        }
        self.notice = None;
    }

    /// Replace the whole line (a recall, a completion, a picked shortcut):
    /// the edit point goes to the end.
    pub fn set_value(&mut self, text: String) {
        self.cursor = text.len();
        self.value = text;
    }

    /// Move the edit point one character left, if there is one.
    pub fn cursor_left(&mut self) {
        if let Some((at, _)) = self.value[..self.cursor].char_indices().next_back() {
            self.cursor = at;
        }
    }

    /// Move the edit point one character right, if there is one.
    pub fn cursor_right(&mut self) {
        if let Some(ch) = self.value[self.cursor..].chars().next() {
            self.cursor += ch.len_utf8();
        }
    }

    /// Delete the character before the edit point.
    pub fn delete_back(&mut self) {
        if let Some((at, _)) = self.value[..self.cursor].char_indices().next_back() {
            self.value.drain(at..self.cursor);
            self.cursor = at;
        }
    }

    /// Delete the character at the edit point.
    pub fn delete_ahead(&mut self) {
        if let Some(ch) = self.value[self.cursor..].chars().next() {
            self.value.drain(self.cursor..self.cursor + ch.len_utf8());
        }
    }

    /// Type a character at the edit point.
    pub fn insert(&mut self, ch: char) {
        self.value.insert(self.cursor, ch);
        self.cursor += ch.len_utf8();
    }
}

#[derive(Debug, Clone)]
pub enum ConfirmAction {
    Delete {
        targets: Vec<PathBuf>,
        mode: DeleteMode,
    },
}

#[derive(Debug, Clone)]
pub struct Confirm {
    pub title: String,
    pub body: String,
    pub action: ConfirmAction,
}

#[derive(Debug, Clone)]
pub struct Viewer {
    pub preview: Preview,
    pub scroll: usize,
    pub wrap: bool,
}

/// Quick view: what the passive pane shows — the file under the active pane's
/// cursor, kept in step with it by [`App::refresh_quick`].
#[derive(Debug, Clone)]
pub struct QuickPreview {
    /// The entry the current content belongs to (`None`: nothing viewable).
    pub target: Option<PathBuf>,
    /// The cells the content was laid out for; a resize reloads it.
    pub width: u16,
    pub height: u16,
    pub preview: Option<Preview>,
    /// Why there is no preview (a folder under the cursor, a read error…).
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub enum Mode {
    #[default]
    Normal,
    Prompt(Prompt),
    Confirm(Confirm),
    Progress,
    Viewer(Viewer),
    Help(usize),
}

pub struct App {
    pub session: Session,
    pub mode: Mode,
    pub should_quit: bool,
    /// Rows visible per pane, published by the renderer.
    pub viewport: [usize; 2],
    /// Whether quitting writes the config file. Off by default so tests and
    /// embedders never touch the real one; `main` turns it on (unless
    /// `--no-config`).
    pub persist: bool,
    /// A command the user confirmed in the run prompt. The event loop owns the
    /// terminal, so it takes this, suspends the UI and runs it.
    pub pending_run: Option<(String, PathBuf)>,
    /// An editor command for the file under the cursor, taken by the event loop
    /// like `pending_run`, but it returns as soon as the editor exits.
    pub pending_edit: Option<(String, PathBuf)>,
    /// Ctrl+O: the event loop should switch to the real terminal.
    pub show_terminal: bool,
    /// Quick view content for the passive pane ([`None`] until it is drawn).
    pub quick: Option<QuickPreview>,
}

impl App {
    pub fn new(session: Session) -> Self {
        Self {
            session,
            mode: Mode::Normal,
            should_quit: false,
            viewport: [20, 20],
            persist: false,
            pending_run: None,
            pending_edit: None,
            show_terminal: false,
            quick: None,
        }
    }

    /// Bring the quick-view pane in step with the cursor: reload the file only
    /// when the entry under the cursor, the active pane or the pane size
    /// changed. Called by the renderer, which knows the real area.
    pub fn refresh_quick(&mut self, width: u16, height: u16) {
        let target = self.session.pane().cursor_entry().map(|e| e.path.clone());
        if let Some(quick) = &self.quick
            && quick.target == target
            && quick.width == width
            && quick.height == height
        {
            return;
        }
        let (preview, error) = match self.session.quick_view_preview(width, height) {
            Ok(preview) => (Some(preview), None),
            Err(err) => (None, Some(err.to_string())),
        };
        self.quick = Some(QuickPreview {
            target,
            width,
            height,
            preview,
            error,
        });
    }

    pub fn tick(&mut self) {
        if self.session.poll_jobs().is_some() && matches!(self.mode, Mode::Progress) {
            self.mode = Mode::Normal;
        }
    }

    pub fn set_message(&mut self, message: impl Into<String>) {
        self.session.message = Some(message.into());
    }

    pub fn save_state(&mut self) {
        if !self.persist {
            return;
        }
        let _ = self.session.save_config();
    }

    // -- key dispatch -------------------------------------------------------

    pub fn on_key(&mut self, key: KeyEvent) {
        let mode = std::mem::take(&mut self.mode);
        self.mode = match mode {
            Mode::Normal => self.handle_normal(key),
            Mode::Prompt(prompt) => self.handle_prompt(key, prompt),
            Mode::Confirm(confirm) => self.handle_confirm(key, confirm),
            Mode::Progress => self.handle_progress(key),
            Mode::Viewer(viewer) => self.handle_viewer(key, viewer),
            Mode::Help(tab) => self.handle_help(key, tab),
        };
    }

    fn handle_normal(&mut self, key: KeyEvent) -> Mode {
        let spec = key_spec(key);
        // Fixed key: works whatever the keymap says.
        if spec.as_ref().is_some_and(help::is_help_key) {
            return Mode::Help(0);
        }
        let Some(action) = spec.and_then(|spec| self.session.keymap.action(&spec)) else {
            return Mode::Normal;
        };
        let pane_height = self.viewport[self.session.active].max(1);
        if self.session.apply(action, pane_height) {
            return Mode::Normal;
        }

        match action {
            Action::Quit => {
                self.request_quit();
                Mode::Normal
            }
            Action::Open => self.open_cursor(),
            Action::View => self.open_viewer(false),
            Action::ViewHex => self.open_viewer(true),
            Action::LastOutput => self.show_terminal(),
            Action::RunCommand => self.prompt(PromptKind::Run, Some(String::new())),
            Action::Rename => self.prompt(PromptKind::Rename, None),
            Action::Edit => {
                match self.session.edit_command(false) {
                    Ok(command) => {
                        self.pending_edit = Some((command, self.session.pane().path.clone()));
                    }
                    Err(err) => self.set_message(format!("error: {err}")),
                }
                Mode::Normal
            }
            Action::Copy => self.prompt(PromptKind::CopyTo, None),
            Action::Move => self.prompt(PromptKind::MoveTo, None),
            Action::MkDir => self.prompt(PromptKind::MkDir, None),
            Action::NewFile => self.prompt(PromptKind::NewFile, None),
            Action::Delete => self.confirm_delete(),
            Action::Filter => {
                let current = self.session.pane().filter.clone();
                self.prompt(PromptKind::Filter, Some(current))
            }
            Action::GoTo => {
                let here = self.session.pane().path.display().to_string();
                self.prompt(PromptKind::GoTo, Some(here))
            }
            Action::Help => Mode::Help(0),
            _ => Mode::Normal,
        }
    }

    fn handle_prompt(&mut self, key: KeyEvent, mut prompt: Prompt) -> Mode {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => {
                if prompt.kind == PromptKind::Filter {
                    self.session.pane_mut().set_filter("");
                }
                Mode::Normal
            }
            KeyCode::Enter => self.submit_prompt(&prompt),
            // Tab completion is a dialog key: fixed, not in the keymap.
            KeyCode::Tab | KeyCode::BackTab => {
                let backwards = key.code == KeyCode::BackTab;
                let cwd = self.session.pane().path.clone();
                let result =
                    prompt
                        .completer
                        .tab(prompt.kind.input_kind(), &prompt.value, &cwd, backwards);
                if let Some(text) = result.text.clone() {
                    prompt.set_value(text);
                    prompt.recall.reset();
                    prompt.forget_pick();
                }
                prompt.tab = result;
                Mode::Prompt(prompt)
            }
            // Go to: Up/Down pick a shortcut, Ctrl+S saves the path in the field as
            // one, Delete forgets the selected custom one. Dialog keys, fixed.
            KeyCode::Up | KeyCode::Down if prompt.places.is_some() => {
                let new_path = if let Some(list) = prompt.places.as_mut() {
                    let picked = if key.code == KeyCode::Up {
                        list.up()
                    } else {
                        list.down()
                    };
                    let new_path = picked.map(|place| place.path.clone());
                    list.window(places::VISIBLE);
                    new_path
                } else {
                    None
                };
                if let Some(path) = new_path {
                    prompt.set_value(path);
                }
                prompt.tab = Tab::default();
                prompt.notice = None;
                Mode::Prompt(prompt)
            }
            KeyCode::Char('s') if ctrl && prompt.places.is_some() => {
                prompt.notice = Some(
                    match self.session.add_shortcut(self.persist, &prompt.value) {
                        Ok(place) => {
                            let note = format!("saved as \"{}\"", place.label);
                            if let Some(list) = prompt.places.as_mut() {
                                list.add_custom(place);
                                list.window(places::VISIBLE);
                            }
                            note
                        }
                        Err(err) => format!("not saved: {err}"),
                    },
                );
                Mode::Prompt(prompt)
            }
            KeyCode::Delete if prompt.places.is_some() => {
                let selected_kind = prompt
                    .places
                    .as_ref()
                    .and_then(|l| l.selected_place())
                    .map(|p| p.kind);
                prompt.notice = Some(match selected_kind {
                    Some(PlaceKind::Custom) => {
                        let removed = prompt
                            .places
                            .as_mut()
                            .and_then(PlaceList::remove_selected_custom);
                        match removed {
                            Some(place) => {
                                match self.session.remove_shortcut(self.persist, &place.label) {
                                    Ok(()) => format!("removed \"{}\"", place.label),
                                    Err(err) => format!("removed from the list only: {err}"),
                                }
                            }
                            None => String::new(),
                        }
                    }
                    Some(_) => "only your own shortcuts can be removed".to_string(),
                    None => "pick one of your shortcuts first (↑↓)".to_string(),
                });
                Mode::Prompt(prompt)
            }
            // Up/Down recall earlier commands in the run line: dialog keys, fixed.
            KeyCode::Up | KeyCode::Down if prompt.kind == PromptKind::Run => {
                let history = &self.session.history;
                let recalled = if key.code == KeyCode::Up {
                    prompt.recall.older(history, &prompt.value)
                } else {
                    prompt.recall.newer(history, &prompt.value)
                };
                if let Some(text) = recalled {
                    prompt.set_value(text);
                    prompt.tab = Tab::default();
                }
                Mode::Prompt(prompt)
            }
            // Line editing: fixed dialog keys, like Tab. ←/→ move, Home/End
            // (and the readline Ctrl+A / Ctrl+E) jump, Delete removes forward
            // — in Go to it keeps its meaning of forgetting a shortcut.
            KeyCode::Left => {
                prompt.cursor_left();
                Mode::Prompt(prompt)
            }
            KeyCode::Right => {
                prompt.cursor_right();
                Mode::Prompt(prompt)
            }
            KeyCode::Home => {
                prompt.cursor = 0;
                Mode::Prompt(prompt)
            }
            KeyCode::End => {
                prompt.cursor = prompt.value.len();
                Mode::Prompt(prompt)
            }
            // The readline spelling of Home / End.
            KeyCode::Char('a') if ctrl => {
                prompt.cursor = 0;
                Mode::Prompt(prompt)
            }
            KeyCode::Char('e') if ctrl => {
                prompt.cursor = prompt.value.len();
                Mode::Prompt(prompt)
            }
            KeyCode::Delete if prompt.places.is_none() => {
                prompt.delete_ahead();
                prompt.recall.reset();
                prompt.forget_pick();
                prompt.tab = Tab::default();
                Mode::Prompt(prompt)
            }
            KeyCode::Backspace => {
                prompt.delete_back();
                prompt.recall.reset();
                prompt.forget_pick();
                prompt.tab = Tab::default();
                Mode::Prompt(prompt)
            }
            KeyCode::Char('u') if ctrl => {
                prompt.value.clear();
                prompt.cursor = 0;
                prompt.recall.reset();
                prompt.forget_pick();
                prompt.tab = Tab::default();
                Mode::Prompt(prompt)
            }
            KeyCode::Char(ch) if !ctrl => {
                prompt.insert(ch);
                prompt.recall.reset();
                prompt.forget_pick();
                prompt.tab = Tab::default();
                Mode::Prompt(prompt)
            }
            _ => Mode::Prompt(prompt),
        }
    }

    fn handle_confirm(&mut self, key: KeyEvent, confirm: Confirm) -> Mode {
        match key.code {
            KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => {
                let result = match confirm.action {
                    ConfirmAction::Delete { targets, mode } => {
                        self.session.start_delete(&targets, mode)
                    }
                };
                match result {
                    Ok(()) => Mode::Progress,
                    Err(err) => {
                        self.set_message(format!("error: {err}"));
                        Mode::Normal
                    }
                }
            }
            _ => Mode::Normal,
        }
    }

    fn handle_progress(&mut self, key: KeyEvent) -> Mode {
        match key.code {
            KeyCode::Esc | KeyCode::Char('c') => {
                self.session.cancel_job();
                Mode::Progress
            }
            KeyCode::Enter | KeyCode::Char('q') => {
                if self.session.jobs.is_busy() {
                    self.set_message("cancel the transfer first (Esc)");
                    Mode::Progress
                } else {
                    Mode::Normal
                }
            }
            _ => Mode::Progress,
        }
    }

    fn handle_viewer(&mut self, key: KeyEvent, mut viewer: Viewer) -> Mode {
        let page = self.viewport[self.session.active].max(1);
        let max_scroll = viewer.preview.lines.len().saturating_sub(1);
        let Some(action) = key_spec(key).and_then(|spec| self.session.keymap.viewer_action(&spec))
        else {
            return Mode::Viewer(viewer);
        };
        match action {
            ViewerAction::Close => return Mode::Normal,
            ViewerAction::Down => viewer.scroll = (viewer.scroll + 1).min(max_scroll),
            ViewerAction::Up => viewer.scroll = viewer.scroll.saturating_sub(1),
            ViewerAction::PageDown => viewer.scroll = (viewer.scroll + page).min(max_scroll),
            ViewerAction::PageUp => viewer.scroll = viewer.scroll.saturating_sub(page),
            ViewerAction::Top => viewer.scroll = 0,
            ViewerAction::Bottom => viewer.scroll = max_scroll,
            ViewerAction::ToggleWrap => viewer.wrap = !viewer.wrap,
            ViewerAction::ToggleHex => {
                let want_hex = viewer.preview.kind != PreviewKind::Hex;
                let (width, height) = viewer_area();
                match self
                    .session
                    .preview(&viewer.preview.path.clone(), width, height, want_hex)
                {
                    Ok(preview) => {
                        viewer.preview = preview;
                        viewer.scroll = 0;
                    }
                    Err(err) => self.set_message(format!("error: {err}")),
                }
            }
        }
        Mode::Viewer(viewer)
    }

    fn handle_help(&mut self, key: KeyEvent, tab: usize) -> Mode {
        let count = help::TITLES.len();
        let spec = key_spec(key);
        let closes = spec.as_ref().is_some_and(|s| {
            help::is_help_key(s)
                || matches!(
                    s.key,
                    Key::Esc | Key::Char('q') | Key::Char('?') | Key::Enter
                )
                || self.session.keymap.action(s) == Some(Action::Help)
        });
        if closes {
            return Mode::Normal;
        }
        let tab = match key.code {
            KeyCode::Right | KeyCode::Tab | KeyCode::Char('l') => help::step(tab, 1, count),
            KeyCode::Left | KeyCode::BackTab => help::step(tab, -1, count),
            KeyCode::Home => 0,
            KeyCode::End => count - 1,
            KeyCode::Char(c @ '1'..='9') if (c as usize - '1' as usize) < count => {
                c as usize - '1' as usize
            }
            _ => tab,
        };
        Mode::Help(tab)
    }

    // -- actions ------------------------------------------------------------

    fn request_quit(&mut self) {
        if self.session.jobs.is_busy() {
            self.set_message("transfer running — press Esc in the progress dialog to cancel");
            return;
        }
        self.should_quit = true;
    }

    fn prompt(&mut self, kind: PromptKind, prefill: Option<String>) -> Mode {
        let value = prefill.unwrap_or_else(|| match kind {
            PromptKind::MkDir | PromptKind::NewFile => String::new(),
            PromptKind::Rename => self
                .session
                .pane()
                .cursor_entry()
                .map(|entry| entry.name.clone())
                .unwrap_or_default(),
            PromptKind::CopyTo | PromptKind::MoveTo => {
                self.session.target_dir().display().to_string()
            }
            _ => String::new(),
        });
        let title = match kind {
            PromptKind::CopyTo | PromptKind::MoveTo => {
                format!(
                    "{} {} item(s)",
                    kind.title(),
                    self.session.pane().targets().len()
                )
            }
            PromptKind::Run => format!("Run in {}", self.session.pane().path.display()),
            _ => kind.title().to_string(),
        };
        Mode::Prompt(Prompt {
            kind,
            value: value.clone(),
            cursor: value.len(),
            title,
            completer: Completer::default(),
            tab: Tab::default(),
            recall: Recall::default(),
            places: (kind == PromptKind::GoTo).then(|| self.session.place_list()),
            notice: None,
        })
    }

    fn submit_prompt(&mut self, prompt: &Prompt) -> Mode {
        let value = prompt.value.trim().to_string();
        let mut starts_job = false;

        let result: Result<()> = match prompt.kind {
            PromptKind::Filter => {
                self.session.pane_mut().set_filter(value);
                Ok(())
            }
            PromptKind::GoTo => match fsops::resolve_dir(&value) {
                Ok(dir) => self.session.pane_mut().navigate(&dir),
                Err(err) => Err(err),
            },
            PromptKind::MkDir => {
                if value.is_empty() {
                    return self.fail("folder name cannot be empty");
                }
                self.session.make_dir(&value).map(|_| ())
            }
            PromptKind::Run => {
                if value.is_empty() {
                    return self.fail("command cannot be empty");
                }
                // History keeps the raw line (with `$f`); only the command
                // that runs gets it expanded to the entry under the cursor.
                self.session.history.push(&value);
                let command = self.session.expand_run_placeholders(&value);
                self.pending_run = Some((command, self.session.pane().path.clone()));
                Ok(())
            }
            PromptKind::NewFile => {
                if value.is_empty() {
                    return self.fail("file name cannot be empty");
                }
                self.session.make_file(&value).map(|_| ())
            }
            PromptKind::Rename => {
                if value.is_empty() {
                    return self.fail("new name cannot be empty");
                }
                self.session.rename_cursor(&value).map(|_| ())
            }
            PromptKind::CopyTo | PromptKind::MoveTo => match fsops::resolve_dir(&value) {
                Ok(dest) => {
                    let targets = self.session.pane().targets();
                    starts_job = true;
                    match prompt.kind {
                        PromptKind::CopyTo => self.session.start_copy(&targets, &dest),
                        _ => self.session.start_move(&targets, &dest),
                    }
                }
                Err(err) => Err(err),
            },
        };

        match result {
            Ok(()) => {
                if starts_job && self.session.jobs.is_busy() {
                    Mode::Progress
                } else {
                    Mode::Normal
                }
            }
            Err(err) => self.fail(format!("error: {err}")),
        }
    }

    fn fail(&mut self, message: impl Into<String>) -> Mode {
        self.set_message(message);
        Mode::Normal
    }

    fn open_cursor(&mut self) -> Mode {
        let Some(entry) = self.session.pane().cursor_entry().cloned() else {
            return Mode::Normal;
        };
        if entry.is_dir() {
            if let Err(err) = self.session.pane_mut().descend() {
                self.set_message(format!("error: {err}"));
            }
            Mode::Normal
        } else if let Some(command) = self.session.run_suggestion() {
            // Executable: offer an editable run line, like a shell prompt.
            self.prompt(PromptKind::Run, Some(command))
        } else {
            self.viewer_for(&entry.path, false)
        }
    }

    /// Ctrl+O: switch to the real terminal as it is. The event loop owns the
    /// terminal, so it takes `show_terminal`, leaves the alternate screen and
    /// waits for a key. No command needs to have run: it is the plain terminal.
    fn show_terminal(&mut self) -> Mode {
        self.show_terminal = true;
        Mode::Normal
    }

    fn open_viewer(&mut self, hex: bool) -> Mode {
        let Some(entry) = self.session.pane().cursor_entry().cloned() else {
            return Mode::Normal;
        };
        if entry.is_dir() {
            self.set_message("F3 works on files; use Enter to open a folder");
            return Mode::Normal;
        }
        self.viewer_for(&entry.path, hex)
    }

    fn viewer_for(&mut self, path: &std::path::Path, hex: bool) -> Mode {
        let (width, height) = viewer_area();
        match self.session.preview(path, width, height, hex) {
            Ok(preview) => Mode::Viewer(Viewer {
                preview,
                scroll: 0,
                wrap: false,
            }),
            Err(err) => self.fail(format!("error: {err}")),
        }
    }

    fn confirm_delete(&mut self) -> Mode {
        let targets = self.session.pane().targets();
        if targets.is_empty() {
            return self.fail("nothing to delete");
        }
        let mode = self.session.config.delete_mode();
        if !self.session.config.confirm_delete {
            return match self.session.start_delete(&targets, mode) {
                Ok(()) => Mode::Progress,
                Err(err) => self.fail(format!("error: {err}")),
            };
        }
        let where_to = match mode {
            DeleteMode::Trash => "the trash",
            DeleteMode::Permanent => "permanent deletion",
        };
        Mode::Confirm(Confirm {
            title: "Delete".to_string(),
            body: format!(
                "{} item(s) — {}.\n\n[y] confirm    [n] cancel",
                targets.len(),
                where_to
            ),
            action: ConfirmAction::Delete { targets, mode },
        })
    }
}

/// Translate a terminal key event into the shared key vocabulary.
pub fn key_spec(key: KeyEvent) -> Option<KeySpec> {
    let code = match key.code {
        KeyCode::Char(c) => Key::Char(c),
        KeyCode::Enter => Key::Enter,
        KeyCode::Esc => Key::Esc,
        KeyCode::Tab | KeyCode::BackTab => Key::Tab,
        KeyCode::Backspace => Key::Backspace,
        KeyCode::Delete => Key::Delete,
        KeyCode::Insert => Key::Insert,
        KeyCode::Up => Key::Up,
        KeyCode::Down => Key::Down,
        KeyCode::Left => Key::Left,
        KeyCode::Right => Key::Right,
        KeyCode::Home => Key::Home,
        KeyCode::End => Key::End,
        KeyCode::PageUp => Key::PageUp,
        KeyCode::PageDown => Key::PageDown,
        KeyCode::F(n) => Key::F(n),
        _ => return None,
    };
    Some(KeySpec::new(
        code,
        key.modifiers.contains(KeyModifiers::CONTROL),
        key.modifiers.contains(KeyModifiers::ALT),
        key.modifiers.contains(KeyModifiers::SHIFT) || key.code == KeyCode::BackTab,
    ))
}

/// Cells inside the viewer's border, passed to the previewer as width/height.
fn viewer_area() -> (u16, u16) {
    let (cols, rows) = crossterm::terminal::size().unwrap_or((80, 24));
    (cols.saturating_sub(2).max(1), rows.saturating_sub(2).max(1))
}

#[cfg(test)]
mod tests {
    use bifold_core::session::{LEFT, RIGHT};
    use std::fs;

    use bifold_core::session::Session;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn key_with_ctrl(ch: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL)
    }

    fn fixture() -> (tempfile::TempDir, App) {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("left")).unwrap();
        fs::create_dir(dir.path().join("right")).unwrap();
        fs::write(dir.path().join("left/a.txt"), b"hello").unwrap();
        let session = Session::new_at(&dir.path().join("left"), &dir.path().join("right"));
        (dir, App::new(session))
    }

    #[test]
    fn a_new_app_never_writes_the_config_file() {
        // Tests and quit paths must not touch ~/.config/bifold; only `main` opts in.
        let (_dir, app) = fixture();
        assert!(!app.persist);
    }

    #[test]
    fn tab_switches_panes() {
        let (_dir, mut app) = fixture();
        assert_eq!(app.session.active, LEFT);
        app.on_key(key(KeyCode::Tab));
        assert_eq!(app.session.active, RIGHT);
        app.on_key(key(KeyCode::Tab));
        assert_eq!(app.session.active, LEFT);
    }

    #[test]
    fn enter_opens_directory_and_backspace_returns() {
        let (dir, mut app) = fixture();
        app.session.pane_mut().navigate(dir.path()).unwrap();
        let sub = app
            .session
            .pane()
            .entries
            .iter()
            .position(|e| e.name == "left")
            .unwrap();
        app.session.pane_mut().cursor = sub;
        app.on_key(key(KeyCode::Enter));
        assert_eq!(
            app.session.pane().path,
            fs::canonicalize(dir.path().join("left")).unwrap()
        );
        app.on_key(key(KeyCode::Backspace));
        assert_eq!(
            app.session.pane().path,
            fs::canonicalize(dir.path()).unwrap()
        );
    }

    #[test]
    fn typing_in_prompt_builds_a_folder() {
        let (dir, mut app) = fixture();
        app.on_key(key(KeyCode::F(7)));
        for ch in "newdir".chars() {
            app.on_key(key(KeyCode::Char(ch)));
        }
        app.on_key(key(KeyCode::Enter));
        assert!(
            fs::canonicalize(dir.path().join("left/newdir"))
                .unwrap()
                .is_dir(),
            "folder created by the prompt"
        );
        assert!(matches!(app.mode, Mode::Normal));
    }

    #[test]
    fn escape_cancels_a_prompt() {
        let (_dir, mut app) = fixture();
        app.on_key(key(KeyCode::F(7)));
        app.on_key(key(KeyCode::Char('x')));
        app.on_key(key(KeyCode::Esc));
        assert!(matches!(app.mode, Mode::Normal));
    }

    #[test]
    fn filter_prompt_narrows_the_listing() {
        let (dir, mut app) = fixture();
        fs::write(dir.path().join("left/b.md"), b"x").unwrap();
        app.session.pane_mut().reload();
        app.on_key(key(KeyCode::Char('/')));
        for ch in "*.md".chars() {
            app.on_key(key(KeyCode::Char(ch)));
        }
        app.on_key(key(KeyCode::Enter));
        assert_eq!(app.session.pane().entries.len(), 1);
        assert_eq!(app.session.pane().entries[0].name, "b.md");
        app.on_key(key(KeyCode::Esc));
        assert_eq!(app.session.pane().entries.len(), 2);
    }

    #[test]
    fn delete_asks_for_confirmation_and_starts_a_job() {
        let (_dir, mut app) = fixture();
        app.on_key(key(KeyCode::F(8)));
        assert!(matches!(app.mode, Mode::Confirm(_)));
        app.on_key(key(KeyCode::Char('y')));
        assert!(matches!(app.mode, Mode::Progress));
    }

    #[test]
    fn quit_is_blocked_while_a_job_runs() {
        let (_dir, mut app) = fixture();
        app.session.jobs.start("fake", 0, 0, |_ctx| {
            std::thread::sleep(std::time::Duration::from_millis(300));
            Ok(bifold_core::fsops::OpStats::default())
        });
        app.on_key(key(KeyCode::Char('q')));
        assert!(!app.should_quit);
        app.session.cancel_job();
        app.session.jobs.poll();
    }

    #[test]
    fn viewer_opens_for_files() {
        let (_dir, mut app) = fixture();
        app.on_key(key(KeyCode::F(3)));
        match &app.mode {
            Mode::Viewer(viewer) => {
                assert!(viewer.preview.plain_lines().iter().any(|l| l == "hello"))
            }
            other => panic!("expected viewer, got {other:?}"),
        }
        app.on_key(key(KeyCode::Esc));
        assert!(matches!(app.mode, Mode::Normal));
    }

    #[test]
    fn v_toggles_quick_view_and_the_cursor_moves_it() {
        let (dir, mut app) = fixture();
        fs::write(dir.path().join("left/b.txt"), b"second").unwrap();
        app.session.pane_mut().reload();

        app.on_key(key(KeyCode::Char('v')));
        assert!(app.session.quick_view);
        app.on_key(key(KeyCode::Char('v')));
        assert!(!app.session.quick_view, "the same key turns it off");

        app.on_key(key(KeyCode::Char('v')));
        app.on_key(key(KeyCode::Down));
        app.refresh_quick(40, 10);
        let quick = app.quick.as_ref().expect("refreshed");
        let preview = quick.preview.as_ref().expect("a file is under the cursor");
        assert_eq!(preview.title(), "b.txt");
        assert_eq!(preview.plain_lines(), ["second"]);
        assert!(quick.error.is_none());

        // An unchanged cursor and size reload nothing: the file even changed on
        // disk in the meantime, and the pane keeps what it loaded before.
        fs::write(dir.path().join("left/b.txt"), b"rewritten").unwrap();
        app.refresh_quick(40, 10);
        let preview = app.quick.as_ref().expect("refreshed");
        let preview = preview.preview.as_ref().expect("still a file");
        assert_eq!(
            preview.plain_lines(),
            ["second"],
            "no reload without a change"
        );

        // A folder under the cursor shows the reason instead of content.
        fs::create_dir(dir.path().join("left/sub")).unwrap();
        app.session.pane_mut().reload();
        let at = app
            .session
            .pane()
            .entries
            .iter()
            .position(|e| e.name == "sub")
            .unwrap();
        app.session.pane_mut().cursor = at;
        app.refresh_quick(40, 10);
        let quick = app.quick.as_ref().expect("refreshed");
        assert!(quick.preview.is_none());
        assert!(
            quick
                .error
                .as_deref()
                .unwrap_or_default()
                .contains("folders"),
            "{:?}",
            quick.error
        );
    }

    #[test]
    fn copy_prompt_prefills_the_other_pane() {
        let (_dir, mut app) = fixture();
        app.on_key(key(KeyCode::F(5)));
        let Mode::Prompt(prompt) = &app.mode else {
            panic!("expected prompt");
        };
        assert_eq!(
            prompt.value,
            fs::canonicalize(app.session.other().path.clone())
                .unwrap()
                .display()
                .to_string()
        );
    }

    #[test]
    fn binary_files_open_as_hex_and_toggle() {
        let (dir, mut app) = fixture();
        fs::write(dir.path().join("left/z.bin"), [0u8, 1, 2, 3, 0xff]).unwrap();
        app.session.pane_mut().reload();
        let at = app
            .session
            .pane()
            .entries
            .iter()
            .position(|e| e.name == "z.bin")
            .unwrap();
        app.session.pane_mut().cursor = at;
        app.on_key(key(KeyCode::F(3)));
        match &app.mode {
            Mode::Viewer(v) => {
                assert_eq!(v.preview.kind, PreviewKind::Hex);
                assert!(v.preview.lines[0].plain().contains("00 01 02 03 ff"));
            }
            other => panic!("expected viewer, got {other:?}"),
        }
        app.on_key(key(KeyCode::Esc));

        // F4 forces hex on a text file; `x` toggles back to text.
        let at = app
            .session
            .pane()
            .entries
            .iter()
            .position(|e| e.name == "a.txt")
            .unwrap();
        app.session.pane_mut().cursor = at;
        app.on_key(key(KeyCode::F(4)));
        assert!(matches!(&app.mode, Mode::Viewer(v) if v.preview.kind == PreviewKind::Hex));
        app.on_key(key(KeyCode::Char('x')));
        assert!(matches!(&app.mode, Mode::Viewer(v) if v.preview.kind == PreviewKind::Text));
    }

    #[test]
    fn config_rebinds_keys_in_both_modes() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("left")).unwrap();
        fs::create_dir(dir.path().join("right")).unwrap();
        fs::write(dir.path().join("left/a.txt"), b"hello").unwrap();
        let mut config = bifold_core::config::Config::default();
        config.keys.insert("m".into(), "mkdir".into());
        config.keys.insert("f7".into(), "none".into());
        config.viewer_keys.insert("h".into(), "toggle_hex".into());
        let mut session = Session::new(config);
        let _ = session.panes[LEFT].navigate(&dir.path().join("left"));
        let mut app = App::new(session);

        app.on_key(key(KeyCode::F(7)));
        assert!(matches!(app.mode, Mode::Normal), "f7 was unbound");
        app.on_key(key(KeyCode::Char('m')));
        assert!(matches!(app.mode, Mode::Prompt(_)), "m now opens mkdir");
        app.on_key(key(KeyCode::Esc));

        app.on_key(key(KeyCode::F(3)));
        app.on_key(key(KeyCode::Char('h')));
        assert!(matches!(&app.mode, Mode::Viewer(v) if v.preview.kind == PreviewKind::Hex));
    }

    #[test]
    fn shift_tab_and_uppercase_map_to_specs() {
        let back = KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT);
        assert_eq!(key_spec(back).unwrap().to_string(), "shift+tab");
        let upper = KeyEvent::new(KeyCode::Char('G'), KeyModifiers::SHIFT);
        assert_eq!(key_spec(upper).unwrap().to_string(), "G");
        let ctrl = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL);
        assert_eq!(key_spec(ctrl).unwrap().to_string(), "ctrl+a");
    }

    #[test]
    fn h_is_hard_bound_and_ignores_the_keymap() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("left")).unwrap();
        fs::create_dir(dir.path().join("right")).unwrap();
        let mut config = bifold_core::config::Config::default();
        config.keys.insert("?".into(), "none".into());
        config.keys.insert("h".into(), "delete".into());
        let mut session = Session::with_themes_dir(config, None);
        let _ = session.panes[LEFT].navigate(&dir.path().join("left"));
        let mut app = App::new(session);
        assert!(
            app.session.status().contains("reserved"),
            "{}",
            app.session.status()
        );

        app.on_key(key(KeyCode::Char('?')));
        assert!(matches!(app.mode, Mode::Normal), "help action was unbound");
        app.on_key(key(KeyCode::Char('h')));
        assert!(
            matches!(app.mode, Mode::Help(0)),
            "h still opens help, and never deletes"
        );
    }

    #[test]
    fn help_tabs_navigate_wrap_and_close() {
        let (_dir, mut app) = fixture();
        app.on_key(key(KeyCode::Char('h')));
        let tab = |app: &App| match app.mode {
            Mode::Help(t) => t,
            _ => panic!("help closed unexpectedly"),
        };
        app.on_key(key(KeyCode::Right));
        assert_eq!(tab(&app), 1);
        app.on_key(key(KeyCode::Tab));
        assert_eq!(tab(&app), 2);
        app.on_key(key(KeyCode::Left));
        app.on_key(key(KeyCode::Left));
        app.on_key(key(KeyCode::Left));
        assert_eq!(tab(&app), 4, "wraps to the last tab");
        app.on_key(key(KeyCode::Home));
        assert_eq!(tab(&app), 0);
        app.on_key(key(KeyCode::Char('4')));
        assert_eq!(tab(&app), 3);
        app.on_key(key(KeyCode::Char('9')));
        app.on_key(key(KeyCode::Char('x')));
        assert_eq!(tab(&app), 3, "unrelated keys change nothing");
        app.on_key(key(KeyCode::End));
        assert_eq!(tab(&app), 4);

        for close in [
            KeyCode::Esc,
            KeyCode::Char('h'),
            KeyCode::Char('q'),
            KeyCode::Char('?'),
        ] {
            app.on_key(key(KeyCode::Char('h')));
            assert!(matches!(app.mode, Mode::Help(0)) || matches!(app.mode, Mode::Normal));
            app.mode = Mode::Help(2);
            app.on_key(key(close));
            assert!(matches!(app.mode, Mode::Normal), "{close:?} closes help");
        }
    }

    #[test]
    fn typing_h_in_a_prompt_types_h() {
        let (_dir, mut app) = fixture();
        app.on_key(key(KeyCode::F(7)));
        app.on_key(key(KeyCode::Char('h')));
        match &app.mode {
            Mode::Prompt(prompt) => assert_eq!(prompt.value, "h"),
            other => panic!("expected the prompt to stay open, got {other:?}"),
        }
    }

    #[cfg(unix)]
    fn exec_fixture(config: bifold_core::config::Config) -> (tempfile::TempDir, App) {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("left")).unwrap();
        fs::create_dir(dir.path().join("right")).unwrap();
        for (name, mode) in [
            ("run.sh", 0o755),
            ("my tool.sh", 0o755),
            ("notes.txt", 0o644),
        ] {
            let path = dir.path().join("left").join(name);
            fs::write(&path, "#!/bin/sh\necho hi\n").unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        }
        let mut session = Session::with_themes_dir(config, None);
        let _ = session.panes[LEFT].navigate(&dir.path().join("left"));
        (dir, App::new(session))
    }

    #[cfg(unix)]
    fn cursor_to(app: &mut App, name: &str) {
        let at = app
            .session
            .pane()
            .entries
            .iter()
            .position(|e| e.name == name)
            .unwrap();
        app.session.pane_mut().cursor = at;
    }

    #[cfg(unix)]
    #[test]
    fn enter_on_an_executable_shows_an_editable_run_line() {
        let (dir, mut app) = exec_fixture(Default::default());
        cursor_to(&mut app, "run.sh");
        app.on_key(key(KeyCode::Enter));
        match &app.mode {
            Mode::Prompt(prompt) => {
                assert_eq!(prompt.kind, PromptKind::Run);
                assert_eq!(prompt.value, "./run.sh");
                assert!(prompt.title.starts_with("Run in "), "{}", prompt.title);
            }
            other => panic!("expected the run line, got {other:?}"),
        }
        assert!(
            app.pending_run.is_none(),
            "nothing runs until Enter confirms"
        );

        for ch in " --fast".chars() {
            app.on_key(key(KeyCode::Char(ch)));
        }
        app.on_key(key(KeyCode::Backspace));
        app.on_key(key(KeyCode::Char('t')));
        app.on_key(key(KeyCode::Enter));
        assert!(matches!(app.mode, Mode::Normal));
        let (command, cwd) = app.pending_run.take().expect("queued for the event loop");
        assert_eq!(command, "./run.sh --fast");
        assert_eq!(cwd, fs::canonicalize(dir.path().join("left")).unwrap());
    }

    fn picked(app: &App) -> Option<String> {
        match &app.mode {
            Mode::Prompt(p) => p
                .places
                .as_ref()
                .and_then(|l| l.selected_place())
                .map(|pl| pl.label.clone()),
            other => panic!("expected a prompt, got {other:?}"),
        }
    }

    fn notice(app: &App) -> String {
        match &app.mode {
            Mode::Prompt(p) => p.notice.clone().unwrap_or_default(),
            other => panic!("expected a prompt, got {other:?}"),
        }
    }

    #[test]
    fn go_to_lists_home_volumes_and_custom_shortcuts_and_picks_with_the_arrows() {
        let (dir, mut app) = fixture();
        let right = fs::canonicalize(dir.path().join("right")).unwrap();
        app.session
            .config
            .shortcuts
            .insert("Right".into(), right.display().to_string());
        app.on_key(key(KeyCode::Char('g')));
        let Mode::Prompt(prompt) = &app.mode else {
            panic!("go to prompt")
        };
        let list = prompt.places.as_ref().expect("the shortcuts list");
        assert_eq!(list.items().last().unwrap().label, "Right");
        if bifold_core::fsops::home_dir().is_some() {
            assert_eq!(list.items()[0].label, "Home", "Home is always there");
        }
        assert_eq!(list.selected(), None, "nothing picked: the field rules");

        app.on_key(key(KeyCode::Up)); // from nothing: the last
        assert_eq!(picked(&app).as_deref(), Some("Right"));
        assert_eq!(prompt_value(&app), right.display().to_string());
        app.on_key(key(KeyCode::Char('x'))); // typing drops the pick
        assert_eq!(picked(&app), None);
        app.on_key(key(KeyCode::Backspace));
        app.on_key(key(KeyCode::Up));
        app.on_key(key(KeyCode::Enter));
        assert_eq!(
            app.session.pane().path,
            right,
            "Enter opens the picked place"
        );
    }

    #[test]
    fn other_prompts_have_no_shortcuts_list() {
        let (_dir, mut app) = fixture();
        app.on_key(key(KeyCode::Char('/')));
        let Mode::Prompt(prompt) = &app.mode else {
            panic!("filter prompt")
        };
        assert!(prompt.places.is_none());
    }

    #[test]
    fn a_long_list_scrolls_and_keeps_the_pick_in_view() {
        let (_dir, mut app) = fixture();
        for i in 0..12 {
            app.session
                .config
                .shortcuts
                .insert(format!("s{i:02}"), format!("/s{i}"));
        }
        app.on_key(key(KeyCode::Char('g')));
        for _ in 0..200 {
            app.on_key(key(KeyCode::Down));
        }
        let Mode::Prompt(prompt) = &app.mode else {
            panic!()
        };
        let list = prompt.places.as_ref().unwrap();
        assert_eq!(list.selected(), Some(list.len() - 1), "stops at the end");
        let view = list.view(bifold_core::places::VISIBLE);
        assert_eq!(view.len(), bifold_core::places::VISIBLE);
        assert!(view.contains(&(list.len() - 1)), "{view:?}");
    }

    #[test]
    fn ctrl_s_saves_the_path_in_the_field_and_delete_removes_it_again() {
        let (dir, mut app) = fixture();
        let right = fs::canonicalize(dir.path().join("right")).unwrap();
        app.on_key(key(KeyCode::Char('g')));
        app.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        for ch in right.display().to_string().chars() {
            app.on_key(key(KeyCode::Char(ch)));
        }
        app.on_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
        assert_eq!(notice(&app), "saved as \"right\"");
        assert_eq!(picked(&app).as_deref(), Some("right"));
        assert_eq!(
            app.session.config.shortcuts["right"],
            bifold_core::places::collapse_home(&right),
            "kept for the session; `persist` is off, so no file was written"
        );

        app.on_key(key(KeyCode::Delete));
        assert_eq!(notice(&app), "removed \"right\"");
        assert!(app.session.config.shortcuts.is_empty());

        // a bad path is reported, not saved
        app.on_key(key(KeyCode::Char('Z')));
        app.on_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
        assert!(notice(&app).starts_with("not saved"), "{}", notice(&app));
        assert!(app.session.config.shortcuts.is_empty());
    }

    #[test]
    fn only_custom_shortcuts_can_be_deleted_from_the_list() {
        let (_dir, mut app) = fixture();
        app.on_key(key(KeyCode::Char('g')));
        app.on_key(key(KeyCode::Delete));
        assert!(notice(&app).contains("pick"), "{}", notice(&app));
        app.on_key(key(KeyCode::Down)); // the first place is Home or a volume
        app.on_key(key(KeyCode::Delete));
        assert!(notice(&app).contains("only your own"), "{}", notice(&app));
    }

    #[cfg(unix)]
    #[test]
    fn the_edit_key_queues_the_editor_for_the_file_under_the_cursor() {
        let (dir, mut app) = exec_fixture(bifold_core::config::Config {
            editor: "myed --wait".into(),
            ..Default::default()
        });
        cursor_to(&mut app, "my tool.sh");
        app.on_key(key(KeyCode::Char('e')));
        assert!(matches!(app.mode, Mode::Normal), "no prompt: it just opens");
        let (command, cwd) = app.pending_edit.take().expect("queued for the event loop");
        assert_eq!(command, "myed --wait 'my tool.sh'");
        assert_eq!(cwd, fs::canonicalize(dir.path().join("left")).unwrap());
        assert!(app.pending_run.is_none());
    }

    #[test]
    fn the_edit_key_refuses_a_folder() {
        let (dir, mut app) = fixture();
        fs::create_dir(dir.path().join("left/sub")).unwrap();
        app.session.reload_all();
        let at = app
            .session
            .pane()
            .entries
            .iter()
            .position(|e| e.name == "sub")
            .unwrap();
        app.session.pane_mut().cursor = at;
        app.on_key(key(KeyCode::Char('e')));
        assert!(app.pending_edit.is_none());
        assert!(
            app.session.status().contains("folder"),
            "{}",
            app.session.status()
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_run_key_opens_an_empty_line_for_any_program() {
        // `run_executables = false` only silences the Enter suggestion; the key
        // is always there, and works on a plain file or a folder.
        let (dir, mut app) = exec_fixture(bifold_core::config::Config {
            run_executables: false,
            ..Default::default()
        });
        cursor_to(&mut app, "notes.txt");
        app.on_key(key(KeyCode::Char('!')));
        match &app.mode {
            Mode::Prompt(prompt) => {
                assert_eq!(prompt.kind, PromptKind::Run);
                assert_eq!(prompt.value, "");
            }
            other => panic!("expected the run line, got {other:?}"),
        }
        for ch in "ls -l | wc -l".chars() {
            app.on_key(key(KeyCode::Char(ch)));
        }
        app.on_key(key(KeyCode::Enter));
        let (command, cwd) = app.pending_run.take().expect("queued for the event loop");
        assert_eq!(command, "ls -l | wc -l");
        assert_eq!(cwd, fs::canonicalize(dir.path().join("left")).unwrap());
    }

    #[test]
    fn the_run_line_expands_dollar_f_and_history_keeps_it_raw() {
        let (dir, mut app) = fixture();
        fs::write(dir.path().join("left/a b.txt"), b"x").unwrap();
        app.session.pane_mut().reload();
        let at = app
            .session
            .pane()
            .entries
            .iter()
            .position(|e| e.name == "a b.txt")
            .unwrap();
        app.session.pane_mut().cursor = at;

        app.on_key(key(KeyCode::Char('!')));
        for ch in "cp $f $f.bak".chars() {
            app.on_key(key(KeyCode::Char(ch)));
        }
        app.on_key(key(KeyCode::Enter));
        let (command, cwd) = app.pending_run.take().expect("queued to run");
        assert_eq!(command, "cp 'a b.txt' 'a b.txt'.bak");
        assert_eq!(cwd, app.session.pane().path);
        assert_eq!(
            app.session.history.entries(),
            ["cp $f $f.bak"],
            "recall brings the placeholder back, reusable on another entry"
        );
    }

    #[cfg(unix)]
    #[test]
    fn up_and_down_recall_earlier_commands_in_the_run_line() {
        let (_dir, mut app) = exec_fixture(Default::default());
        for command in ["echo one", "echo two"] {
            app.on_key(key(KeyCode::Char('!')));
            for ch in command.chars() {
                app.on_key(key(KeyCode::Char(ch)));
            }
            app.on_key(key(KeyCode::Enter));
            assert_eq!(app.pending_run.take().unwrap().0, command);
        }
        assert_eq!(app.session.history.entries(), ["echo one", "echo two"]);

        app.on_key(key(KeyCode::Char('!')));
        app.on_key(key(KeyCode::Char('e'))); // half-typed
        app.on_key(key(KeyCode::Up));
        assert_eq!(prompt_value(&app), "echo two");
        app.on_key(key(KeyCode::Up));
        assert_eq!(prompt_value(&app), "echo one");
        app.on_key(key(KeyCode::Up));
        assert_eq!(prompt_value(&app), "echo one", "already the oldest");
        app.on_key(key(KeyCode::Down));
        assert_eq!(prompt_value(&app), "echo two");
        app.on_key(key(KeyCode::Down));
        assert_eq!(prompt_value(&app), "e", "the half-typed text comes back");

        // Edit a recalled command, then run it: it becomes the newest entry.
        app.on_key(key(KeyCode::Up));
        app.on_key(key(KeyCode::Char('!')));
        app.on_key(key(KeyCode::Enter));
        assert_eq!(app.pending_run.take().unwrap().0, "echo two!");
        assert_eq!(app.session.history.entries().last().unwrap(), "echo two!");
    }

    #[test]
    fn up_and_down_do_nothing_special_in_other_prompts() {
        let (_dir, mut app) = fixture();
        app.session.history.push("echo one");
        app.on_key(key(KeyCode::Char('g')));
        app.on_key(key(KeyCode::Up));
        assert!(!prompt_value(&app).contains("echo one"));
    }

    #[cfg(unix)]
    #[test]
    fn escape_cancels_the_run_line_and_odd_names_are_quoted() {
        let (_dir, mut app) = exec_fixture(Default::default());
        cursor_to(&mut app, "my tool.sh");
        app.on_key(key(KeyCode::Right));
        match &app.mode {
            Mode::Prompt(prompt) => assert_eq!(prompt.value, "'./my tool.sh'"),
            other => panic!("{other:?}"),
        }
        app.on_key(key(KeyCode::Esc));
        assert!(matches!(app.mode, Mode::Normal));
        assert!(app.pending_run.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn an_empty_run_line_is_refused() {
        let (_dir, mut app) = exec_fixture(Default::default());
        cursor_to(&mut app, "run.sh");
        app.on_key(key(KeyCode::Enter));
        for _ in 0.."./run.sh".len() {
            app.on_key(key(KeyCode::Backspace));
        }
        app.on_key(key(KeyCode::Enter));
        assert!(app.pending_run.is_none());
        assert!(
            app.session.status().contains("empty"),
            "{}",
            app.session.status()
        );
    }

    #[cfg(unix)]
    #[test]
    fn plain_files_and_disabled_runs_still_open_the_viewer() {
        let (_dir, mut app) = exec_fixture(Default::default());
        cursor_to(&mut app, "notes.txt");
        app.on_key(key(KeyCode::Enter));
        assert!(matches!(app.mode, Mode::Viewer(_)), "not executable");

        let config = bifold_core::config::Config {
            run_executables: false,
            ..Default::default()
        };
        let (_dir, mut app) = exec_fixture(config);
        cursor_to(&mut app, "run.sh");
        app.on_key(key(KeyCode::Enter));
        assert!(
            matches!(app.mode, Mode::Viewer(_)),
            "run_executables = false"
        );
    }

    #[cfg(unix)]
    #[test]
    fn f3_still_views_an_executable() {
        let (_dir, mut app) = exec_fixture(Default::default());
        cursor_to(&mut app, "run.sh");
        app.on_key(key(KeyCode::F(3)));
        assert!(matches!(app.mode, Mode::Viewer(_)));
    }

    fn ctrl(ch: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(ch), crossterm::event::KeyModifiers::CONTROL)
    }

    #[test]
    fn ctrl_o_asks_the_event_loop_for_the_terminal_with_or_without_a_run() {
        let (_dir, mut app) = fixture();
        assert!(!app.show_terminal);
        app.on_key(ctrl('o'));
        assert!(
            app.show_terminal,
            "queued for the event loop, which owns the terminal"
        );
        assert!(
            matches!(app.mode, Mode::Normal),
            "no viewer, no replay: the real terminal is shown"
        );
        assert!(app.session.status().is_empty() || !app.session.status().contains("no command"));
    }

    #[test]
    fn ctrl_o_can_be_rebound() {
        let mut config = bifold_core::config::Config::default();
        config.keys.insert("ctrl+o".into(), "none".into());
        config.keys.insert("O".into(), "last_output".into());
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("left")).unwrap();
        fs::create_dir(dir.path().join("right")).unwrap();
        let mut session = Session::with_themes_dir(config, None);
        let _ = session.panes[LEFT].navigate(&dir.path().join("left"));
        let mut app = App::new(session);
        app.on_key(ctrl('o'));
        assert!(!app.show_terminal, "ctrl+o is unbound now");
        app.on_key(key(KeyCode::Char('O')));
        assert!(app.show_terminal);
    }

    /// A folder with a few things to complete, active pane on the left.
    fn completion_fixture() -> (tempfile::TempDir, App) {
        let dir = tempfile::tempdir().unwrap();
        let left = dir.path().join("left");
        fs::create_dir(&left).unwrap();
        fs::create_dir(dir.path().join("right")).unwrap();
        for d in ["docs", "downloads", "src", "my dir"] {
            fs::create_dir(left.join(d)).unwrap();
        }
        for f in ["notes.txt", "notes.md", "my file.txt"] {
            fs::write(left.join(f), "x").unwrap();
        }
        let session = Session::new_at(&left, &dir.path().join("right"));
        (dir, App::new(session))
    }

    fn type_text(app: &mut App, text: &str) {
        for ch in text.chars() {
            app.on_key(key(KeyCode::Char(ch)));
        }
    }

    /// Ctrl+U: empty the prompt (Go to is prefilled with the current path).
    fn clear_prompt(app: &mut App) {
        app.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    }

    fn prompt_value(app: &App) -> String {
        match &app.mode {
            Mode::Prompt(p) => p.value.clone(),
            other => panic!("expected a prompt, got {other:?}"),
        }
    }

    fn prompt_cursor(app: &App) -> usize {
        match &app.mode {
            Mode::Prompt(p) => p.cursor,
            other => panic!("expected a prompt, got {other:?}"),
        }
    }

    #[test]
    fn input_lines_edit_at_the_cursor_not_only_at_the_end() {
        let (_dir, mut app) = fixture();
        app.on_key(key(KeyCode::Char('!')));
        for ch in "abc".chars() {
            app.on_key(key(KeyCode::Char(ch)));
        }
        assert_eq!(prompt_value(&app), "abc");
        assert_eq!(
            prompt_cursor(&app),
            3,
            "typing leaves the point after itself"
        );

        // Left twice, type in the middle.
        app.on_key(key(KeyCode::Left));
        app.on_key(key(KeyCode::Left));
        assert_eq!(prompt_cursor(&app), 1);
        app.on_key(key(KeyCode::Char('X')));
        assert_eq!(prompt_value(&app), "aXbc");
        assert_eq!(prompt_cursor(&app), 2);

        // Backspace removes before the point, Delete after it.
        app.on_key(key(KeyCode::Backspace));
        assert_eq!(prompt_value(&app), "abc");
        assert_eq!(prompt_cursor(&app), 1);
        app.on_key(key(KeyCode::Delete));
        assert_eq!(prompt_value(&app), "ac");

        // Home / End (and their readline spelling) jump; Ctrl+U clears.
        app.on_key(key(KeyCode::End));
        app.on_key(key(KeyCode::Char('q')));
        assert_eq!(prompt_value(&app), "acq");
        app.on_key(key(KeyCode::Home));
        app.on_key(key(KeyCode::Char('z')));
        assert_eq!(prompt_value(&app), "zacq");
        app.on_key(key_with_ctrl('a'));
        app.on_key(key(KeyCode::Delete));
        assert_eq!(prompt_value(&app), "acq");
        app.on_key(key_with_ctrl('e'));
        app.on_key(key(KeyCode::Char('!')));
        assert_eq!(prompt_value(&app), "acq!");

        // The point never leaves the line, whatever the mix of keys.
        for _ in 0..4 {
            app.on_key(key(KeyCode::Left));
        }
        assert_eq!(prompt_cursor(&app), 0);
        app.on_key(key(KeyCode::Backspace));
        app.on_key(key(KeyCode::Delete));
        assert_eq!(prompt_value(&app), "cq!");
        app.on_key(key_with_ctrl('u'));
        assert_eq!(prompt_value(&app), "");
        assert_eq!(prompt_cursor(&app), 0);
    }

    #[test]
    fn multibyte_characters_move_whole_in_input_lines() {
        let (_dir, mut app) = fixture();
        app.on_key(key(KeyCode::Char('!')));
        for ch in "привет".chars() {
            app.on_key(key(KeyCode::Char(ch)));
        }
        assert_eq!(prompt_value(&app), "привет");
        app.on_key(key(KeyCode::Left));
        app.on_key(key(KeyCode::Char('ы')));
        assert_eq!(prompt_value(&app), "привеыт");
        app.on_key(key(KeyCode::Backspace));
        assert_eq!(prompt_value(&app), "привет");
    }

    #[test]
    fn a_prefilled_input_starts_with_the_point_at_the_end() {
        let (_dir, mut app) = fixture();
        app.on_key(key(KeyCode::F(5)));
        let prefill = prompt_value(&app);
        assert!(!prefill.is_empty());
        assert_eq!(prompt_cursor(&app), prefill.len());
        // Typing appends, like before.
        app.on_key(key(KeyCode::Char('z')));
        assert!(prompt_value(&app).ends_with('z'));
        // The point also works inside a prefilled line: one left, and the
        // next character lands before the end, not after it.
        app.on_key(key(KeyCode::Left));
        app.on_key(key(KeyCode::Char('!')));
        let value = prompt_value(&app);
        assert!(value.ends_with("!z"), "{value}");
        assert_eq!(prompt_cursor(&app), value.len() - 1);
    }

    fn prompt_tab(app: &App) -> bifold_core::complete::Tab {
        match &app.mode {
            Mode::Prompt(p) => p.tab.clone(),
            other => panic!("expected a prompt, got {other:?}"),
        }
    }

    #[test]
    fn tab_completes_a_folder_in_the_go_to_prompt() {
        let (_dir, mut app) = completion_fixture();
        app.on_key(key(KeyCode::Char('g')));
        clear_prompt(&mut app);
        type_text(&mut app, "sr");
        app.on_key(key(KeyCode::Tab));
        assert_eq!(prompt_value(&app), "src/");
        assert!(
            matches!(app.mode, Mode::Prompt(_)),
            "Tab does not submit or switch panes"
        );
        assert_eq!(
            app.session.active, LEFT,
            "Tab inside a prompt must not switch panes"
        );
    }

    #[test]
    fn go_to_only_offers_folders_and_cycles_with_tab_and_shift_tab() {
        let (_dir, mut app) = completion_fixture();
        app.on_key(key(KeyCode::Char('g')));
        clear_prompt(&mut app);
        type_text(&mut app, "do");
        app.on_key(key(KeyCode::Tab));
        assert_eq!(
            prompt_value(&app),
            "docs/",
            "nothing common to add after `do`, so the first Tab cycles"
        );
        assert_eq!(prompt_tab(&app).listing, ["docs/", "downloads/"]);
        app.on_key(key(KeyCode::Tab));
        assert_eq!(prompt_value(&app), "downloads/");
        app.on_key(key(KeyCode::Tab));
        assert_eq!(prompt_value(&app), "docs/", "wraps");
        app.on_key(key(KeyCode::BackTab));
        assert_eq!(prompt_value(&app), "downloads/", "Shift+Tab goes back");
    }

    #[test]
    fn typing_after_tab_clears_the_list_and_restarts_completion() {
        let (_dir, mut app) = completion_fixture();
        app.on_key(key(KeyCode::Char('g')));
        clear_prompt(&mut app);
        type_text(&mut app, "do");
        app.on_key(key(KeyCode::Tab));
        assert!(!prompt_tab(&app).listing.is_empty());
        app.on_key(key(KeyCode::Backspace));
        assert!(
            prompt_tab(&app).listing.is_empty(),
            "an edit clears the list"
        );
        app.on_key(key(KeyCode::Backspace));
        app.on_key(key(KeyCode::Backspace));
        assert_eq!(prompt_value(&app), "do");
        app.on_key(key(KeyCode::Tab));
        assert_eq!(
            prompt_value(&app),
            "docs/",
            "a fresh completion, not the next candidate"
        );
    }

    #[test]
    fn rename_and_new_file_complete_names_in_the_folder() {
        let (_dir, mut app) = completion_fixture();
        app.on_key(key(KeyCode::F(7))); // mkdir prompt
        type_text(&mut app, "sr");
        app.on_key(key(KeyCode::Tab));
        assert_eq!(prompt_value(&app), "src/");
        app.on_key(key(KeyCode::Esc));

        app.on_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL));
        type_text(&mut app, "no");
        app.on_key(key(KeyCode::Tab));
        assert_eq!(
            prompt_value(&app),
            "notes.",
            "files too, up to the common prefix"
        );
    }

    #[test]
    fn run_line_escapes_spaces_and_completes_arguments() {
        let (_dir, mut app) = completion_fixture();
        // F3-less way in: open a run prompt directly.
        app.mode = app.prompt(PromptKind::Run, Some("cat my".into()));
        app.on_key(key(KeyCode::Tab));
        assert_eq!(
            prompt_value(&app),
            "cat my\\ ",
            "common prefix `my ` shell-escaped"
        );
        type_text(&mut app, "f");
        app.on_key(key(KeyCode::Tab));
        assert_eq!(
            prompt_value(&app),
            "cat my\\ file.txt ",
            "unique file: escaped, with a space after"
        );
    }

    #[test]
    fn no_match_is_reported_and_the_text_is_kept() {
        let (_dir, mut app) = completion_fixture();
        app.on_key(key(KeyCode::Char('g')));
        clear_prompt(&mut app);
        type_text(&mut app, "zzz");
        app.on_key(key(KeyCode::Tab));
        assert_eq!(prompt_value(&app), "zzz");
        assert_eq!(prompt_tab(&app).message.as_deref(), Some("no match"));
    }

    #[test]
    fn copy_destination_completes_absolute_paths() {
        let (dir, mut app) = completion_fixture();
        app.on_key(key(KeyCode::F(5)));
        // The prompt is prefilled with the other pane; replace it with a typed path.
        for _ in 0..200 {
            app.on_key(key(KeyCode::Backspace));
        }
        type_text(&mut app, &format!("{}/le", dir.path().display()));
        app.on_key(key(KeyCode::Tab));
        assert_eq!(
            prompt_value(&app),
            format!("{}/left/", dir.path().display())
        );
    }
}
