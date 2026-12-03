//! Rendering. Commander-shaped: two bordered panes, a status line, and modal
//! overlays for prompts, confirmations, progress, viewer and help.

use bifold_core::format::{ellipsis_left, ellipsis_right, human_size, short_time};
use bifold_core::help::{HelpLine, HelpPage};
use bifold_core::job::Phase;
use bifold_core::keys::{Action, Keymap, ViewerAction};
use bifold_core::places;
use bifold_core::session::LEFT;
use bifold_core::style::{Color as CoreColor, StyledLine};
use bifold_core::theme::Theme;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Gauge, Paragraph, Wrap};

use crate::app::{App, Confirm, Mode, Prompt, Viewer};

/// Terminal colours derived from the active theme. `Color::Reset` is "whatever
/// the terminal uses", which is what a theme's `reset` tokens turn into.
#[derive(Clone, Copy)]
struct Pal {
    bg: Color,
    accent: Color,
    on_accent: Color,
    text: Color,
    dim: Color,
    faint: Color,
    dir: Color,
    link: Color,
    mark: Color,
    error: Color,
    warn: Color,
    gauge: Color,
    track: Color,
    border_off: Color,
    cursor_on: Color,
    cursor_off: Color,
    mark_bg: Color,
}

fn conv(color: Option<CoreColor>) -> Color {
    match color {
        Some(CoreColor::Indexed(n)) => Color::Indexed(n),
        Some(CoreColor::Rgb(r, g, b)) => Color::Rgb(r, g, b),
        // Semantic colours are resolved through the theme before they get here.
        Some(CoreColor::Faint) | Some(CoreColor::Accent) | None => Color::Reset,
    }
}

impl Pal {
    fn new(theme: &Theme) -> Self {
        let on_accent = match theme.accent {
            Some(accent) => {
                let (r, g, b) = accent.to_rgb();
                if 0.299 * f32::from(r) + 0.587 * f32::from(g) + 0.114 * f32::from(b) > 140.0 {
                    Color::Black
                } else {
                    Color::White
                }
            }
            None => Color::Black,
        };
        Self {
            bg: conv(theme.panel_bg),
            accent: conv(theme.accent),
            on_accent,
            text: conv(theme.text),
            dim: conv(theme.subtext0),
            faint: conv(theme.overlay0),
            dir: conv(theme.blue),
            link: conv(theme.mauve),
            mark: conv(theme.yellow),
            error: conv(theme.red),
            warn: conv(theme.peach),
            gauge: conv(theme.green),
            track: conv(theme.surface_dim),
            border_off: conv(theme.surface1),
            cursor_on: conv(theme.active_row_bg),
            cursor_off: conv(theme.surface0),
            mark_bg: conv(theme.selection_bg),
        }
    }
}

/// `Clear` resets cells to the terminal default; repaint the theme background over it.
fn clear(frame: &mut Frame, pal: &Pal, area: Rect) {
    frame.render_widget(Clear, area);
    if pal.bg != Color::Reset {
        frame.render_widget(Block::default().style(Style::new().bg(pal.bg)), area);
    }
}

const SIZE_COL: usize = 7;
const TIME_COL: usize = 12;
const MARKER_COL: usize = 2;

pub fn draw(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    let footer_rows = if app.session.config.show_hints { 2 } else { 1 };
    let rows = Layout::vertical([Constraint::Min(3), Constraint::Length(footer_rows)]).split(area);
    let panes =
        Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)]).split(rows[0]);

    let theme = app.session.theme.clone();
    let pal = Pal::new(&theme);
    let pal = &pal;
    if pal.bg != Color::Reset {
        frame.render_widget(Block::default().style(Style::new().bg(pal.bg)), area);
    }

    for side in [0usize, 1] {
        if app.session.quick_view && side != app.session.active {
            draw_quick_view(frame, app, pal, &theme, panes[side]);
        } else {
            draw_pane(frame, app, pal, side, panes[side]);
        }
    }
    draw_footer(frame, app, pal, rows[1]);

    let mode = app.mode.clone();
    match mode {
        Mode::Prompt(prompt) => draw_prompt(frame, pal, &prompt, area),
        Mode::Confirm(confirm) => draw_confirm(frame, pal, &confirm, area),
        Mode::Progress => draw_progress(frame, app, pal, area),
        Mode::Viewer(viewer) => draw_viewer(frame, pal, &theme, &app.session.keymap, &viewer, area),
        Mode::Help(tab) => draw_help(frame, pal, &app.session.help_pages(), tab, area),
        Mode::Normal => {}
    }
}

fn draw_pane(frame: &mut Frame, app: &mut App, pal: &Pal, side: usize, area: Rect) {
    let active = app.session.active == side;
    let border = if active { pal.accent } else { pal.border_off };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(if active {
            BorderType::Rounded
        } else {
            BorderType::Plain
        })
        .border_style(Style::new().fg(border));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.width < 16 || inner.height < 3 {
        return;
    }

    let mut lines: Vec<Line> = Vec::with_capacity(inner.height as usize);
    let list_height = (inner.height as usize).saturating_sub(2);

    {
        let pane = &app.session.panes[side];
        let width = inner.width as usize;
        let tag_style = if active {
            Style::new()
                .fg(pal.on_accent)
                .bg(pal.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::new().fg(pal.dim)
        };
        let mut header = vec![
            Span::styled(if side == LEFT { " LEFT " } else { " RIGHT " }, tag_style),
            Span::raw(" "),
            Span::styled(
                ellipsis_left(&pane.path.display().to_string(), width.saturating_sub(16)),
                Style::new().fg(if active { pal.text } else { pal.dim }),
            ),
        ];
        if !pane.filter.trim().is_empty() {
            header.push(Span::styled(
                format!("  /{}", pane.filter.trim()),
                Style::new().fg(pal.mark),
            ));
        }
        if !pane.selected.is_empty() {
            header.push(Span::styled(
                format!("  ●{}", pane.selected.len()),
                Style::new().fg(pal.mark),
            ));
        }
        header.push(Span::styled(
            format!("  {} {}", pane.sort_key.label(), pane.sort_dir.arrow()),
            Style::new().fg(pal.faint),
        ));
        lines.push(Line::from(header));

        let name_col = width.saturating_sub(MARKER_COL + SIZE_COL + TIME_COL + 2);
        lines.push(Line::from(vec![
            Span::raw("  "),
            Span::styled(pad_right("name", name_col), Style::new().fg(pal.faint)),
            Span::styled(pad_left("size", SIZE_COL), Style::new().fg(pal.faint)),
            Span::raw(" "),
            Span::styled(pad_left("modified", TIME_COL), Style::new().fg(pal.faint)),
        ]));

        if let Some(error) = &pane.error {
            lines.push(Line::from(Span::styled(
                ellipsis_right(error, width),
                Style::new().fg(pal.error),
            )));
        } else if pane.entries.is_empty() {
            lines.push(Line::from(Span::styled(
                "  (empty)",
                Style::new().fg(pal.faint),
            )));
        } else {
            let end = (pane.offset + list_height).min(pane.entries.len());
            for index in pane.offset..end {
                let entry = &pane.entries[index];
                let is_cursor = index == pane.cursor;
                let marked = pane.selected.contains(&entry.path);

                let marker = if is_cursor {
                    "› "
                } else if marked {
                    "▌ "
                } else {
                    "  "
                };

                let mut name_style = Style::new().fg(pal.text);
                if entry.is_dir() {
                    name_style = name_style.fg(pal.dir).add_modifier(Modifier::BOLD);
                } else if entry.symlink {
                    name_style = name_style.fg(pal.link);
                }
                if entry.hidden() {
                    name_style = name_style.fg(pal.faint);
                }

                let size_text = if entry.is_dir() {
                    "<dir>".to_string()
                } else {
                    human_size(entry.size)
                };
                let time_text = entry.modified.map(short_time).unwrap_or_default();

                let spans = vec![
                    Span::styled(marker, Style::new().fg(pal.mark)),
                    Span::styled(
                        pad_right(&ellipsis_right(&entry.name, name_col), name_col),
                        name_style,
                    ),
                    Span::styled(
                        pad_left(&size_text, SIZE_COL),
                        Style::new().fg(if is_cursor { pal.text } else { pal.dim }),
                    ),
                    Span::raw(" "),
                    Span::styled(pad_left(&time_text, TIME_COL), Style::new().fg(pal.dim)),
                ];

                let mut line = Line::from(spans);
                if is_cursor {
                    line = line.style(Style::new().bg(if active {
                        pal.cursor_on
                    } else {
                        pal.cursor_off
                    }));
                } else if marked {
                    line = line.style(Style::new().bg(pal.mark_bg));
                }
                lines.push(line);
            }
        }
    }

    frame.render_widget(Paragraph::new(lines), inner);
    app.viewport[side] = list_height;
    app.session.panes[side].clamp(list_height);
}

/// The passive pane while quick view is on: a viewer for the file under the
/// active pane's cursor, following it as the selection moves.
fn draw_quick_view(frame: &mut Frame, app: &mut App, pal: &Pal, theme: &Theme, area: Rect) {
    let off = app
        .session
        .keymap
        .hints(&[(Action::QuickView, "back to folders")]);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::new().fg(pal.border_off))
        .title(Span::styled(" Quick view ", Style::new().fg(pal.dim)))
        .title_bottom(Span::styled(format!(" {off} "), Style::new().fg(pal.faint)));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width < 4 || inner.height < 2 {
        return;
    }
    app.refresh_quick(inner.width, inner.height);

    let mut lines: Vec<Line> = Vec::with_capacity(inner.height as usize);
    if let Some(quick) = app.quick.as_ref() {
        match &quick.preview {
            Some(preview) => {
                lines.push(Line::from(Span::styled(
                    format!(" {}  —  {}  ", preview.title(), human_size(preview.size)),
                    Style::new().fg(pal.faint),
                )));
                let room = (inner.height as usize).saturating_sub(1);
                lines.extend(
                    preview
                        .lines
                        .iter()
                        .take(room)
                        .map(|line| styled_line(line, theme)),
                );
            }
            None => {
                let error = quick
                    .error
                    .clone()
                    .unwrap_or_else(|| "nothing to preview".into());
                lines.push(Line::from(Span::styled(
                    format!(" {error} "),
                    Style::new().fg(pal.error),
                )));
            }
        }
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

fn draw_footer(frame: &mut Frame, app: &App, pal: &Pal, area: Rect) {
    let width = area.width as usize;
    let hints = app.session.keymap.hints(&[
        (Action::SwitchPane, "switch"),
        (Action::Open, "open"),
        (Action::Parent, "up"),
        (Action::ToggleMark, "mark"),
        (Action::View, "view"),
        (Action::ViewHex, "hex"),
        (Action::Copy, "copy"),
        (Action::Move, "move"),
        (Action::MkDir, "mkdir"),
        (Action::Delete, "del"),
        (Action::Rename, "rename"),
        (Action::Filter, "filter"),
    ]);
    let quit = app.session.keymap.hints(&[(Action::Quit, "quit")]);
    let hints = format!("h help  {hints}  {quit}");

    let (status, color) = match app.session.job_progress() {
        Some(progress) if !progress.phase.is_finished() => (
            format!(
                "{} — {:>3}%  {}",
                progress.label,
                (progress.ratio() * 100.0).round() as u32,
                progress.current
            ),
            pal.accent,
        ),
        Some(progress) if progress.phase == Phase::Failed => (progress.headline(), pal.error),
        _ => {
            let status = app.session.status();
            let color = if status.starts_with("error") {
                pal.error
            } else if status.starts_with("config:") {
                pal.warn
            } else {
                pal.text
            };
            (status, color)
        }
    };

    let mut lines = Vec::new();
    if app.session.config.show_hints {
        lines.push(Line::from(Span::styled(
            ellipsis_right(&hints, width),
            Style::new().fg(pal.faint),
        )));
    }
    lines.push(Line::from(Span::styled(
        ellipsis_right(&status, width),
        Style::new().fg(color),
    )));
    frame.render_widget(Paragraph::new(lines), area);
}

/// The part of an input line that fits `room` cells, and where the edit point
/// sits in it. The line scrolls like every editor: the tail shows while the
/// edit point is in it, otherwise the view moves to keep the edit point
/// visible, with `…` for the hidden head and tail.
fn prompt_view(value: &str, cursor: usize, room: usize) -> (String, usize) {
    let total = value.chars().count();
    let at = value[..cursor].chars().count();
    if total <= room {
        return (value.to_string(), at);
    }
    let start = if at >= total - room {
        total - room
    } else {
        at.saturating_sub(1)
    };
    let mut view: String = value.chars().skip(start).take(room).collect();
    if start > 0 {
        let tail: String = view.chars().skip(1).collect();
        view = format!("…{tail}");
    }
    if start + room < total {
        let head: String = view.chars().take(room - 1).collect();
        view = format!("{head}…");
    }
    (view, at - start)
}

fn draw_prompt(frame: &mut Frame, pal: &Pal, prompt: &Prompt, area: Rect) {
    // Go to: the shortcuts list goes under the field and the completion line,
    // `VISIBLE` rows plus a footer; small terminals get fewer rows.
    let list_rows = prompt.places.as_ref().map_or(0, |list| {
        let want = list.len().clamp(1, places::VISIBLE);
        want.min((area.height as usize).saturating_sub(7))
    });
    let height = if prompt.places.is_some() {
        4 + if list_rows > 0 {
            list_rows as u16 + 1
        } else {
            0
        }
    } else {
        4
    };
    let pop = centered(area, 76, height);
    clear(frame, pal, pop);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(pal.accent))
        .title(Span::styled(
            format!(" {} ", prompt.title),
            Style::new().fg(pal.accent).add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(pop);
    frame.render_widget(block, pop);

    let label = format!("{}: ", prompt.kind.label());
    let room = (inner.width as usize).saturating_sub(label.chars().count() + 1);
    let (view, at) = prompt_view(&prompt.value, prompt.cursor, room);
    let line = Line::from(vec![
        Span::styled(label, Style::new().fg(pal.dim)),
        Span::styled(view, Style::new().fg(pal.text)),
    ]);
    frame.render_widget(Paragraph::new(line), inner);
    // The terminal's own cursor at the edit point; `draw` hides it while no
    // prompt is open, so the panes stay as they were.
    let label_w = prompt.kind.label().chars().count() as u16 + 2;
    frame.set_cursor_position(Position {
        x: inner.x + label_w + at as u16,
        y: inner.y,
    });
    if inner.height > 1 {
        let row = Rect {
            y: inner.y + 1,
            height: 1,
            ..inner
        };
        frame.render_widget(
            Paragraph::new(completion_line(pal, prompt, row.width as usize)),
            row,
        );
    }
    if let Some(list) = &prompt.places
        && list_rows > 0
        && inner.height as usize > 2 + list_rows
    {
        draw_places(frame, pal, prompt, list, list_rows, inner);
    }
}

/// The shortcuts under the Go to field: `list_rows` rows, scrolled to keep the
/// pick in view (▲ / ▼ when more is hidden), then a footer with the keys or the
/// last thing Ctrl+S / Delete did.
fn draw_places(
    frame: &mut Frame,
    pal: &Pal,
    prompt: &Prompt,
    list: &places::PlaceList,
    list_rows: usize,
    inner: Rect,
) {
    let width = inner.width as usize;
    let range = list.view(list_rows);
    let label_w = (width / 3).clamp(8, 22);
    for (offset, index) in range.clone().enumerate() {
        let place = &list.items()[index];
        let picked = list.selected() == Some(index);
        let more_up = offset == 0 && range.start > 0;
        let more_down = offset + 1 == range.len() && range.end < list.len();
        let arrow = match (more_up, more_down) {
            (true, _) => "▲",
            (_, true) => "▼",
            _ => " ",
        };
        let marker = match place.kind {
            places::PlaceKind::Custom => "★",
            _ => " ",
        };
        let path_w = width.saturating_sub(label_w + 5);
        let text = format!(
            "{}{} {} {}",
            if picked { "›" } else { " " },
            marker,
            pad_right(&place.label, label_w),
            ellipsis_right(&place.path, path_w),
        );
        let style = if picked {
            Style::new().fg(pal.accent).add_modifier(Modifier::BOLD)
        } else {
            Style::new().fg(pal.text)
        };
        let row = Rect {
            y: inner.y + 2 + offset as u16,
            height: 1,
            ..inner
        };
        let used = text.chars().count();
        let pad = width.saturating_sub(used + 1);
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(text, style),
                Span::raw(" ".repeat(pad)),
                Span::styled(arrow, Style::new().fg(pal.faint)),
            ])),
            row,
        );
    }
    let footer = Rect {
        y: inner.y + 2 + list_rows as u16,
        height: 1,
        ..inner
    };
    let line = match &prompt.notice {
        Some(note) => Line::from(Span::styled(note.clone(), Style::new().fg(pal.warn))),
        None => {
            let count = match list.selected() {
                Some(i) => format!("{}/{}  ", i + 1, list.len()),
                None => format!("{}  ", list.len()),
            };
            Line::from(vec![
                Span::styled(count, Style::new().fg(pal.dim)),
                Span::styled(
                    ellipsis_right(
                        "↑↓ pick  Ctrl+S save as shortcut  Del remove",
                        width.saturating_sub(8),
                    ),
                    Style::new().fg(pal.faint),
                ),
            ])
        }
    };
    frame.render_widget(Paragraph::new(line), footer);
}

/// The second prompt row: the candidates from the last Tab (the one just
/// inserted highlighted), a note such as "no match", or a quiet reminder.
fn completion_line(pal: &Pal, prompt: &Prompt, width: usize) -> Line<'static> {
    let tab = &prompt.tab;
    if let Some(note) = &tab.message {
        return Line::from(Span::styled(note.clone(), Style::new().fg(pal.warn)));
    }
    if tab.listing.is_empty() {
        return Line::from(Span::styled("Tab completes", Style::new().fg(pal.faint)));
    }
    let mut spans = Vec::new();
    let mut used = 0;
    for (i, label) in tab.listing.iter().enumerate() {
        let cost = label.chars().count() + 2;
        if used + cost > width.saturating_sub(8) && i > 0 {
            spans.push(Span::styled(
                format!("… +{}", tab.listing.len() - i + tab.more),
                Style::new().fg(pal.faint),
            ));
            return Line::from(spans);
        }
        let style = if tab.current == Some(i) {
            Style::new().fg(pal.accent).add_modifier(Modifier::BOLD)
        } else {
            Style::new().fg(pal.dim)
        };
        spans.push(Span::styled(label.clone(), style));
        spans.push(Span::raw("  "));
        used += cost;
    }
    if tab.more > 0 {
        spans.push(Span::styled(
            format!("+{} more", tab.more),
            Style::new().fg(pal.faint),
        ));
    }
    Line::from(spans)
}

fn draw_confirm(frame: &mut Frame, pal: &Pal, confirm: &Confirm, area: Rect) {
    let pop = centered(area, 56, 8);
    clear(frame, pal, pop);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(pal.error))
        .title(Span::styled(
            format!(" {} ", confirm.title),
            Style::new().fg(pal.error).add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(pop);
    frame.render_widget(block, pop);
    frame.render_widget(
        Paragraph::new(confirm.body.clone())
            .wrap(Wrap { trim: true })
            .style(Style::new().fg(pal.text)),
        inner,
    );
}

fn draw_progress(frame: &mut Frame, app: &App, pal: &Pal, area: Rect) {
    let Some(progress) = app.session.job_progress() else {
        return;
    };
    let pop = centered(area, 72, 7);
    clear(frame, pal, pop);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(pal.accent))
        .title(Span::styled(
            " Transfer ",
            Style::new().fg(pal.accent).add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(pop);
    frame.render_widget(block, pop);

    let rows = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .split(inner);

    let label = format!(
        "{}  ·  {} / {} files  ·  {} / {}",
        progress.label,
        progress.files_done,
        progress.files_total,
        human_size(progress.bytes_done),
        human_size(progress.bytes_total)
    );
    frame.render_widget(
        Paragraph::new(Span::styled(
            ellipsis_right(&label, inner.width as usize),
            Style::new().fg(pal.text),
        )),
        rows[0],
    );

    let gauge = Gauge::default()
        .ratio(progress.ratio() as f64)
        .label(format!("{:>3}%", (progress.ratio() * 100.0).round() as u32))
        .gauge_style(Style::new().fg(pal.gauge).bg(pal.track))
        .use_unicode(true);
    frame.render_widget(gauge, rows[1]);

    frame.render_widget(
        Paragraph::new(Span::styled(
            ellipsis_left(&progress.current, inner.width as usize),
            Style::new().fg(pal.faint),
        )),
        rows[2],
    );

    let hint = match progress.phase {
        Phase::Working => "Esc / c — cancel",
        Phase::Done => "Enter — close",
        Phase::Cancelled => "Enter — close",
        Phase::Failed => "Enter — close",
    };
    frame.render_widget(
        Paragraph::new(Span::styled(hint, Style::new().fg(pal.dim))),
        rows[3],
    );
}

fn draw_viewer(
    frame: &mut Frame,
    pal: &Pal,
    theme: &Theme,
    keymap: &Keymap,
    viewer: &Viewer,
    area: Rect,
) {
    clear(frame, pal, area);
    let title = format!(
        " {}  —  {}  ",
        viewer.preview.title(),
        human_size(viewer.preview.size)
    );
    let hints = [
        (ViewerAction::Up, "scroll"),
        (ViewerAction::ToggleHex, "hex"),
        (ViewerAction::ToggleWrap, "wrap"),
        (ViewerAction::Close, "close"),
    ];
    let hint = keymap.viewer_hints(&hints);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(pal.accent))
        .title(Span::styled(title, Style::new().fg(pal.text)))
        .title_bottom(Span::styled(
            format!(" {hint} "),
            Style::new().fg(pal.faint),
        ));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    // Only the visible slice is converted: previews can hold tens of thousands of lines.
    let body: Vec<Line> = viewer
        .preview
        .lines
        .iter()
        .skip(viewer.scroll)
        .take(inner.height as usize)
        .map(|line| styled_line(line, theme))
        .collect();

    let mut paragraph = Paragraph::new(body).style(Style::new().fg(pal.text));
    if viewer.wrap {
        paragraph = paragraph.wrap(Wrap { trim: false });
    }
    frame.render_widget(paragraph, inner);
}

fn styled_line(line: &StyledLine, theme: &Theme) -> Line<'static> {
    Line::from(
        line.spans
            .iter()
            .map(|span| {
                let mut style = Style::new();
                if let Some(color) = span.fg.and_then(|c| theme.resolve(c)) {
                    style = style.fg(conv(Some(color)));
                }
                if span.bold {
                    style = style.add_modifier(Modifier::BOLD);
                }
                Span::styled(span.text.clone(), style)
            })
            .collect::<Vec<_>>(),
    )
}

fn draw_help(frame: &mut Frame, pal: &Pal, pages: &[HelpPage], tab: usize, area: Rect) {
    clear(frame, pal, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(pal.accent))
        .title(Span::styled(
            " Bifold — help ",
            Style::new().fg(pal.accent).add_modifier(Modifier::BOLD),
        ))
        .title_bottom(Span::styled(
            " ←/→ or 1-5 switch tab · h / Esc close ",
            Style::new().fg(pal.faint),
        ));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height < 2 {
        return;
    }
    let rows = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).split(inner);

    let mut tabs: Vec<Span> = Vec::new();
    for (index, page) in pages.iter().enumerate() {
        let label = format!(" {} {} ", index + 1, page.title);
        tabs.push(if index == tab {
            Span::styled(
                label,
                Style::new()
                    .fg(pal.on_accent)
                    .bg(pal.accent)
                    .add_modifier(Modifier::BOLD),
            )
        } else {
            Span::styled(label, Style::new().fg(pal.dim))
        });
        tabs.push(Span::raw(" "));
    }
    frame.render_widget(Paragraph::new(Line::from(tabs)), rows[0]);

    let Some(page) = pages.get(tab) else {
        return;
    };
    let body: Vec<Line> = page
        .lines
        .iter()
        .map(|line| match line {
            HelpLine::Heading(text) => Line::from(Span::styled(
                text.clone(),
                Style::new().fg(pal.accent).add_modifier(Modifier::BOLD),
            )),
            HelpLine::Key(keys, text) => Line::from(vec![
                Span::styled(format!("{keys:<22}"), Style::new().fg(pal.mark)),
                Span::styled(text.clone(), Style::new().fg(pal.text)),
            ]),
            HelpLine::Note(text) => {
                Line::from(Span::styled(text.clone(), Style::new().fg(pal.text)))
            }
        })
        .collect();
    frame.render_widget(Paragraph::new(body).wrap(Wrap { trim: false }), rows[1]);
}

// -- helpers ---------------------------------------------------------------

fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    Rect {
        x: area.x + (area.width.saturating_sub(width)) / 2,
        y: area.y + (area.height.saturating_sub(height)) / 2,
        width,
        height,
    }
}

fn pad_right(text: &str, width: usize) -> String {
    let len = text.chars().count();
    if len >= width {
        return ellipsis_right(text, width);
    }
    format!("{text}{}", " ".repeat(width - len))
}

fn pad_left(text: &str, width: usize) -> String {
    let len = text.chars().count();
    if len >= width {
        return ellipsis_right(text, width);
    }
    format!("{}{text}", " ".repeat(width - len))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use bifold_core::session::Session;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use crate::app::App;

    fn render(app: &mut App, width: u16, height: u16) -> String {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| super::draw(frame, app)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        let mut out = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                out.push_str(buffer[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    fn fixture() -> (tempfile::TempDir, App) {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("left")).unwrap();
        fs::create_dir(dir.path().join("right")).unwrap();
        fs::write(dir.path().join("left/alpha.txt"), b"alpha").unwrap();
        fs::write(dir.path().join("left/beta.md"), b"beta").unwrap();
        let session = Session::new_at(&dir.path().join("left"), &dir.path().join("right"));
        (dir, App::new(session))
    }

    #[test]
    fn draws_both_panes_with_contents() {
        let (_dir, mut app) = fixture();
        let screen = render(&mut app, 120, 30);
        assert!(screen.contains("LEFT"));
        assert!(screen.contains("RIGHT"));
        assert!(screen.contains("alpha.txt"), "{screen}");
        assert!(screen.contains("beta.md"));
        assert!(screen.contains("name"));
        assert!(screen.contains("modified"));
    }

    #[test]
    fn draws_prompt_overlay() {
        let (_dir, mut app) = fixture();
        app.on_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::F(7),
            crossterm::event::KeyModifiers::NONE,
        ));
        app.on_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('d'),
            crossterm::event::KeyModifiers::NONE,
        ));
        let screen = render(&mut app, 100, 24);
        assert!(screen.contains("New folder"), "{screen}");
        assert!(screen.contains("name: d"), "{screen}");
    }

    #[test]
    fn viewer_renders_file_contents() {
        let (_dir, mut app) = fixture();
        app.on_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::F(3),
            crossterm::event::KeyModifiers::NONE,
        ));
        let screen = render(&mut app, 100, 24);
        assert!(screen.contains("alpha"), "{screen}");
    }

    #[test]
    fn narrow_terminal_does_not_panic() {
        let (_dir, mut app) = fixture();
        for (w, h) in [(20u16, 8u16), (40, 6), (12, 4), (200, 60)] {
            let screen = render(&mut app, w, h);
            assert!(!screen.is_empty());
        }
    }

    #[test]
    fn empty_directory_shows_placeholder() {
        let (_dir, mut app) = fixture();
        let screen = render(&mut app, 100, 20);
        assert!(screen.contains("(empty)"));
    }

    fn key(code: crossterm::event::KeyCode) -> crossterm::event::KeyEvent {
        crossterm::event::KeyEvent::new(code, crossterm::event::KeyModifiers::NONE)
    }

    #[test]
    fn quick_view_replaces_the_passive_pane_and_follows_the_cursor() {
        let (dir, mut app) = fixture();
        fs::write(dir.path().join("left/one.txt"), b"first body").unwrap();
        fs::write(dir.path().join("left/two.md"), b"second body").unwrap();
        app.session.pane_mut().reload();
        let at = app
            .session
            .pane()
            .entries
            .iter()
            .position(|e| e.name == "one.txt")
            .unwrap();
        app.session.pane_mut().cursor = at;

        press(&mut app, 'v');
        let screen = render(&mut app, 100, 24);
        assert!(screen.contains("Quick view"), "{screen}");
        assert!(screen.contains("first body"), "{screen}");
        assert!(
            !screen.contains("(empty)"),
            "the passive pane no longer lists its folder: {screen}"
        );

        // Moving the cursor replaces the content of the viewer pane.
        app.on_key(key(crossterm::event::KeyCode::Down));
        let screen = render(&mut app, 100, 24);
        assert!(screen.contains("second body"), "{screen}");
        assert!(!screen.contains("first body"), "{screen}");

        // The same key brings the folder listing back.
        press(&mut app, 'v');
        let screen = render(&mut app, 100, 24);
        assert!(screen.contains("(empty)"), "{screen}");
        assert!(!screen.contains("second body"), "{screen}");

        // Quick view survives tiny terminals too.
        press(&mut app, 'v');
        for (w, h) in [(12u16, 4u16), (30, 5), (200, 60)] {
            assert!(!render(&mut app, w, h).is_empty(), "{w}x{h}");
        }
    }

    #[test]
    fn binary_file_renders_as_hex_dump() {
        let (dir, mut app) = fixture();
        fs::write(dir.path().join("left/zz.bin"), b"\x00\x01Hello\xff").unwrap();
        app.session.pane_mut().reload();
        let at = app
            .session
            .pane()
            .entries
            .iter()
            .position(|e| e.name == "zz.bin")
            .unwrap();
        app.session.pane_mut().cursor = at;
        app.on_key(key(crossterm::event::KeyCode::F(3)));
        let screen = render(&mut app, 100, 20);
        assert!(screen.contains("[hex]"), "{screen}");
        assert!(
            screen.contains("00000000  00 01 48 65 6c 6c 6f ff"),
            "{screen}"
        );
        assert!(screen.contains("|..Hello.|"), "{screen}");
        assert!(
            screen.contains("x hex"),
            "footer hint comes from the keymap: {screen}"
        );
    }

    fn press(app: &mut App, ch: char) {
        app.on_key(key(crossterm::event::KeyCode::Char(ch)));
    }

    #[test]
    fn h_opens_a_tabbed_help_and_every_tab_renders() {
        let (_dir, mut app) = fixture();
        press(&mut app, 'h');
        let screen = render(&mut app, 100, 30);
        for title in ["1 Keys", "2 Files", "3 Viewer", "4 Setup", "5 All keys"] {
            assert!(screen.contains(title), "{title}: {screen}");
        }
        assert!(
            screen.contains("move the cursor") && screen.contains("this help (fixed"),
            "{screen}"
        );

        for (tab, needle) in [
            ('2', "target of copy and move"),
            ('3', "hex dump"),
            ('4', "bifold --dump-keys"),
            ('5', "Copy to other pane"),
        ] {
            press(&mut app, tab);
            let screen = render(&mut app, 100, 60);
            assert!(
                screen.contains(needle),
                "tab {tab} lacks {needle}: {screen}"
            );
        }
    }

    #[test]
    fn help_shows_rebound_keys_on_the_first_tab() {
        let (_dir, mut app) = fixture();
        app.session.keymap = {
            let mut config = bifold_core::config::Config::default();
            config.keys.insert("ctrl+y".into(), "copy".into());
            config.keys.insert("f5".into(), "none".into());
            config.keymap().0
        };
        press(&mut app, 'h');
        let screen = render(&mut app, 100, 30);
        assert!(screen.contains("ctrl+y / f6"), "{screen}");
        press(&mut app, '5');
        assert!(render(&mut app, 100, 60).contains("ctrl+y"));
    }

    #[test]
    fn each_main_tab_fits_an_80x24_terminal() {
        let (_dir, mut app) = fixture();
        press(&mut app, 'h');
        for (tab, last_line) in [
            ('1', "quit"),
            ('2', "remembered when you quit."),
            ('3', "built-in viewer is used."),
            ('4', "bifold --list-themes."),
        ] {
            press(&mut app, tab);
            let screen = render(&mut app, 80, 24);
            // Notes wrap, so compare with borders removed and whitespace collapsed.
            let flat = screen
                .replace('│', " ")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            assert!(
                flat.contains(last_line),
                "tab {tab} is cut off before '{last_line}':\n{screen}"
            );
        }
    }

    #[test]
    fn footer_advertises_the_fixed_help_key() {
        let (_dir, mut app) = fixture();
        assert!(
            render(&mut app, 80, 20).contains("h help"),
            "the footer is cut off at 80 columns, so the help hint must come first"
        );
    }

    #[test]
    fn viewer_and_help_survive_tiny_terminals() {
        let (_dir, mut app) = fixture();
        app.on_key(key(crossterm::event::KeyCode::F(3)));
        for (w, h) in [(12u16, 4u16), (30, 5), (200, 60)] {
            assert!(!render(&mut app, w, h).is_empty());
        }
        app.on_key(key(crossterm::event::KeyCode::Esc));
        app.on_key(key(crossterm::event::KeyCode::Char('?')));
        assert!(!render(&mut app, 12, 4).is_empty());
    }

    fn buffer(app: &mut App, width: u16, height: u16) -> ratatui::buffer::Buffer {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| super::draw(frame, app)).unwrap();
        terminal.backend().buffer().clone()
    }

    #[test]
    fn theme_paints_background_and_accent() {
        use ratatui::style::Color;
        let (_dir, mut app) = fixture();
        assert!(app.session.set_theme("nord"));
        let buf = buffer(&mut app, 100, 20);
        // Border of the active pane uses the accent; every cell sits on the theme background.
        assert_eq!(buf[(0, 0)].fg, Color::Rgb(136, 192, 208));
        for (x, y) in [(0u16, 0u16), (50, 10), (99, 19), (10, 18)] {
            assert_eq!(buf[(x, y)].bg, Color::Rgb(46, 52, 64), "cell {x},{y}");
        }
        // The inactive pane's border is the dimmer surface colour.
        assert_eq!(buf[(50, 0)].fg, Color::Rgb(67, 76, 94));
    }

    #[test]
    fn light_theme_is_applied_too() {
        use ratatui::style::Color;
        let (_dir, mut app) = fixture();
        assert!(app.session.set_theme("gruvbox-light"));
        let buf = buffer(&mut app, 100, 20);
        assert_eq!(buf[(10, 10)].bg, Color::Rgb(251, 241, 199));
        assert_eq!(buf[(0, 0)].fg, Color::Rgb(7, 102, 120));
    }

    #[test]
    fn terminal_theme_keeps_the_terminal_background_and_ansi_accent() {
        use ratatui::style::Color;
        let (_dir, mut app) = fixture();
        assert!(app.session.set_theme("terminal"));
        let buf = buffer(&mut app, 100, 20);
        assert_eq!(buf[(10, 10)].bg, Color::Reset);
        assert_eq!(buf[(0, 0)].fg, Color::Indexed(4));
    }

    #[test]
    fn popups_keep_the_theme_background() {
        use ratatui::style::Color;
        let (_dir, mut app) = fixture();
        assert!(app.session.set_theme("solarized"));
        app.on_key(key(crossterm::event::KeyCode::F(7)));
        let buf = buffer(&mut app, 100, 20);
        // Centre of the 76x4 prompt popup: cleared, then repainted with the theme background.
        assert_eq!(buf[(50, 9)].bg, Color::Rgb(0, 43, 54));
        assert!(render(&mut app, 100, 20).contains("New folder"));
    }

    #[test]
    fn t_cycles_the_theme_and_the_screen_follows() {
        use ratatui::style::Color;
        let (_dir, mut app) = fixture();
        let before = buffer(&mut app, 100, 20)[(0, 0)].fg;
        app.on_key(key(crossterm::event::KeyCode::Char('t')));
        assert_eq!(app.session.theme.name, "terminal", "bifold -> terminal");
        let after = buffer(&mut app, 100, 20)[(0, 0)].fg;
        assert_ne!(before, after);
        assert_eq!(after, Color::Indexed(4));
        assert!(render(&mut app, 100, 20).contains("theme: terminal"));
    }

    #[test]
    fn viewer_hex_colours_follow_the_theme() {
        use ratatui::style::Color;
        let (dir, mut app) = fixture();
        std::fs::write(dir.path().join("left/zz.bin"), [0u8, 1, 2, 3]).unwrap();
        app.session.pane_mut().reload();
        let at = app
            .session
            .pane()
            .entries
            .iter()
            .position(|e| e.name == "zz.bin")
            .unwrap();
        app.session.pane_mut().cursor = at;
        assert!(app.session.set_theme("nord"));
        app.on_key(key(crossterm::event::KeyCode::F(3)));
        let buf = buffer(&mut app, 100, 20);
        // First content row, first cell: the offset column is the theme's overlay1.
        assert_eq!(buf[(1, 1)].fg, Color::Rgb(100, 110, 130));
        assert_eq!(buf[(1, 1)].bg, Color::Rgb(46, 52, 64));
    }

    #[test]
    fn go_to_draws_the_shortcuts_list_and_scrolls_it() {
        use crossterm::event::KeyCode;
        let (_dir, mut app) = fixture();
        for i in 0..9 {
            app.session
                .config
                .shortcuts
                .insert(format!("spot{i}"), format!("/spot{i}"));
        }
        app.on_key(key(KeyCode::Char('g')));
        let screen = render(&mut app, 100, 24);
        assert!(screen.contains("Go to"), "{screen}");
        assert!(screen.contains("▼"), "more below: {screen}");
        assert!(screen.contains("Ctrl+S save as shortcut"), "{screen}");
        let shown = |s: &str| (0..9).filter(|i| s.contains(&format!("spot{i}"))).count();
        assert!(shown(&screen) <= 5, "at most five rows: {screen}");

        // However many volumes this machine has mounted, the customs sit below
        // them: walk down until the first one shows.
        let mut screen = screen;
        for _ in 0..40 {
            if screen.contains("spot0") {
                break;
            }
            app.on_key(key(KeyCode::Down));
            screen = render(&mut app, 100, 24);
        }
        assert!(
            screen.contains("spot0") && screen.contains("★"),
            "the customs are reachable: {screen}"
        );

        for _ in 0..40 {
            app.on_key(key(KeyCode::Down));
        }
        let end = render(&mut app, 100, 24);
        assert!(end.contains("spot8") && !end.contains("spot0 "), "{end}");
        assert!(end.contains("▲") && end.contains("›★ spot8"), "{end}");
        assert!(shown(&end) <= 5, "{end}");
    }

    #[test]
    fn go_to_survives_tiny_terminals() {
        use crossterm::event::KeyCode;
        let (_dir, mut app) = fixture();
        app.session.config.shortcuts.insert("x".into(), "/x".into());
        app.on_key(key(KeyCode::Char('g')));
        app.on_key(key(KeyCode::Down));
        for (w, h) in [(12, 4), (20, 6), (30, 8), (40, 10), (76, 12), (200, 60)] {
            assert!(!render(&mut app, w, h).is_empty(), "{w}x{h}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_run_line_is_drawn_as_a_prompt() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, mut app) = fixture();
        let script = dir.path().join("left/go.sh");
        fs::write(&script, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        app.session.pane_mut().reload();
        let at = app
            .session
            .pane()
            .entries
            .iter()
            .position(|e| e.name == "go.sh")
            .unwrap();
        app.session.pane_mut().cursor = at;
        app.on_key(key(crossterm::event::KeyCode::Enter));
        let screen = render(&mut app, 100, 20);
        assert!(screen.contains("Run in"), "{screen}");
        assert!(screen.contains("$: ./go.sh"), "{screen}");
    }

    #[test]
    fn the_input_line_scrolls_to_keep_the_edit_point_visible() {
        let (view, at) = super::prompt_view("abcdefghij", 10, 4);
        assert_eq!(view, "…hij");
        assert_eq!(at, 4, "the edit point sits after the last character");

        // The edit point in the hidden head pulls the view back to it.
        let (view, at) = super::prompt_view("abcdefghij", 0, 4);
        assert_eq!(view, "abc…");
        assert_eq!(at, 0);
        let (view, at) = super::prompt_view("abcdefghij", 4, 4);
        assert_eq!(view, "…ef…");
        assert_eq!(at, 1, "the edit point stays on a real character");

        // A line that fits shows whole, with the edit point where it is.
        let (view, at) = super::prompt_view("abc", 2, 10);
        assert_eq!((view.as_str(), at), ("abc", 2));

        // Characters, not bytes: Cyrillic moves as one.
        let (view, at) = super::prompt_view("привет мир", "привет ".len(), 10);
        assert_eq!(at, 7);
        assert_eq!(view, "привет мир");
    }

    #[test]
    fn the_terminal_cursor_marks_the_edit_point_and_follows_it() {
        let (_dir, mut app) = fixture();
        press(&mut app, '!');
        for ch in "abc".chars() {
            press(&mut app, ch);
        }
        let (screen, cursor) = render_with_cursor(&mut app, 60, 12);
        assert!(screen.contains("$: abc"), "{screen}");
        let (x_end, y) = cursor.expect("the prompt shows a cursor");
        assert_eq!(y, first_row(&screen, "$: abc"));

        // One character left, and the cursor follows the edit point.
        app.on_key(key(crossterm::event::KeyCode::Left));
        let (screen, cursor) = render_with_cursor(&mut app, 60, 12);
        assert!(screen.contains("$: abc"), "{screen}");
        let (x_left, y_left) = cursor.expect("still showing");
        assert_eq!(y_left, y);
        assert_eq!(x_left, x_end - 1);

        // No prompt, no cursor: the panes never show one.
        app.on_key(key(crossterm::event::KeyCode::Esc));
        let (_, cursor) = render_with_cursor(&mut app, 60, 12);
        assert!(cursor.is_none(), "{cursor:?}");
    }

    fn render_with_cursor(app: &mut App, width: u16, height: u16) -> (String, Option<(u16, u16)>) {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| super::draw(frame, app)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        let mut out = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                out.push_str(buffer[(x, y)].symbol());
            }
            out.push('\n');
        }
        let cursor = terminal
            .backend()
            .cursor_visible()
            .then(|| terminal.backend().cursor_position())
            .map(|p| (p.x, p.y));
        (out, cursor)
    }

    /// The row the prompt input is drawn on.
    fn first_row(screen: &str, marker: &str) -> u16 {
        screen
            .lines()
            .position(|line| line.contains(marker))
            .expect("the prompt line is on screen") as u16
    }

    #[test]
    fn hints_can_be_hidden_and_the_panes_get_the_row_back() {
        let (_dir, mut app) = fixture();
        let shown = render(&mut app, 100, 12);
        assert!(shown.contains("h help"), "{shown}");
        let rows_before = shown.lines().count();

        app.on_key(key(crossterm::event::KeyCode::Char('H')));
        assert!(!app.session.config.show_hints);
        let hidden = render(&mut app, 100, 12);
        assert!(
            !hidden.contains("h help") && !hidden.contains("tab switch"),
            "{hidden}"
        );
        assert!(
            hidden.contains("key hints hidden"),
            "the status line stays: {hidden}"
        );
        assert_eq!(hidden.lines().count(), rows_before, "same screen size");
        assert!(app.viewport[0] > 0);

        // The pane is one row taller without the hint line.
        let tall_with = {
            let (_d, mut a) = fixture();
            render(&mut a, 100, 12);
            a.viewport[0]
        };
        assert_eq!(app.viewport[0], tall_with + 1);

        app.on_key(key(crossterm::event::KeyCode::Char('H')));
        assert!(render(&mut app, 100, 12).contains("h help"));
    }

    #[test]
    fn show_hints_false_in_the_config_starts_without_the_hint_line() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("left")).unwrap();
        fs::create_dir(dir.path().join("right")).unwrap();
        let config = bifold_core::config::Config {
            show_hints: false,
            ..Default::default()
        };
        let mut session = Session::with_themes_dir(config, None);
        let _ = session.panes[bifold_core::session::LEFT].navigate(&dir.path().join("left"));
        let mut app = App::new(session);
        for (w, h) in [(12, 4), (40, 8), (80, 24), (200, 60)] {
            let screen = render(&mut app, w, h);
            assert!(!screen.contains("h help"), "{w}x{h}: {screen}");
        }
    }

    #[test]
    fn the_prompt_lists_candidates_and_highlights_the_cycled_one() {
        let (dir, mut app) = fixture();
        fs::create_dir(dir.path().join("left/docs")).unwrap();
        fs::create_dir(dir.path().join("left/downloads")).unwrap();
        app.session.pane_mut().reload();
        press(&mut app, 'g');
        // Go to is prefilled with the current path: start from an empty line.
        app.on_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('u'),
            crossterm::event::KeyModifiers::CONTROL,
        ));
        assert!(
            render(&mut app, 100, 14).contains("Tab completes"),
            "a quiet reminder before the first Tab"
        );
        press(&mut app, 'd');
        press(&mut app, 'o');
        app.on_key(key(crossterm::event::KeyCode::Tab));
        let screen = render(&mut app, 100, 14);
        assert!(
            screen.contains("docs/") && screen.contains("downloads/"),
            "{screen}"
        );
        assert!(
            screen.contains("path: docs/"),
            "the input shows the inserted candidate: {screen}"
        );
        press(&mut app, 'x');
        app.on_key(key(crossterm::event::KeyCode::Tab));
        assert!(render(&mut app, 100, 14).contains("no match"));
    }

    #[test]
    fn completion_rows_survive_narrow_terminals() {
        let (dir, mut app) = fixture();
        for i in 0..40 {
            fs::create_dir(dir.path().join(format!("left/folder-number-{i:02}"))).unwrap();
        }
        app.session.pane_mut().reload();
        press(&mut app, 'g');
        app.on_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('u'),
            crossterm::event::KeyModifiers::CONTROL,
        ));
        press(&mut app, 'f');
        app.on_key(key(crossterm::event::KeyCode::Tab));
        for (w, h) in [(12, 4), (30, 6), (60, 10), (200, 60)] {
            let screen = render(&mut app, w, h);
            assert!(!screen.is_empty(), "{w}x{h}");
        }
        let wide = render(&mut app, 100, 14);
        assert!(
            wide.contains("more") || wide.contains('…'),
            "a long list is cut with a count: {wide}"
        );
    }
}
