//! Drawing. Follows the terminal mockup: sidebar, list, key bar.

use crate::app::{App, Overlay, Setting, View};
use mail_core::{
    APP_NAME, Row,
    keys::Action,
    when::{self, TimeFilter},
};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Clear, Paragraph},
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

const BG: Color = Color::Rgb(0x13, 0x13, 0x16);
const LOW: Color = Color::Rgb(0x0E, 0x0E, 0x11);
const ROW_SEL: Color = Color::Rgb(0x2A, 0x2A, 0x2D);
const LINE: Color = Color::Rgb(0x48, 0x45, 0x56);
const TEXT: Color = Color::Rgb(0xE4, 0xE1, 0xE6);
const DIM: Color = Color::Rgb(0xC9, 0xC4, 0xD9);
const FAINT: Color = Color::Rgb(0x93, 0x8E, 0xA2);
const PRIMARY: Color = Color::Rgb(0xC9, 0xBF, 0xFF);
const ACCENT: Color = Color::Rgb(0x6D, 0x4A, 0xFF);
const ON_ACCENT: Color = Color::Rgb(0xF4, 0xEE, 0xFF);
const SECOND: Color = Color::Rgb(0x47, 0x3A, 0x8C);
const ERROR: Color = Color::Rgb(0xFF, 0xB4, 0xAB);
const WARN: Color = Color::Rgb(0xFF, 0xB9, 0x5F);
const GOOD: Color = Color::Rgb(0x4A, 0xE1, 0x76);

fn fg(c: Color) -> Style {
    Style::new().fg(c)
}

/// Cuts or pads to an exact width on screen.
fn fit(s: &str, width: usize) -> String {
    let mut out = String::new();
    let mut used = 0;
    let full = s.width();
    for c in s.chars() {
        let w = c.width().unwrap_or(0);
        if used + w > width || (full > width && used + w > width.saturating_sub(1)) {
            break;
        }
        out.push(c);
        used += w;
    }
    if full > width && width > 0 {
        out.push('…');
        used += 1;
    }
    out.push_str(&" ".repeat(width.saturating_sub(used)));
    out
}

pub fn size(bytes: u64) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{} KB", bytes / 1024),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.0),
    }
}

pub fn draw(f: &mut Frame, app: &mut App) {
    let area = f.area();
    f.render_widget(Block::new().style(Style::new().bg(BG).fg(TEXT)), area);
    let [top, body, bottom] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .areas(area);
    top_bar(f, app, top);
    let main = if app.sidebar && area.width >= 80 {
        let [side, main] =
            Layout::horizontal([Constraint::Length(30), Constraint::Min(0)]).areas(body);
        sidebar(f, app, side);
        main
    } else {
        body
    };
    match &app.view {
        View::Index => index(f, app, main),
        View::Pager { .. } => pager(f, app, main),
        View::Subs { .. } => subscriptions(f, app, main),
        View::Outbox { .. } => outbox(f, app, main),
        View::Settings { .. } => settings(f, app, main),
        View::Help { .. } => help(f, app, main),
    }
    bottom_bar(f, app, bottom);
    overlay(f, app, area);
}

fn top_bar(f: &mut Frame, app: &App, area: Rect) {
    let s = &app.status;
    let (state, color) = if app.demo {
        ("[demo: invented email, no Google]".to_string(), WARN)
    } else if s.sign_in_needed {
        ("[signed out: run mail-tui signin]".into(), ERROR)
    } else if !s.error.is_empty() {
        (format!("[{}]", s.error), ERROR)
    } else if s.waiting > 0 {
        let done = s.stored as u64 * 100 / (s.stored + s.waiting).max(1) as u64;
        (
            format!(
                "[downloading: {done}%, about {} min left]",
                s.waiting.div_ceil(90)
            ),
            WARN,
        )
    } else if !s.listed {
        ("[starting the first sync]".into(), WARN)
    } else if s.pending_changes + s.sending > 0 {
        ("[sending changes]".into(), WARN)
    } else {
        (
            format!(
                "[synced {}]",
                s.last_sync.map_or("never".into(), when::short)
            ),
            GOOD,
        )
    };
    let left = format!(" {}  {}", APP_NAME, s.email);
    let room = (area.width as usize).saturating_sub(state.width() + 2);
    let line = Line::from(vec![
        Span::styled(fit(&left, room), fg(TEXT)),
        Span::styled(format!(" {state} "), fg(color)),
    ]);
    f.render_widget(Paragraph::new(line).style(Style::new().bg(LOW)), area);
}

fn sidebar(f: &mut Frame, app: &App, area: Rect) {
    let block = Block::bordered()
        .border_style(fg(LINE))
        .style(Style::new().bg(LOW));
    let inner = block.inner(area);
    f.render_widget(block, area);
    let w = inner.width as usize;
    let head = |title: &str, action: Action| {
        let key = format!("[{}]", app.keys.hint(action));
        Line::from(vec![
            Span::styled(fit(title, w.saturating_sub(key.width())), fg(FAINT)),
            Span::styled(key, fg(PRIMARY)),
        ])
    };
    let item = |name: &str, count: u32, on: bool| {
        let count = format!("[{count}]");
        let text = format!(
            "{} {}{count}",
            if on { ">" } else { " " },
            fit(name, w.saturating_sub(count.width() + 3))
        );
        Line::styled(
            format!("{text} "),
            if on {
                Style::new().fg(PRIMARY).bg(SECOND)
            } else {
                fg(DIM)
            },
        )
    };
    let compose = format!("[{}] NEW MESSAGE", app.keys.hint(Action::Compose));
    let pad = w.saturating_sub(compose.width()) / 2;
    let mut lines = vec![
        Line::styled(
            fit(&format!("{}{compose}", " ".repeat(pad)), w),
            Style::new().bg(ACCENT).fg(ON_ACCENT),
        ),
        Line::raw(""),
        head("FOLDERS", Action::Folder),
    ];
    // Always the inbox, plus the folder in use and any with unread email.
    for folder in &app.folders {
        let on = folder.id == app.query.folder;
        if on || folder.id == "INBOX" || (folder.unread > 0 && folder.id != "SPAM") {
            lines.push(item(&folder.name, folder.unread, on));
        }
        if lines.len() > 10 {
            break;
        }
    }
    lines.extend([Line::raw(""), head("TIME FILTER", Action::Time)]);
    for (time, count) in &app.times {
        lines.push(item(time.label(), *count, *time == app.query.time));
    }
    if app.settings.ai_enabled || app.categories.iter().any(|c| c.1 > 0) {
        lines.extend([Line::raw(""), head("AI CATEGORIES", Action::Category)]);
        for (name, count) in &app.categories {
            lines.push(item(
                name,
                *count,
                app.query.category.as_deref() == Some(name),
            ));
        }
    }
    lines.extend([
        Line::raw(""),
        head("Subscriptions", Action::Subscriptions),
        head(
            &format!(
                "Outbox ({})",
                app.status.sending + app.status.outbox_problems
            ),
            Action::Outbox,
        ),
        head("Settings", Action::Settings),
    ]);
    f.render_widget(Paragraph::new(lines), inner);
}

/// Draws a title line and returns the space below it.
fn titled(f: &mut Frame, area: Rect, title: &str, note: &str, right: &str) -> Rect {
    let block = Block::bordered().border_style(fg(LINE));
    let inner = block.inner(area);
    f.render_widget(block, area);
    let [head, rest] = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(inner);
    let room = (head.width as usize).saturating_sub(right.width() + title.width() + 3);
    let line = Line::from(vec![
        Span::styled(
            format!(" {title} "),
            fg(PRIMARY).add_modifier(Modifier::BOLD),
        ),
        Span::styled(fit(note, room), fg(DIM)),
        Span::styled(format!("{right} "), fg(DIM)),
    ]);
    f.render_widget(Paragraph::new(line).style(Style::new().bg(ROW_SEL)), head);
    rest
}

/// First visible line so that the selected one stays on screen.
fn window(top: usize, sel: usize, height: usize) -> usize {
    if sel < top {
        sel
    } else if sel >= top + height {
        sel + 1 - height.max(1)
    } else {
        top
    }
}

fn index(f: &mut Frame, app: &mut App, area: Rect) {
    let q = &app.query;
    let mut note: Vec<String> = vec![];
    if q.time != TimeFilter::Any {
        note.push(q.time.label().into());
    }
    note.extend(q.category.clone());
    if !q.search.is_empty() {
        note.push(format!("search: {}", q.search));
    }
    if q.oldest_first {
        note.push("oldest first".into());
    }
    let right = if app.tagged.is_empty() {
        format!("{} emails", app.total)
    } else {
        format!("{} tagged of {}", app.tagged.len(), app.total)
    };
    let title = app.folder_name().to_uppercase();
    let rest = titled(f, area, &title, &note.join(", "), &right);
    app.height = rest.height as usize;
    app.top = window(app.top, app.sel, app.height);
    if app.rows.is_empty() {
        let text = if app.status.listed || app.demo {
            "Nothing here."
        } else {
            "Waiting for the first emails from Gmail."
        };
        f.render_widget(Paragraph::new(format!("\n {text}")).style(fg(FAINT)), rest);
        return;
    }
    let sent = matches!(app.query.folder.as_str(), "SENT" | "DRAFT");
    let lines: Vec<Line> = app
        .rows
        .iter()
        .enumerate()
        .skip(app.top)
        .take(app.height)
        .map(|(i, row)| {
            list_line(
                row,
                i == app.sel,
                app.tagged.contains(&row.id),
                sent,
                rest.width as usize,
            )
        })
        .collect();
    f.render_widget(Paragraph::new(lines), rest);
}

fn list_line(row: &Row, selected: bool, tagged: bool, sent: bool, width: usize) -> Line<'static> {
    let text = if row.unread {
        fg(TEXT).add_modifier(Modifier::BOLD)
    } else {
        fg(DIM)
    };
    let who = if sent {
        format!("To: {}", row.recipients)
    } else {
        row.from.short().to_string()
    };
    let who_width = if width >= 90 { 22 } else { (width / 4).max(8) };
    let time = when::short(row.date);
    let mut extra = String::new();
    if let Some(c) = &row.category {
        extra.push_str(&format!(" [{c}]"));
    }
    if row.attachments > 0 {
        extra.push_str(" [file]");
    }
    // Marker, tag box, flag, sender, subject, time.
    let fixed = 1 + 4 + 2 + who_width + 1 + time.width() + 2;
    let room = width.saturating_sub(fixed);
    if room < extra.width() + 20 {
        extra.clear();
    }
    let subject_width = row.subject.width().min(room - extra.width().min(room));
    let subject = fit(
        if row.subject.is_empty() {
            "(no subject)"
        } else {
            &row.subject
        },
        subject_width.max(12).min(room),
    );
    let gap = room.saturating_sub(subject.width() + extra.width());
    Line::from(vec![
        Span::styled(if selected { ">" } else { " " }, fg(PRIMARY)),
        Span::styled(
            if tagged { "[x] " } else { "[ ] " },
            fg(if tagged { PRIMARY } else { LINE }),
        ),
        Span::styled(if row.flagged { "! " } else { "  " }, fg(WARN)),
        Span::styled(fit(&who, who_width), text),
        Span::raw(" "),
        Span::styled(subject, text),
        Span::styled(extra, fg(PRIMARY)),
        Span::raw(" ".repeat(gap)),
        Span::styled(format!(" {time} "), fg(FAINT)),
    ])
    .style(if selected {
        Style::new().bg(ROW_SEL)
    } else {
        Style::new()
    })
}

fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut out = vec![];
    for line in text.lines() {
        if line.width() <= width {
            out.push(line.to_string());
        } else {
            out.extend(
                textwrap::wrap(line, width.max(1))
                    .into_iter()
                    .map(|l| l.into_owned()),
            );
        }
    }
    out
}

fn pager(f: &mut Frame, app: &mut App, area: Rect) {
    let right = format!("{}/{}", (app.sel + 1).min(app.total as usize), app.total);
    let title = app.folder_name().to_uppercase();
    let rest = titled(f, area, &title, "", &right);
    let View::Pager { mail, scroll } = &app.view else {
        return;
    };
    let width = (rest.width as usize).saturating_sub(2).clamp(1, 100);
    let mut lines: Vec<Line> = vec![];
    let mut header = |name: &str, value: String, style: Style| {
        for (i, part) in wrap(&value, width.saturating_sub(9).max(1))
            .into_iter()
            .take(3)
            .enumerate()
        {
            let label = if i == 0 { name } else { "" };
            lines.push(Line::from(vec![
                Span::styled(format!(" {label:<9}"), fg(FAINT)),
                Span::styled(part, style),
            ]));
        }
    };
    let subject = if mail.row.subject.is_empty() {
        "(no subject)"
    } else {
        &mail.row.subject
    };
    header(
        "Subject",
        subject.into(),
        fg(TEXT).add_modifier(Modifier::BOLD),
    );
    header("From", mail.row.from.full(), fg(TEXT));
    header("To", mail_core::parse::join(&mail.to), fg(DIM));
    if !mail.cc.is_empty() {
        header("Cc", mail_core::parse::join(&mail.cc), fg(DIM));
    }
    header("Date", when::long(mail.row.date), fg(DIM));
    if !mail.files.is_empty() {
        let files: Vec<String> = mail
            .files
            .iter()
            .map(|a| format!("{} ({})", a.name, size(a.size)))
            .collect();
        header(
            "Files",
            format!(
                "{}  [{}] saves",
                files.join(", "),
                app.keys.hint(Action::Attachments)
            ),
            fg(PRIMARY),
        );
    }
    let mut marks: Vec<String> = vec![];
    if mail.row.flagged {
        marks.push("flagged".into());
    }
    marks.extend(mail.row.category.clone());
    if mail.row.unsubscribable {
        marks.push(format!(
            "mailing list, [{}] unsubscribes",
            app.keys.hint(Action::Unsubscribe)
        ));
    }
    if !marks.is_empty() {
        header("Marks", marks.join(", "), fg(WARN));
    }
    lines.push(Line::styled(format!(" {}", "─".repeat(width)), fg(LINE)));
    let body = if mail.body.is_empty() {
        "(this email has no text; open it in Gmail)"
    } else {
        &mail.body
    };
    for line in wrap(body, width) {
        let style = if line.starts_with('>') {
            fg(FAINT)
        } else {
            fg(TEXT)
        };
        lines.push(Line::styled(format!(" {line}"), style));
    }
    if !mail.links.is_empty() {
        lines.push(Line::raw(""));
        lines.push(Line::styled(
            format!(" Links ([{}] opens one)", app.keys.hint(Action::Links)),
            fg(FAINT),
        ));
        for (i, link) in mail.links.iter().enumerate() {
            lines.push(Line::styled(
                format!(" {}", fit(&format!("[{}] {link}", i + 1), width)),
                fg(PRIMARY),
            ));
        }
    }
    app.lines = lines.len();
    app.height = rest.height as usize;
    let scroll = (*scroll).min(app.lines.saturating_sub(app.height));
    let shown: Vec<Line> = lines.into_iter().skip(scroll).take(app.height).collect();
    f.render_widget(Paragraph::new(shown), rest);
}

fn subscriptions(f: &mut Frame, app: &mut App, area: Rect) {
    let rest = titled(
        f,
        area,
        "SUBSCRIPTIONS",
        "mailing lists by sender",
        &format!("{} senders", app.subs.len()),
    );
    app.height = rest.height as usize;
    let View::Subs { sel } = app.view else { return };
    let top = window(0, sel, app.height);
    if app.subs.is_empty() {
        f.render_widget(
            Paragraph::new("\n No mailing lists found.").style(fg(FAINT)),
            rest,
        );
        return;
    }
    let width = rest.width as usize;
    let lines: Vec<Line> = app
        .subs
        .iter()
        .enumerate()
        .skip(top)
        .take(app.height)
        .map(|(i, s)| {
            let (state, color) = match (s.unsubscribed, s.still_sending) {
                (true, true) => ("still sending", WARN),
                (true, false) => ("unsubscribed", GOOD),
                _ => ("", DIM),
            };
            let counts = format!(
                "{:>6} emails {:>6} unread  {:>9} ",
                s.total,
                s.unread,
                when::short(s.latest)
            );
            let name = if s.name.is_empty() {
                s.sender.clone()
            } else {
                format!("{}  {}", s.name, s.sender)
            };
            let room = width.saturating_sub(counts.width() + 1 + 15);
            Line::from(vec![
                Span::styled(if i == sel { ">" } else { " " }, fg(PRIMARY)),
                Span::styled(fit(&name, room), fg(TEXT)),
                Span::styled(format!(" {state:<14}"), fg(color)),
                Span::styled(counts, fg(DIM)),
            ])
            .style(if i == sel {
                Style::new().bg(ROW_SEL)
            } else {
                Style::new()
            })
        })
        .collect();
    f.render_widget(Paragraph::new(lines), rest);
}

fn outbox(f: &mut Frame, app: &mut App, area: Rect) {
    let rest = titled(f, area, "OUTBOX", "", "");
    app.height = rest.height as usize;
    let View::Outbox { items, sel } = &app.view else {
        return;
    };
    if items.is_empty() {
        f.render_widget(
            Paragraph::new("\n Nothing waiting to be sent.").style(fg(FAINT)),
            rest,
        );
        return;
    }
    let width = rest.width as usize;
    let lines: Vec<Line> = items
        .iter()
        .enumerate()
        .skip(window(0, *sel, app.height))
        .take(app.height)
        .map(|(i, m)| {
            let (state, color) = match m.state.as_str() {
                "uncertain" => ("may have been sent, check Sent in Gmail", WARN),
                "failed" => ("not sent", ERROR),
                "sending" => ("sending", GOOD),
                _ => ("waiting to send", DIM),
            };
            let why = if m.error.is_empty() {
                String::new()
            } else {
                format!(" ({})", m.error)
            };
            let text = format!("{}  to {}", m.subject, m.recipients);
            Line::from(vec![
                Span::styled(if i == *sel { "> " } else { "  " }, fg(PRIMARY)),
                Span::styled(fit(&text, width / 2), fg(TEXT)),
                Span::styled(format!("  {state}{why}"), fg(color)),
            ])
        })
        .collect();
    f.render_widget(Paragraph::new(lines), rest);
}

fn settings(f: &mut Frame, app: &mut App, area: Rect) {
    let note = format!("stored in {}", app.home_path());
    let rest = titled(f, area, "SETTINGS", &note, "enter changes");
    app.height = rest.height as usize;
    let View::Settings { sel } = app.view else {
        return;
    };
    let lines: Vec<Line> = app
        .settings_list()
        .into_iter()
        .enumerate()
        .skip(window(0, sel, app.height))
        .take(app.height)
        .map(|(i, s)| {
            let (name, value) = match s {
                Setting::ApproveErase => (
                    "Large erase waiting".to_string(),
                    format!(
                        "Gmail no longer has {} emails kept here",
                        app.status.erase_pending.unwrap_or(0)
                    ),
                ),
                Setting::DisplayName => (
                    "Your name on sent email".into(),
                    app.settings.display_name.clone(),
                ),
                Setting::Ai => (
                    "AI categories (Ollama)".into(),
                    if app.settings.ai_enabled { "on" } else { "off" }.into(),
                ),
                Setting::AiModel => ("AI model".into(), app.settings.ai_model.clone()),
                Setting::Key(a) => (format!("Key: {}", a.label()), app.keys.keys(a).join("  ")),
            };
            Line::from(vec![
                Span::styled(if i == sel { "> " } else { "  " }, fg(PRIMARY)),
                Span::styled(fit(&name, 38), fg(DIM)),
                Span::styled(value, fg(TEXT)),
            ])
            .style(if i == sel {
                Style::new().bg(ROW_SEL)
            } else {
                Style::new()
            })
        })
        .collect();
    f.render_widget(Paragraph::new(lines), rest);
}

fn help(f: &mut Frame, app: &mut App, area: Rect) {
    let rest = titled(f, area, "ALL KEYS", "change them in Settings", "");
    let View::Help { scroll } = app.view else {
        return;
    };
    let mut lines: Vec<Line> = Action::ALL
        .iter()
        .map(|a| {
            Line::from(vec![
                Span::styled(
                    format!("  {}", fit(&app.keys.keys(*a).join("  "), 28)),
                    fg(PRIMARY),
                ),
                Span::styled(a.label(), fg(TEXT)),
            ])
        })
        .collect();
    lines.push(Line::raw(""));
    lines.push(Line::styled(
        "  With emails tagged, actions apply to all tagged emails.",
        fg(DIM),
    ));
    lines.push(Line::styled(
        "  In an open email, enter scrolls down. Ctrl-C quits from anywhere.",
        fg(DIM),
    ));
    app.lines = lines.len();
    app.height = rest.height as usize;
    let scroll = scroll.min(app.lines.saturating_sub(app.height));
    f.render_widget(
        Paragraph::new(
            lines
                .into_iter()
                .skip(scroll)
                .take(app.height)
                .collect::<Vec<_>>(),
        ),
        rest,
    );
}

fn bottom_bar(f: &mut Frame, app: &App, area: Rect) {
    let mode = match app.view {
        View::Index => "INDEX",
        View::Pager { .. } => "EMAIL",
        View::Subs { .. } => "SUBSCRIPTIONS",
        View::Outbox { .. } => "OUTBOX",
        View::Settings { .. } => "SETTINGS",
        View::Help { .. } => "HELP",
    };
    let mut spans = vec![
        Span::styled(format!(" {mode} "), Style::new().bg(ACCENT).fg(ON_ACCENT)),
        Span::raw(" "),
    ];
    let fresh = app
        .note
        .as_ref()
        .filter(|(_, at)| app.busy || at.elapsed().as_secs() < 8);
    if let Some((text, _)) = fresh {
        spans.push(Span::styled(text.clone(), fg(WARN)));
    } else if app.status.erase_pending.is_some() && matches!(app.view, View::Index) {
        let key = app.keys.hint(Action::Settings);
        spans.push(Span::styled(
            format!("Gmail is missing many emails kept here. Press {key} to decide."),
            fg(ERROR),
        ));
    } else if app.status.outbox_problems > 0 && matches!(app.view, View::Index) {
        let key = app.keys.hint(Action::Outbox);
        spans.push(Span::styled(
            format!("An email was not sent. Press {key} for the outbox."),
            fg(ERROR),
        ));
    } else {
        let hints: &[(Action, &str)] = match app.view {
            View::Subs { .. } => &[
                (Action::Unsubscribe, "unsubscribe"),
                (Action::UnsubscribeDelete, "unsubscribe + delete all"),
                (Action::Open, "show emails"),
                (Action::Back, "back"),
            ],
            View::Index | View::Pager { .. } => &[
                (Action::Delete, "delete"),
                (Action::Undo, "undo"),
                (Action::Archive, "archive"),
                (Action::Reply, "reply"),
                (Action::GroupReply, "reply all"),
                (Action::Forward, "forward"),
                (Action::Flag, "flag"),
                (Action::OpenInGmail, "Gmail"),
                (Action::Back, "back/quit"),
            ],
            _ => &[(Action::Back, "back")],
        };
        for (action, label) in hints {
            spans.push(Span::styled(
                app.keys.hint(*action).to_string(),
                fg(PRIMARY),
            ));
            spans.push(Span::styled(format!(":{label}  "), fg(DIM)));
        }
        spans.push(Span::styled(
            format!("{}:all keys", app.keys.hint(Action::Help)),
            fg(DIM),
        ));
    }
    f.render_widget(
        Paragraph::new(Line::from(spans)).style(Style::new().bg(LOW)),
        area,
    );
}

fn overlay(f: &mut Frame, app: &App, area: Rect) {
    let Some(overlay) = &app.overlay else { return };
    let box_of = |height: u16| {
        let w = area.width.saturating_sub(4).min(90);
        let h = height.min(area.height);
        Rect {
            x: area.x + (area.width - w) / 2,
            y: area.y + (area.height - h) / 3,
            width: w,
            height: h,
        }
    };
    let (rect, title, lines) = match overlay {
        Overlay::Prompt { title, text, .. } => {
            let rect = box_of(3);
            // Keep the end of long input in view.
            let room = (rect.width as usize).saturating_sub(4);
            let skip = text.chars().count().saturating_sub(room);
            let text: String = text.chars().skip(skip).collect();
            (
                rect,
                title.clone(),
                vec![Line::styled(format!(" {text}█"), fg(TEXT))],
            )
        }
        Overlay::Confirm { text, .. } => {
            let w = (area.width.saturating_sub(8) as usize).clamp(1, 84);
            let mut lines: Vec<Line> = wrap(text, w)
                .into_iter()
                .map(|l| Line::raw(format!(" {l}")))
                .collect();
            lines.push(Line::raw(""));
            lines.push(Line::styled(" y: yes    n: no", fg(PRIMARY)));
            (
                box_of(lines.len() as u16 + 2),
                "Please confirm".into(),
                lines,
            )
        }
        Overlay::Menu { title, items, sel } => {
            let rect = box_of(items.len() as u16 + 2);
            let room = (rect.width as usize).saturating_sub(4);
            let height = rect.height.saturating_sub(2) as usize;
            let lines = items
                .iter()
                .enumerate()
                .skip(window(0, *sel, height))
                .take(height)
                .map(|(i, (label, _))| {
                    let style = if i == *sel {
                        Style::new().bg(SECOND).fg(PRIMARY)
                    } else {
                        fg(TEXT)
                    };
                    Line::styled(format!(" {} ", fit(label, room)), style)
                })
                .collect();
            (rect, title.clone(), lines)
        }
    };
    f.render_widget(Clear, rect);
    let block = Block::bordered()
        .border_style(fg(ACCENT))
        .title(Span::styled(format!(" {} ", title), fg(PRIMARY)))
        .style(Style::new().bg(LOW));
    f.render_widget(Paragraph::new(lines).block(block), rect);
}
