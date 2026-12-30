//! What the terminal app shows and how keys change it. Drawing is in `ui.rs`.

use anyhow::{Context, Result};
use mail_core::{
    Home, Mail, PersonDir, Query, Row, Settings, Store,
    actions::Change,
    compose::{Draft, OutboxItem},
    gmail_link,
    keys::{self, Action, INDEX, KeyMap, PAGER, SUBS},
    store::{Folder, INBOX, Status},
    sync::Worker,
    unsub::{self, Outcome, Subscription},
    when::TimeFilter,
};
use ratatui::{
    DefaultTerminal,
    crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
};
use std::{
    collections::BTreeSet,
    process::{Command, Stdio},
    sync::mpsc::{Receiver, Sender, channel},
    time::{Duration, Instant},
};

const PAGE: u32 = 500;

pub enum View {
    Index,
    Pager { mail: Box<Mail>, scroll: usize },
    Subs { sel: usize },
    Outbox { items: Vec<OutboxItem>, sel: usize },
    Settings { sel: usize },
    Help { scroll: usize },
}

pub enum Overlay {
    Prompt {
        kind: Prompt,
        title: String,
        text: String,
    },
    Menu {
        title: String,
        items: Vec<(String, Choice)>,
        sel: usize,
    },
    Confirm {
        text: String,
        yes: Choice,
    },
}

#[derive(Clone)]
pub enum Prompt {
    Search,
    DisplayName,
    AiModel,
    Keys(Action),
}

#[derive(Clone)]
pub enum Choice {
    Folder(String),
    Time(TimeFilter),
    Category(Option<String>),
    SaveFile(String, usize),
    OpenLink(String),
    Unsubscribe { sender: String, delete: bool },
    DeleteAll(String),
    Send(Box<Draft>),
    Edit(Box<Draft>),
    Reedit(Box<Draft>, String),
    Retry(i64),
    Discard(i64),
    ApproveErase,
    Nothing,
}

/// Lines on the settings screen.
#[derive(Clone, Copy, PartialEq)]
pub enum Setting {
    ApproveErase,
    DisplayName,
    Ai,
    AiModel,
    Key(Action),
}

pub struct App {
    pub store: Store,
    home: Home,
    dir: PersonDir,
    pub demo: bool,
    pub settings: Settings,
    pub keys: KeyMap,
    pub query: Query,
    pub rows: Vec<Row>,
    limit: u32,
    pub total: u32,
    pub sel: usize,
    pub top: usize,
    pub tagged: BTreeSet<String>,
    pub folders: Vec<Folder>,
    pub times: Vec<(TimeFilter, u32)>,
    pub categories: Vec<(String, u32)>,
    pub subs: Vec<Subscription>,
    pub status: Status,
    pub view: View,
    pub overlay: Option<Overlay>,
    pub sidebar: bool,
    pub note: Option<(String, Instant)>,
    /// Text rows visible in the main pane, set while drawing.
    pub height: usize,
    /// Lines in the open email or help screen, set while drawing.
    pub lines: usize,
    counter: i64,
    loaded: Instant,
    results: (Sender<String>, Receiver<String>),
    pub busy: bool,
    redraw_all: bool,
    quit: bool,
}

pub fn run(home: Home, dir: PersonDir, demo: bool) -> Result<()> {
    let mut app = App::new(home.clone(), dir.clone(), demo)?;
    let worker = (!demo).then(|| Worker::start(&home, &dir));
    let mut terminal = ratatui::init();
    let result = app.main_loop(&mut terminal);
    ratatui::restore();
    if let Some(worker) = worker {
        let s = app.store.status()?;
        if s.sending + s.pending_changes > 0 && s.error.is_empty() {
            println!("Finishing up with Gmail...");
            let until = Instant::now() + Duration::from_secs(8);
            while Instant::now() < until {
                let s = app.store.status()?;
                if s.sending + s.pending_changes == 0 || !s.error.is_empty() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        worker.stop(Duration::from_secs(5));
        let s = app.store.status()?;
        if s.sending + s.pending_changes > 0 {
            println!(
                "Some changes have not reached Gmail yet. They are saved and go out next time the app runs."
            );
        }
    }
    result
}

/// Opens an address with the system's browser, without waiting for it.
pub fn open_in_browser(url: &str) -> Result<()> {
    if !["https://", "http://", "mailto:"]
        .iter()
        .any(|p| url.starts_with(p))
    {
        anyhow::bail!("not a web address");
    }
    for program in ["xdg-open", "termux-open-url", "open"] {
        let started = Command::new(program)
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        if let Ok(mut child) = started {
            std::thread::spawn(move || child.wait());
            return Ok(());
        }
    }
    anyhow::bail!("no program found to open web pages")
}

impl App {
    pub fn new(home: Home, dir: PersonDir, demo: bool) -> Result<Self> {
        let store = Store::open(&dir)?;
        let settings = dir.settings()?;
        let mut app = Self {
            keys: KeyMap::new(&settings.keys),
            counter: store.change_counter()?,
            store,
            home,
            dir,
            demo,
            settings,
            query: Query::default(),
            rows: vec![],
            limit: PAGE,
            total: 0,
            sel: 0,
            top: 0,
            tagged: BTreeSet::new(),
            folders: vec![],
            times: vec![],
            categories: vec![],
            subs: vec![],
            status: Status::default(),
            view: View::Index,
            overlay: None,
            sidebar: true,
            note: None,
            height: 20,
            lines: 0,
            loaded: Instant::now(),
            results: channel(),
            busy: false,
            redraw_all: false,
            quit: false,
        };
        app.reload()?;
        Ok(app)
    }

    fn main_loop(&mut self, terminal: &mut DefaultTerminal) -> Result<()> {
        while !self.quit {
            if std::mem::take(&mut self.redraw_all) {
                terminal.clear()?;
            }
            terminal.draw(|f| crate::ui::draw(f, self))?;
            if event::poll(Duration::from_millis(400))? {
                // Handle everything already typed before drawing again.
                loop {
                    if let Event::Key(key) = event::read()?
                        && key.kind != KeyEventKind::Release
                        && let Err(e) = self.key(key)
                    {
                        self.say(format!("{e:#}"));
                    }
                    if self.quit || self.redraw_all || !event::poll(Duration::ZERO)? {
                        break;
                    }
                }
            }
            while let Ok(text) = self.results.1.try_recv() {
                self.busy = false;
                self.say(text);
                self.reload()?;
            }
            // Another app or the syncer changed something.
            if self.loaded.elapsed() > Duration::from_millis(900)
                && self.store.change_counter()? != self.counter
            {
                self.reload()?;
            }
        }
        Ok(())
    }

    pub fn say(&mut self, text: impl Into<String>) {
        self.note = Some((text.into(), Instant::now()));
    }

    pub fn reload(&mut self) -> Result<()> {
        self.counter = self.store.change_counter()?;
        let current = self.rows.get(self.sel).map(|r| r.id.clone());
        self.rows = self.store.list(&self.query, self.limit, 0)?;
        self.total = self.store.total(&self.query)?;
        if let Some(at) = current.and_then(|id| self.rows.iter().position(|r| r.id == id)) {
            self.sel = at;
        }
        self.sel = self.sel.min(self.rows.len().saturating_sub(1));
        self.folders = self.store.folders()?;
        self.times = TimeFilter::ALL
            .into_iter()
            .map(|time| {
                Ok((
                    time,
                    self.store.total(&Query {
                        time,
                        ..self.query.clone()
                    })?,
                ))
            })
            .collect::<Result<_>>()?;
        self.categories = self.store.category_counts(&self.query)?;
        self.status = self.store.status()?;
        if let View::Subs { sel } = &mut self.view {
            self.subs = self.store.subscriptions()?;
            *sel = (*sel).min(self.subs.len().saturating_sub(1));
        }
        if let View::Outbox { items, sel } = &mut self.view {
            *items = self.store.outbox()?;
            *sel = (*sel).min(items.len().saturating_sub(1));
        }
        self.loaded = Instant::now();
        Ok(())
    }

    /// Shows a different list from the top.
    fn show(&mut self, change: impl FnOnce(&mut Query)) -> Result<()> {
        change(&mut self.query);
        self.view = View::Index;
        self.rows.clear();
        self.tagged.clear();
        self.limit = PAGE;
        (self.sel, self.top) = (0, 0);
        self.reload()
    }

    pub fn folder_name(&self) -> &str {
        self.folders
            .iter()
            .find(|f| f.id == self.query.folder)
            .map_or("Mail", |f| f.name.as_str())
    }

    pub fn settings_list(&self) -> Vec<Setting> {
        let mut list = vec![];
        if self.status.erase_pending.is_some() {
            list.push(Setting::ApproveErase);
        }
        list.extend([Setting::DisplayName, Setting::Ai, Setting::AiModel]);
        list.extend(Action::ALL.iter().map(|a| Setting::Key(*a)));
        list
    }

    // ---- keys ----

    fn key(&mut self, key: KeyEvent) -> Result<()> {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.quit = true;
            return Ok(());
        }
        if self.overlay.is_some() {
            return self.overlay_key(key);
        }
        let Some(name) = key_name(key) else {
            return Ok(());
        };
        let context = match self.view {
            View::Index => INDEX,
            View::Pager { .. } => PAGER,
            _ => SUBS,
        };
        // Esc and Enter always work, so nobody gets stuck after changing keys.
        if name == "esc" && context != INDEX {
            return self.act(Action::Back);
        }
        if name == "enter" && context == PAGER {
            return self.act(Action::Down);
        }
        match self.keys.action(context, &name) {
            Some(action) => self.act(action),
            None if name == "enter" => self.act(Action::Open),
            None => {
                let help = self.keys.hint(Action::Help).to_string();
                self.say(format!(
                    "{name} does nothing here. Press {help} for all keys."
                ));
                Ok(())
            }
        }
    }

    fn overlay_key(&mut self, key: KeyEvent) -> Result<()> {
        let Some(overlay) = &mut self.overlay else {
            return Ok(());
        };
        match overlay {
            Overlay::Prompt { kind, text, .. } => match key.code {
                KeyCode::Esc => self.overlay = None,
                KeyCode::Backspace => {
                    text.pop();
                }
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => text.clear(),
                KeyCode::Char(c)
                    if !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    text.push(c)
                }
                KeyCode::Enter => {
                    let (kind, text) = (kind.clone(), text.clone());
                    self.overlay = None;
                    return self.prompted(kind, text);
                }
                _ => {}
            },
            Overlay::Menu { items, sel, .. } => match key.code {
                KeyCode::Esc | KeyCode::Char('q') => self.overlay = None,
                KeyCode::Down | KeyCode::Char('j') => {
                    *sel = (*sel + 1).min(items.len().saturating_sub(1))
                }
                KeyCode::Up | KeyCode::Char('k') => *sel = sel.saturating_sub(1),
                KeyCode::Home => *sel = 0,
                KeyCode::End => *sel = items.len().saturating_sub(1),
                KeyCode::Char(c @ '1'..='9') if (c as usize - '1' as usize) < items.len() => {
                    *sel = c as usize - '1' as usize;
                }
                KeyCode::Enter => {
                    let choice = items.get(*sel).map(|i| i.1.clone());
                    self.overlay = None;
                    if let Some(choice) = choice {
                        return self.choose(choice);
                    }
                }
                _ => {}
            },
            Overlay::Confirm { yes, .. } => match key.code {
                KeyCode::Char('y' | 'Y') => {
                    let yes = yes.clone();
                    self.overlay = None;
                    return self.choose(yes);
                }
                KeyCode::Char('n' | 'N' | 'q') | KeyCode::Esc => self.overlay = None,
                _ => {}
            },
        }
        Ok(())
    }

    fn prompted(&mut self, kind: Prompt, text: String) -> Result<()> {
        match kind {
            Prompt::Search => return self.show(|q| q.search = text),
            Prompt::DisplayName => self.settings.display_name = text.trim().into(),
            Prompt::AiModel => {
                if !text.trim().is_empty() {
                    self.settings.ai_model = text.trim().into();
                }
            }
            Prompt::Keys(action) => {
                let list: Vec<String> = if text.trim().is_empty() {
                    action
                        .default_keys()
                        .iter()
                        .map(|k| k.to_string())
                        .collect()
                } else {
                    text.split_whitespace().map(String::from).collect()
                };
                keys::rebind(&mut self.settings.keys, action, &list).map_err(anyhow::Error::msg)?;
                self.keys = KeyMap::new(&self.settings.keys);
            }
        }
        self.dir.save_settings(&self.settings)?;
        self.say("Saved");
        Ok(())
    }

    fn choose(&mut self, choice: Choice) -> Result<()> {
        match choice {
            Choice::Nothing => {}
            Choice::Folder(id) => return self.show(|q| (q.folder, q.search) = (id, String::new())),
            Choice::Time(time) => return self.show(|q| q.time = time),
            Choice::Category(c) => return self.show(|q| q.category = c),
            Choice::SaveFile(id, index) => {
                let path = self.dir.save_attachment(&id, index)?;
                self.say(format!("Saved to {}", path.display()));
            }
            Choice::OpenLink(url) => {
                open_in_browser(&url)?;
                self.say("Opened in the browser");
            }
            Choice::Unsubscribe { sender, delete } => self.unsubscribe(sender, delete),
            Choice::DeleteAll(sender) => {
                let done = self.store.delete_all_from(&sender)?;
                self.say(done.unwrap_or_else(|| "Nothing to delete".into()));
                self.reload()?;
            }
            Choice::Send(draft) => {
                if let Err(e) = self.store.send(&draft) {
                    self.ask_draft(format!("Not sent: {e:#}"), draft);
                    return Ok(());
                }
                self.say(if self.demo {
                    "In the outbox. The demo never sends."
                } else {
                    "Sending"
                });
                self.reload()?;
            }
            Choice::Edit(draft) => return self.edit(*draft, None),
            Choice::Reedit(draft, text) => return self.edit(*draft, Some(text)),
            Choice::Retry(seq) => {
                self.store.outbox_retry(seq)?;
                self.reload()?;
            }
            Choice::Discard(seq) => {
                self.store.outbox_discard(seq)?;
                self.reload()?;
            }
            Choice::ApproveErase => {
                self.store.approve_erase()?;
                self.say("Checking Gmail once more, then erasing");
                self.reload()?;
            }
        }
        Ok(())
    }

    /// The emails an action applies to: the tagged ones, or the current one.
    fn targets(&self) -> Vec<String> {
        match &self.view {
            View::Pager { mail, .. } => vec![mail.row.id.clone()],
            View::Index if !self.tagged.is_empty() => self.tagged.iter().cloned().collect(),
            View::Index => self
                .rows
                .get(self.sel)
                .map(|r| r.id.clone())
                .into_iter()
                .collect(),
            _ => vec![],
        }
    }

    fn change(&mut self, change: Change, leaves_list: bool) -> Result<()> {
        let ids = self.targets();
        let done = self.store.apply(&ids, change)?;
        let Some(done) = done else {
            self.say("Nothing to change");
            return Ok(());
        };
        let undo = self.keys.hint(Action::Undo).to_string();
        self.say(format!("{done}. {undo} undoes it."));
        self.tagged.clear();
        self.reload()?;
        if let View::Pager { mail, .. } = &self.view {
            if leaves_list {
                // The email left the list, so the next one is now at the same place.
                let still_here = self.rows.get(self.sel).is_some_and(|r| r.id == mail.row.id);
                let next = self.sel + still_here as usize;
                if next < self.rows.len() {
                    self.sel = next;
                    self.open()?;
                } else {
                    self.view = View::Index;
                }
            } else {
                self.refresh_open_mail()?;
            }
        }
        Ok(())
    }

    fn refresh_open_mail(&mut self) -> Result<()> {
        if let View::Pager { mail, .. } = &mut self.view
            && let Some(new) = self.store.mail(&mail.row.id)?
        {
            **mail = new;
        }
        Ok(())
    }

    fn open(&mut self) -> Result<()> {
        let Some(row) = self.rows.get(self.sel) else {
            return Ok(());
        };
        let id = row.id.clone();
        self.store.mark_opened(&id)?;
        if let Some(mail) = self.store.mail(&id)? {
            self.view = View::Pager {
                mail: Box::new(mail),
                scroll: 0,
            };
        }
        self.reload()
    }

    /// Moves the selection, loading more emails when it nears the end.
    fn move_to(&mut self, to: usize) -> Result<()> {
        self.sel = to;
        if to + 50 > self.rows.len() && (self.rows.len() as u32) < self.total {
            self.limit = self.limit.max((to as u32).saturating_add(PAGE));
            self.rows = self.store.list(&self.query, self.limit, 0)?;
        }
        self.sel = self.sel.min(self.rows.len().saturating_sub(1));
        Ok(())
    }

    fn step(&mut self, by: isize) -> Result<()> {
        let page = self.height;
        let go = |at: usize, len: usize| at.saturating_add_signed(by).min(len.saturating_sub(1));
        match &mut self.view {
            View::Index => {
                let to = self.sel.saturating_add_signed(by);
                return self.move_to(to);
            }
            View::Pager { scroll, .. } | View::Help { scroll } => {
                *scroll = scroll
                    .saturating_add_signed(by)
                    .min(self.lines.saturating_sub(page));
            }
            View::Subs { sel } => *sel = go(*sel, self.subs.len()),
            View::Outbox { items, sel } => *sel = go(*sel, items.len()),
            View::Settings { .. } => {
                let len = self.settings_list().len();
                if let View::Settings { sel } = &mut self.view {
                    *sel = go(*sel, len);
                }
            }
        }
        Ok(())
    }

    fn act(&mut self, action: Action) -> Result<()> {
        let page = self.height.saturating_sub(1).max(1) as isize;
        match action {
            Action::Next | Action::Prev => {
                if let View::Pager { mail, .. } = &self.view {
                    let here = self.rows.get(self.sel).is_some_and(|r| r.id == mail.row.id);
                    let to = match action {
                        Action::Prev if self.sel == 0 => {
                            self.say("This is the first email");
                            return Ok(());
                        }
                        Action::Prev => self.sel - 1,
                        _ => self.sel + here as usize,
                    };
                    if to >= self.total as usize {
                        self.say("This is the last email");
                        return Ok(());
                    }
                    self.move_to(to)?;
                    return self.open();
                }
                return self.step(if action == Action::Next { 1 } else { -1 });
            }
            Action::Down => return self.step(1),
            Action::Up => return self.step(-1),
            Action::PageDown => return self.step(page),
            Action::PageUp => return self.step(-page),
            Action::First => return self.step(-(1 << 40)),
            Action::Last => {
                let last = self.total as usize;
                return if matches!(self.view, View::Index) {
                    self.move_to(last.saturating_sub(1))
                } else {
                    self.step(1 << 40)
                };
            }
            Action::Open => return self.open_selected(),
            Action::Back => {
                if matches!(self.view, View::Index) {
                    self.quit = true;
                } else {
                    self.view = View::Index;
                    self.reload()?;
                }
            }
            Action::Clear => {
                if !self.tagged.is_empty() {
                    self.tagged.clear();
                } else {
                    return self.show(|q| {
                        *q = Query {
                            folder: q.folder.clone(),
                            oldest_first: q.oldest_first,
                            ..Query::default()
                        }
                    });
                }
            }
            Action::Tag => {
                if let Some(row) = self.rows.get(self.sel) {
                    if !self.tagged.remove(&row.id) {
                        self.tagged.insert(row.id.clone());
                    }
                    return self.step(1);
                }
            }
            Action::TagAll => {
                if self.tagged.is_empty() {
                    let all = self.store.list(&self.query, u32::MAX, 0)?;
                    self.tagged = all.into_iter().map(|r| r.id).collect();
                    self.say(format!("{} emails tagged", self.tagged.len()));
                } else {
                    self.tagged.clear();
                }
            }
            Action::Delete => return self.change(Change::Trash, true),
            Action::Archive => {
                let in_inbox = match &self.view {
                    View::Pager { mail, .. } => mail.labels.contains(INBOX),
                    _ => match self.targets().first() {
                        Some(id) => self.store.labels_of(id)?.contains(INBOX),
                        None => return Ok(()),
                    },
                };
                return self.change(
                    if in_inbox {
                        Change::Archive
                    } else {
                        Change::ToInbox
                    },
                    true,
                );
            }
            Action::ToggleRead | Action::Flag => {
                let ids = self.targets();
                let Some(first) = ids.first() else {
                    return Ok(());
                };
                let labels = self.store.labels_of(first)?;
                let change = match (
                    action,
                    labels.contains("UNREAD"),
                    labels.contains("STARRED"),
                ) {
                    (Action::Flag, _, true) => Change::Unflag,
                    (Action::Flag, _, false) => Change::Flag,
                    (_, true, _) => Change::Read,
                    (_, false, _) => Change::Unread,
                };
                return self.change(change, false);
            }
            Action::Undo => {
                let text = match self.store.undo()? {
                    Some(what) => format!("Undone: {what}"),
                    None => "Nothing to undo".into(),
                };
                self.say(text);
                self.reload()?;
                self.refresh_open_mail()?;
            }
            Action::Reply | Action::GroupReply | Action::Forward => {
                let id = match &self.view {
                    View::Pager { mail, .. } => Some(mail.row.id.clone()),
                    _ => self.rows.get(self.sel).map(|r| r.id.clone()),
                };
                let Some(mail) = id.map(|id| self.store.mail(&id)).transpose()?.flatten() else {
                    return Ok(());
                };
                let draft = match action {
                    Action::Forward => Draft::forward(&mail),
                    _ => Draft::reply(&mail, &self.status.email, action == Action::GroupReply),
                };
                return self.edit(draft, None);
            }
            Action::Compose => return self.edit(Draft::default(), None),
            Action::Search => {
                self.overlay = Some(Overlay::Prompt {
                    kind: Prompt::Search,
                    title: "Search (words, from:, to:, subject:, is:unread, is:flagged, has:attachment)".into(),
                    text: self.query.search.clone(),
                });
            }
            Action::Folder => {
                let sel = self
                    .folders
                    .iter()
                    .position(|f| f.id == self.query.folder)
                    .unwrap_or(0);
                let items = self
                    .folders
                    .iter()
                    .map(|f| {
                        let count = if f.unread > 0 {
                            format!("  {} unread", f.unread)
                        } else {
                            String::new()
                        };
                        (format!("{}{count}", f.name), Choice::Folder(f.id.clone()))
                    })
                    .collect();
                self.menu("Change folder", items, sel);
            }
            Action::Time => {
                let sel = TimeFilter::ALL
                    .iter()
                    .position(|t| *t == self.query.time)
                    .unwrap_or(0);
                let items = self
                    .times
                    .iter()
                    .map(|(t, n)| (format!("{}  {n}", t.label()), Choice::Time(*t)))
                    .collect();
                self.menu("Time filter", items, sel);
            }
            Action::Category => {
                let mut items = vec![("All categories".to_string(), Choice::Category(None))];
                items.extend(
                    self.categories
                        .iter()
                        .map(|(c, n)| (format!("{c}  {n}"), Choice::Category(Some(c.clone())))),
                );
                self.menu("Category", items, 0);
            }
            Action::Sort => {
                self.show(|q| q.oldest_first = !q.oldest_first)?;
                self.say(if self.query.oldest_first {
                    "Oldest first"
                } else {
                    "Newest first"
                });
            }
            Action::Attachments => {
                let Some(id) = self.targets().into_iter().next() else {
                    return Ok(());
                };
                let files = self.store.mail(&id)?.map(|m| m.files).unwrap_or_default();
                if files.is_empty() {
                    self.say("No attachments");
                    return Ok(());
                }
                let items = files
                    .iter()
                    .enumerate()
                    .map(|(i, f)| {
                        (
                            format!("{}  {}", f.name, crate::ui::size(f.size)),
                            Choice::SaveFile(id.clone(), i),
                        )
                    })
                    .collect();
                self.menu("Save an attachment to Downloads", items, 0);
            }
            Action::Links => {
                let View::Pager { mail, .. } = &self.view else {
                    return Ok(());
                };
                if mail.links.is_empty() {
                    self.say("No links in this email");
                    return Ok(());
                }
                let items = mail
                    .links
                    .iter()
                    .enumerate()
                    .map(|(i, l)| (format!("[{}] {l}", i + 1), Choice::OpenLink(l.clone())))
                    .collect();
                self.menu("Open a link", items, 0);
            }
            Action::OpenInGmail => {
                let ids = match &self.view {
                    View::Pager { .. } => self.targets(),
                    _ => self
                        .rows
                        .get(self.sel)
                        .map(|r| r.id.clone())
                        .into_iter()
                        .collect(),
                };
                if let Some(id) = ids.first() {
                    return self.choose(Choice::OpenLink(gmail_link(&self.status.email, id)));
                }
            }
            Action::Subscriptions => {
                self.view = View::Subs { sel: 0 };
                self.reload()?;
            }
            Action::Unsubscribe | Action::UnsubscribeDelete => return self.ask_unsubscribe(action),
            Action::Outbox => {
                self.view = View::Outbox {
                    items: vec![],
                    sel: 0,
                };
                self.reload()?;
                self.step(-1)?;
            }
            Action::Sidebar => self.sidebar = !self.sidebar,
            Action::Sync => {
                self.store.request_sync()?;
                self.say(if self.demo {
                    "The demo does not sync"
                } else {
                    "Checking Gmail"
                });
            }
            Action::Settings => self.view = View::Settings { sel: 0 },
            Action::Help => self.view = View::Help { scroll: 0 },
        }
        Ok(())
    }

    fn menu(&mut self, title: &str, items: Vec<(String, Choice)>, sel: usize) {
        self.overlay = Some(Overlay::Menu {
            title: title.into(),
            items,
            sel,
        });
    }

    fn open_selected(&mut self) -> Result<()> {
        match &self.view {
            View::Index => return self.open(),
            View::Subs { sel } => {
                if let Some(sender) = self.subs.get(*sel).map(|s| s.sender.clone()) {
                    return self.show(|q| {
                        *q = Query {
                            folder: mail_core::store::ALL_MAIL.into(),
                            search: format!("from:{sender}"),
                            ..Query::default()
                        }
                    });
                }
            }
            View::Outbox { items, sel } => {
                let Some(item) = items.get(*sel) else {
                    return Ok(());
                };
                let retry = match item.state.as_str() {
                    "uncertain" => "Send again (it may arrive twice)",
                    "failed" => "Try again",
                    _ => "Leave it",
                };
                let choice = if matches!(item.state.as_str(), "uncertain" | "failed") {
                    Choice::Retry(item.seq)
                } else {
                    Choice::Nothing
                };
                let items = vec![
                    (retry.to_string(), choice),
                    ("Remove from the outbox".into(), Choice::Discard(item.seq)),
                ];
                self.menu("Outbox", items, 0);
            }
            View::Settings { sel } => {
                let Some(setting) = self.settings_list().get(*sel).copied() else {
                    return Ok(());
                };
                let prompt = |kind, title: &str, text: &str| {
                    Some(Overlay::Prompt {
                        kind,
                        title: title.into(),
                        text: text.into(),
                    })
                };
                match setting {
                    Setting::ApproveErase => {
                        let n = self.status.erase_pending.unwrap_or(0);
                        self.overlay = Some(Overlay::Confirm {
                            text: format!(
                                "Erase the local copies of {n} emails that Gmail no longer has? This cannot be undone."
                            ),
                            yes: Choice::ApproveErase,
                        });
                    }
                    Setting::DisplayName => {
                        self.overlay = prompt(
                            Prompt::DisplayName,
                            "Your name on emails you send",
                            &self.settings.display_name,
                        );
                    }
                    Setting::Ai => {
                        self.settings.ai_enabled = !self.settings.ai_enabled;
                        self.dir.save_settings(&self.settings)?;
                    }
                    Setting::AiModel => {
                        self.overlay =
                            prompt(Prompt::AiModel, "Ollama model", &self.settings.ai_model)
                    }
                    Setting::Key(a) => {
                        let title = format!(
                            "Keys for \"{}\", separated by spaces. Empty restores the default.",
                            a.label()
                        );
                        self.overlay =
                            prompt(Prompt::Keys(a), &title, &self.keys.keys(a).join(" "));
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    // ---- unsubscribing ----

    fn ask_unsubscribe(&mut self, action: Action) -> Result<()> {
        let sender = match &self.view {
            View::Subs { sel } => self.subs.get(*sel).map(|s| s.sender.clone()),
            View::Pager { mail, .. } => Some(mail.row.from.addr.clone()),
            View::Index => self.rows.get(self.sel).map(|r| r.from.addr.clone()),
            _ => None,
        };
        let Some(sender) = sender else { return Ok(()) };
        let subs = self.store.subscriptions()?;
        let Some(sub) = subs.into_iter().find(|s| s.sender == sender) else {
            self.say("This sender's email has no unsubscribe details");
            return Ok(());
        };
        let delete = action == Action::UnsubscribeDelete;
        let n = sub.deletable();
        let kept = if sub.flagged > 0 {
            format!(" {} flagged emails stay.", sub.flagged)
        } else {
            String::new()
        };
        self.overlay = Some(match (delete, sub.unsubscribed && !sub.still_sending) {
            (true, true) => Overlay::Confirm {
                text: format!("Move all {n} emails from {sender} to trash?{kept}"),
                yes: Choice::DeleteAll(sender),
            },
            (true, false) => Overlay::Confirm {
                text: format!("Unsubscribe from {sender} and move all {n} emails to trash?{kept}"),
                yes: Choice::Unsubscribe { sender, delete },
            },
            (false, done) => Overlay::Confirm {
                text: if done {
                    format!("You already unsubscribed from {sender}. Do it again?")
                } else {
                    format!("Unsubscribe from {sender}?")
                },
                yes: Choice::Unsubscribe { sender, delete },
            },
        });
        Ok(())
    }

    /// Runs in the background, because the sender's server may be slow.
    fn unsubscribe(&mut self, sender: String, delete: bool) {
        if self.demo {
            let text = match self.store.record_unsubscribe(&sender, "demo", "") {
                Ok(()) if delete => self
                    .store
                    .delete_all_from(&sender)
                    .map(|t| t.unwrap_or_default()),
                other => other.map(|_| "The demo only pretends to unsubscribe".into()),
            };
            self.say(text.unwrap_or_else(|e| e.to_string()));
            self.reload().ok();
            return;
        }
        self.busy = true;
        self.say(format!("Unsubscribing from {sender}"));
        let (dir, tell) = (self.dir.clone(), self.results.0.clone());
        std::thread::spawn(move || {
            let work = || -> Result<String> {
                let mut store = Store::open(&dir)?;
                let runtime = ratatui_runtime()?;
                let mut text = match runtime.block_on(unsub::unsubscribe(&mut store, &sender))? {
                    Outcome::Done(text) => text,
                    Outcome::OpenPage(url) => {
                        open_in_browser(&url)?;
                        "Finish on the page that opened in your browser".into()
                    }
                };
                if delete && let Some(done) = store.delete_all_from(&sender)? {
                    text = format!("{text}. {done}");
                }
                Ok(text)
            };
            let text =
                work().unwrap_or_else(|e| format!("Not unsubscribed, nothing deleted: {e:#}"));
            tell.send(text).ok();
        });
    }

    // ---- writing ----

    /// Opens `$EDITOR` on the draft, then asks what to do with it.
    fn edit(&mut self, mut draft: Draft, text: Option<String>) -> Result<()> {
        let file = tempfile::Builder::new()
            .prefix("mail-")
            .suffix(".txt")
            .tempfile()?;
        std::fs::write(file.path(), text.unwrap_or_else(|| draft.to_text()))?;
        let editor = ["VISUAL", "EDITOR"]
            .iter()
            .filter_map(|v| std::env::var(v).ok())
            .find(|v| !v.trim().is_empty())
            .unwrap_or_else(|| "nano".into());
        ratatui::restore();
        // Through the shell, so EDITOR can contain options.
        let status = Command::new("sh")
            .arg("-c")
            .arg(format!("{editor} \"$1\""))
            .arg("sh")
            .arg(file.path())
            .status();
        ratatui::init();
        self.redraw_all = true;
        let status = status.context("cannot start the editor")?;
        if !status.success() {
            self.say(format!(
                "The editor \"{editor}\" did not finish normally, so nothing was sent"
            ));
            return Ok(());
        }
        let text = std::fs::read_to_string(file.path())?;
        if let Err(e) = draft.update_from_text(&text) {
            let items = vec![
                (
                    "Edit again".to_string(),
                    Choice::Reedit(Box::new(draft), text),
                ),
                ("Throw away".into(), Choice::Nothing),
            ];
            self.menu(&format!("{e:#}"), items, 0);
            return Ok(());
        }
        let to = if draft.to.is_empty() {
            "nobody yet".to_string()
        } else {
            draft.to.clone()
        };
        self.ask_draft(format!("To {to}: {}", draft.subject), Box::new(draft));
        Ok(())
    }

    fn ask_draft(&mut self, title: String, draft: Box<Draft>) {
        let items = vec![
            ("Send".to_string(), Choice::Send(draft.clone())),
            ("Edit again".into(), Choice::Edit(draft)),
            ("Throw away".into(), Choice::Nothing),
        ];
        self.menu(&title, items, 0);
    }

    #[cfg(test)]
    fn press(&mut self, names: &str) {
        for name in names.split(' ') {
            let code = match name {
                "enter" => KeyCode::Enter,
                "esc" => KeyCode::Esc,
                "space" => KeyCode::Char(' '),
                n => KeyCode::Char(n.chars().next().unwrap()),
            };
            self.key(KeyEvent::new(code, KeyModifiers::NONE)).unwrap();
        }
    }

    pub fn home_path(&self) -> String {
        self.home.root().display().to_string()
    }
}

fn ratatui_runtime() -> Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?)
}

fn key_name(key: KeyEvent) -> Option<String> {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    Some(match key.code {
        KeyCode::Char(' ') => "space".into(),
        KeyCode::Char(c) if ctrl => format!("ctrl-{}", c.to_ascii_lowercase()),
        KeyCode::Char(c) => c.to_string(),
        KeyCode::Enter => "enter".into(),
        KeyCode::Esc => "esc".into(),
        KeyCode::Tab => "tab".into(),
        KeyCode::Backspace => "backspace".into(),
        KeyCode::Delete => "delete".into(),
        KeyCode::Up => "up".into(),
        KeyCode::Down => "down".into(),
        KeyCode::Left => "left".into(),
        KeyCode::Right => "right".into(),
        KeyCode::Home => "home".into(),
        KeyCode::End => "end".into(),
        KeyCode::PageUp => "pageup".into(),
        KeyCode::PageDown => "pagedown".into(),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    fn demo() -> (App, tempfile::TempDir) {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::at(tmp.path()).unwrap();
        let dir = home.add_person("demo").unwrap();
        mail_core::demo::fill(&dir).unwrap();
        (App::new(home, dir, true).unwrap(), tmp)
    }

    fn screen(app: &mut App, w: u16, h: u16) -> String {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        t.draw(|f| crate::ui::draw(f, app)).unwrap();
        t.backend().to_string()
    }

    #[test]
    fn read_delete_undo() {
        let (mut app, _tmp) = demo();
        let total = app.total;
        assert!(screen(&mut app, 120, 40).contains("Lumen Bank"));
        app.press("enter");
        assert!(screen(&mut app, 120, 40).contains("Check recent activity [1]"));
        assert!(!app.rows[0].unread);
        // Deleting from the open email moves on to the next one.
        app.press("d");
        assert!(
            matches!(&app.view, View::Pager { mail, .. } if mail.row.subject.contains("ENG-412"))
        );
        app.press("q");
        assert_eq!(app.total, total - 1);
        app.press("u");
        assert_eq!(app.total, total);
        app.press("t t d");
        assert_eq!(app.total, total - 2);
        app.press("u");
        assert_eq!(app.total, total);
    }

    #[test]
    fn filters_and_search() {
        let (mut app, _tmp) = demo();
        app.press("/ i n v o i c e enter");
        assert_eq!(app.total, 1);
        app.press("esc c j j j j enter");
        assert_eq!(app.query.folder, "ALL");
        app.press("/ i s : u n r e a d enter j enter j");
        // The opened email left this list, and `j` still went to the one after it.
        assert!(
            matches!(&app.view, View::Pager { mail, .. } if mail.row.subject.starts_with("Invoice"))
        );
    }

    #[test]
    fn subscriptions_keep_receipts() {
        let (mut app, _tmp) = demo();
        app.press("S j");
        assert_eq!(app.subs[1].sender, "offers@dailydeals.example");
        assert!(screen(&mut app, 120, 40).contains("Daily Deals"));
        app.press("D y");
        app.press("q c j j j j enter / f r o m : d a i l y enter");
        assert_eq!(app.rows.len(), 1);
        assert!(app.rows[0].subject.contains("shipped"));
    }

    #[test]
    fn keys_can_be_changed() {
        let (mut app, _tmp) = demo();
        app.prompted(Prompt::Keys(Action::Delete), "x".into())
            .unwrap();
        let total = app.total;
        app.press("d");
        assert_eq!(app.total, total);
        app.press("x");
        assert_eq!(app.total, total - 1);
        assert!(
            app.prompted(Prompt::Keys(Action::Delete), "j".into())
                .is_err()
        );
        assert_eq!(app.dir.settings().unwrap().keys["delete"], ["x"]);
    }

    #[test]
    fn every_screen_fits_any_size() {
        let (mut app, _tmp) = demo();
        for keys in [
            "b", "enter", "q", "S", "q", ",", "q", "?", "space", "q", "E", "q", "c", "esc", "w",
            "esc", "/", "esc", "*", "S", "D", "n",
        ] {
            app.press(keys);
            for (w, h) in [(120, 40), (80, 24), (30, 8), (5, 3), (1, 1)] {
                screen(&mut app, w, h);
            }
        }
    }
}
