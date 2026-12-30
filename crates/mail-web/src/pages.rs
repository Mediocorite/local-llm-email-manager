//! The HTML pages. Templates are in `templates/`; everything they print is escaped.

use askama::Template;
use mail_core::{
    APP_NAME, Mail, Query, Row, Settings,
    compose::{Draft, OutboxItem},
    keys::{Action, INDEX, KeyMap, PAGER, SUBS},
    store::{Folder, Status},
    unsub::Subscription,
    when::{self, TimeFilter},
};

/// What every page shows around its content.
pub struct Shell {
    pub title: String,
    pub email: String,
    pub query: Query,
    pub folders: Vec<Folder>,
    pub times: Vec<(TimeFilter, u32)>,
    pub categories: Vec<(String, u32)>,
    pub show_categories: bool,
    pub subscriptions: usize,
    pub status: Status,
    pub note: String,
    pub can_undo: bool,
    pub demo: bool,
    pub version: String,
    /// Keys for this page, as JSON for the script.
    pub keys: String,
    pub map: KeyMap,
    pub page: &'static str,
}

impl Shell {
    pub fn app(&self) -> &'static str {
        APP_NAME
    }

    /// Address of a list like the current one with some parts changed.
    fn link(&self, change: impl FnOnce(&mut Query)) -> String {
        let mut q = self.query.clone();
        change(&mut q);
        list_url(&q, 0)
    }
    pub fn folder_link(&self, id: &str) -> String {
        self.link(|q| (q.folder, q.search) = (id.into(), String::new()))
    }
    pub fn time_link(&self, time: &TimeFilter) -> String {
        self.link(|q| q.time = *time)
    }
    pub fn category_link(&self, name: &str) -> String {
        self.link(|q| q.category = (!name.is_empty()).then(|| name.into()))
    }
    pub fn sort_link(&self) -> String {
        self.link(|q| q.oldest_first = !q.oldest_first)
    }
    pub fn list_link(&self) -> String {
        self.link(|_| ())
    }
    pub fn folder_name(&self) -> &str {
        self.folders
            .iter()
            .find(|f| f.id == self.query.folder)
            .map_or("Mail", |f| f.name.as_str())
    }
    pub fn category(&self) -> &str {
        self.query.category.as_deref().unwrap_or("")
    }
    pub fn problems(&self) -> bool {
        self.status.outbox_problems > 0
    }
    pub fn state(&self) -> (&'static str, String) {
        let s = &self.status;
        if self.demo {
            ("warn", "Demo with invented email".into())
        } else if s.sign_in_needed {
            (
                "bad",
                "Signed out of Google. On the laptop, run mail-tui signin".into(),
            )
        } else if !s.error.is_empty() {
            ("bad", s.error.clone())
        } else if s.waiting > 0 {
            (
                "warn",
                format!(
                    "Downloading: {} left, about {} min",
                    s.waiting,
                    s.waiting.div_ceil(90)
                ),
            )
        } else if !s.listed {
            ("warn", "Starting the first sync".into())
        } else {
            (
                "good",
                format!("Synced {}", s.last_sync.map_or("never".into(), when::short)),
            )
        }
    }
    pub fn hint(&self, name: &str) -> &str {
        Action::from_name(name).map_or("", |a| self.map.hint(a))
    }
}

pub fn keys_json(map: &KeyMap, page: &str) -> String {
    let context = match page {
        "list" => INDEX,
        "mail" => PAGER,
        _ => SUBS,
    };
    let keys: std::collections::BTreeMap<&str, &str> = Action::ALL
        .iter()
        .filter(|a| a.contexts() & context != 0)
        .flat_map(|a| map.keys(*a).iter().map(|k| (k.as_str(), a.name())))
        .collect();
    serde_json::to_string(&keys).unwrap_or_default()
}

pub fn list_url(q: &Query, page: u32) -> String {
    let d = Query::default();
    let mut s = url::form_urlencoded::Serializer::new(String::new());
    if q.folder != d.folder {
        s.append_pair("folder", &q.folder);
    }
    if q.time != d.time {
        s.append_pair("time", q.time.name());
    }
    if let Some(c) = &q.category {
        s.append_pair("category", c);
    }
    if !q.search.is_empty() {
        s.append_pair("q", &q.search);
    }
    if q.oldest_first {
        s.append_pair("sort", "oldest");
    }
    if page > 0 {
        s.append_pair("page", &page.to_string());
    }
    let query = s.finish();
    if query.is_empty() {
        "/".into()
    } else {
        format!("/?{query}")
    }
}

#[derive(Template)]
#[template(path = "list.html")]
pub struct List {
    pub shell: Shell,
    pub rows: Vec<Row>,
    pub total: u32,
    pub first: u32,
    pub here: String,
    pub newer: Option<String>,
    pub older: Option<String>,
}

impl List {
    pub fn who<'a>(&self, r: &'a Row) -> &'a str {
        if matches!(self.shell.query.folder.as_str(), "SENT" | "DRAFT") {
            &r.recipients
        } else {
            r.from.short()
        }
    }
    pub fn time(&self, r: &Row) -> String {
        when::short(r.date)
    }
    pub fn initials(&self, r: &Row) -> String {
        let who = self.who(r);
        let mut words = who
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty());
        let first = words.next().and_then(|w| w.chars().next());
        let second = words.next().and_then(|w| w.chars().next());
        first
            .into_iter()
            .chain(second)
            .flat_map(char::to_uppercase)
            .collect()
    }
    /// One of six avatar colours, always the same for one sender.
    pub fn color(&self, r: &Row) -> u32 {
        r.from
            .addr
            .bytes()
            .fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(b.into()))
            % 6
    }
    pub fn mail_link(&self, r: &Row) -> String {
        format!("/m/{}{}", r.id, &self.shell.list_link()[1..])
    }
    pub fn in_trash(&self) -> bool {
        matches!(self.shell.query.folder.as_str(), "TRASH" | "SPAM")
    }
    pub fn last(&self) -> u32 {
        self.first + self.rows.len() as u32
    }
}

/// A piece of body text: plain, or a numbered link.
pub enum Piece<'a> {
    Text(&'a str),
    Link(&'a str, &'a str),
}

#[derive(Template)]
#[template(path = "mail.html")]
pub struct Read {
    pub shell: Shell,
    pub mail: Mail,
    pub gmail: String,
    pub prev: Option<String>,
    pub next: Option<String>,
    pub back: String,
    pub here: String,
}

impl Read {
    pub fn date(&self) -> String {
        when::long(self.mail.row.date)
    }
    pub fn join(&self, list: &[mail_core::parse::Addr]) -> String {
        mail_core::parse::join(list)
    }
    pub fn size(&self, bytes: &u64) -> String {
        if *bytes < 1_048_576 {
            format!("{} KB", bytes.div_ceil(1024))
        } else {
            format!("{:.1} MB", *bytes as f64 / 1_048_576.0)
        }
    }
    pub fn in_inbox(&self) -> bool {
        self.mail.labels.contains("INBOX")
    }
    pub fn pieces(&self) -> Vec<Piece<'_>> {
        pieces(&self.mail.body, &self.mail.links)
    }
}

/// Splits text at `[n]` markers that match one of the email's links.
pub fn pieces<'a>(body: &'a str, links: &'a [String]) -> Vec<Piece<'a>> {
    let mut out = vec![];
    let mut from = 0;
    let mut at = 0;
    while let Some(i) = body[at..].find('[') {
        let open = at + i;
        at = open + 1;
        let Some(len) = body[at..].find(']').filter(|l| (1..=12).contains(l)) else {
            continue;
        };
        let label = &body[at..at + len];
        let number = label.strip_prefix("link ").unwrap_or(label);
        let Some(link) = number
            .parse::<usize>()
            .ok()
            .and_then(|n| links.get(n.wrapping_sub(1)))
        else {
            continue;
        };
        out.push(Piece::Text(&body[from..open]));
        out.push(Piece::Link(link, &body[open..at + len + 1]));
        at += len + 1;
        from = at;
    }
    out.push(Piece::Text(&body[from..]));
    out
}

#[derive(Template)]
#[template(path = "compose.html")]
pub struct Compose {
    pub shell: Shell,
    pub draft: Draft,
    pub error: String,
    /// Makes sure tapping Send twice sends once.
    pub once: String,
    pub files: Vec<String>,
}

#[derive(Template)]
#[template(path = "subs.html")]
pub struct Subs {
    pub shell: Shell,
    pub subs: Vec<Subscription>,
}

impl Subs {
    pub fn time(&self, s: &Subscription) -> String {
        when::short(s.latest)
    }
    pub fn mails_link(&self, s: &Subscription) -> String {
        list_url(
            &Query {
                folder: "ALL".into(),
                search: format!("from:{}", s.sender),
                ..Default::default()
            },
            0,
        )
    }
}

/// A question, or a result with one link.
#[derive(Template)]
#[template(path = "confirm.html")]
pub struct Confirm {
    pub shell: Shell,
    pub heading: String,
    pub text: String,
    pub action: &'static str,
    pub fields: Vec<(&'static str, String)>,
    pub button: String,
    pub link: Option<String>,
    pub back: &'static str,
}

#[derive(Template)]
#[template(path = "outbox.html")]
pub struct Outbox {
    pub shell: Shell,
    pub items: Vec<OutboxItem>,
}

impl Outbox {
    pub fn describe(&self, item: &OutboxItem) -> &'static str {
        match item.state.as_str() {
            "uncertain" => "May have been sent. Check Sent in Gmail before sending again.",
            "failed" => "Not sent.",
            "sending" => "Sending.",
            _ => "Waiting to send.",
        }
    }
    pub fn stuck(&self, item: &OutboxItem) -> bool {
        matches!(item.state.as_str(), "uncertain" | "failed")
    }
}

#[derive(Template)]
#[template(path = "settings.html")]
pub struct SettingsPage {
    pub shell: Shell,
    pub settings: Settings,
    pub ai_error: String,
    pub errors: Vec<String>,
}

impl SettingsPage {
    pub fn actions(&self) -> &'static [Action] {
        Action::ALL
    }
    pub fn keys(&self, a: &Action) -> String {
        self.shell.map.keys(*a).join(" ")
    }
}

#[derive(Template)]
#[template(path = "help.html")]
pub struct Help {
    pub shell: Shell,
}

impl Help {
    pub fn actions(&self) -> &'static [Action] {
        Action::ALL
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbered_links() {
        let links = vec!["https://a.example/".to_string()];
        let show = |body| {
            pieces(body, &links)
                .iter()
                .map(|p| match p {
                    Piece::Text(t) => t.to_string(),
                    Piece::Link(url, label) => format!("<{label}={url}>"),
                })
                .collect::<String>()
        };
        assert_eq!(
            show("see [1] or [link 1], not [2] [é [0] ["),
            "see <[1]=https://a.example/> or <[link 1]=https://a.example/>, not [2] [é [0] ["
        );
    }
}
