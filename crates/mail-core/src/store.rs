//! The local database. Everything the screens show comes from here.

use crate::{
    home::PersonDir,
    parse::{self, Addr, AttachmentInfo, Parsed},
    when::TimeFilter,
};
use anyhow::{Context, Result};
use rusqlite::{
    Connection, OptionalExtension, Transaction, params, params_from_iter, types::Value,
};
use std::{collections::BTreeSet, time::Duration};

pub const INBOX: &str = "INBOX";
pub const TRASH: &str = "TRASH";
pub const SPAM: &str = "SPAM";
pub const UNREAD: &str = "UNREAD";
pub const STARRED: &str = "STARRED";
/// Not a Gmail label: everything except spam and trash.
pub const ALL_MAIL: &str = "ALL";

const SCHEMA: &str = "
CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE messages(
    n INTEGER PRIMARY KEY,
    id TEXT NOT NULL UNIQUE,
    thread_id TEXT NOT NULL,
    message_id TEXT NOT NULL,
    from_name TEXT NOT NULL,
    from_addr TEXT NOT NULL,
    recipients TEXT NOT NULL,
    subject TEXT NOT NULL,
    date INTEGER NOT NULL,
    unread INTEGER NOT NULL DEFAULT 0,
    flagged INTEGER NOT NULL DEFAULT 0,
    hidden INTEGER NOT NULL DEFAULT 0,
    attachments INTEGER NOT NULL DEFAULT 0,
    unsub TEXT,
    one_click INTEGER NOT NULL DEFAULT 0,
    category TEXT
);
CREATE INDEX messages_date ON messages(hidden, date);
CREATE INDEX messages_sender ON messages(from_addr) WHERE unsub IS NOT NULL;
CREATE INDEX messages_mid ON messages(message_id);
CREATE TABLE bodies(n INTEGER PRIMARY KEY, body TEXT NOT NULL, links TEXT NOT NULL, details TEXT NOT NULL);
CREATE TABLE message_labels(label TEXT NOT NULL, n INTEGER NOT NULL, PRIMARY KEY(label, n)) WITHOUT ROWID;
CREATE INDEX labels_by_message ON message_labels(n);
CREATE TABLE labels(id TEXT PRIMARY KEY, name TEXT NOT NULL, kind TEXT NOT NULL) WITHOUT ROWID;
CREATE VIRTUAL TABLE search USING fts5(subject, sender, recipients, body, content='', contentless_delete=1);
-- Emails known to exist in Gmail but not downloaded yet. Lowest rank first.
CREATE TABLE wanted(id TEXT PRIMARY KEY, rank INTEGER NOT NULL) WITHOUT ROWID;
CREATE INDEX wanted_rank ON wanted(rank);
-- Label changes waiting to be sent to Gmail.
CREATE TABLE ops(seq INTEGER PRIMARY KEY AUTOINCREMENT, ids TEXT NOT NULL, add_labels TEXT NOT NULL, remove_labels TEXT NOT NULL);
CREATE TABLE undo(seq INTEGER PRIMARY KEY AUTOINCREMENT, label TEXT NOT NULL, groups TEXT NOT NULL);
CREATE TABLE outbox(
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    state TEXT NOT NULL,
    recipients TEXT NOT NULL,
    subject TEXT NOT NULL,
    message_id TEXT NOT NULL,
    thread_id TEXT,
    raw BLOB NOT NULL,
    created INTEGER NOT NULL,
    not_before INTEGER NOT NULL DEFAULT 0,
    error TEXT NOT NULL DEFAULT ''
);
CREATE TABLE unsubscribed(sender TEXT PRIMARY KEY, at INTEGER NOT NULL, method TEXT NOT NULL, target TEXT NOT NULL) WITHOUT ROWID;
";

pub struct Store {
    pub dir: PersonDir,
    pub(crate) db: Connection,
}

/// One line in an email list.
#[derive(Clone, Debug)]
pub struct Row {
    pub id: String,
    pub from: Addr,
    pub recipients: String,
    pub subject: String,
    pub date: i64,
    pub unread: bool,
    pub flagged: bool,
    pub attachments: u32,
    pub unsubscribable: bool,
    pub category: Option<String>,
}

/// Everything needed to show or answer one email.
#[derive(Clone, Debug)]
pub struct Mail {
    pub row: Row,
    pub thread_id: String,
    pub message_id: String,
    pub body: String,
    pub links: Vec<String>,
    pub to: Vec<Addr>,
    pub cc: Vec<Addr>,
    pub reply_to: Vec<Addr>,
    pub references: Vec<String>,
    pub files: Vec<AttachmentInfo>,
    pub labels: BTreeSet<String>,
}

#[derive(serde::Serialize, serde::Deserialize, Default)]
struct Details {
    to: Vec<Addr>,
    cc: Vec<Addr>,
    reply_to: Vec<Addr>,
    references: Vec<String>,
    files: Vec<AttachmentInfo>,
}

#[derive(Clone, Debug)]
pub struct Query {
    pub folder: String,
    pub time: TimeFilter,
    pub category: Option<String>,
    pub search: String,
    pub oldest_first: bool,
}

impl Default for Query {
    fn default() -> Self {
        Self {
            folder: INBOX.into(),
            time: TimeFilter::Any,
            category: None,
            search: String::new(),
            oldest_first: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Folder {
    pub id: String,
    pub name: String,
    pub unread: u32,
}

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub email: String,
    pub last_sync: Option<i64>,
    pub listed: bool,
    pub stored: u32,
    pub waiting: u32,
    pub pending_changes: u32,
    pub outbox_problems: u32,
    pub sending: u32,
    pub error: String,
    pub sign_in_needed: bool,
    /// A full comparison wants to erase this many local emails and needs approval.
    pub erase_pending: Option<u32>,
}

impl Store {
    pub fn open(dir: &PersonDir) -> Result<Self> {
        let mut db = Connection::open(dir.db_file())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir.db_file(), std::fs::Permissions::from_mode(0o600)).ok();
        }
        db.busy_timeout(Duration::from_secs(10))?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "NORMAL")?;
        db.pragma_update(None, "cache_size", -16_000)?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
        match version {
            0 => {
                tx.execute_batch(SCHEMA)?;
                tx.pragma_update(None, "user_version", 1)?;
            }
            1 => {}
            v => anyhow::bail!("this mailbox was made by a newer version of the app (format {v})"),
        }
        tx.commit()?;
        Ok(Self {
            dir: dir.clone(),
            db,
        })
    }

    pub fn meta(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .db
            .prepare_cached("SELECT value FROM meta WHERE key = ?")?
            .query_row([key], |r| r.get(0))
            .optional()?)
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.db
            .prepare_cached("INSERT INTO meta VALUES(?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value WHERE value <> excluded.value")?
            .execute([key, value])?;
        Ok(())
    }

    pub fn clear_meta(&self, key: &str) -> Result<()> {
        self.db.execute("DELETE FROM meta WHERE key = ?", [key])?;
        Ok(())
    }

    /// Changes whenever another connection writes, so screens know when to refresh.
    pub fn change_counter(&self) -> Result<i64> {
        Ok(self
            .db
            .pragma_query_value(None, "data_version", |r| r.get(0))?)
    }

    pub fn count(&self, sql: &str) -> Result<u32> {
        Ok(self.db.query_row(sql, [], |r| r.get(0))?)
    }

    // ---- writing emails ----

    /// Saves or replaces one downloaded email. The raw file must already be on disk.
    pub fn save_mail(
        &mut self,
        id: &str,
        thread_id: &str,
        date: i64,
        labels: &[String],
        p: &Parsed,
    ) -> Result<()> {
        let tx = self.db.transaction()?;
        let old: Option<i64> = tx
            .query_row("SELECT n FROM messages WHERE id = ?", [id], |r| r.get(0))
            .optional()?;
        let recipients = parse::join(&p.to.iter().chain(&p.cc).cloned().collect::<Vec<_>>());
        let addr = p.from.addr.to_lowercase();
        tx.execute(
            "INSERT INTO messages(n, id, thread_id, message_id, from_name, from_addr, recipients, subject, date, attachments, unsub, one_click)
             VALUES(NULL, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(id) DO UPDATE SET thread_id=excluded.thread_id, message_id=excluded.message_id,
               from_name=excluded.from_name, from_addr=excluded.from_addr, recipients=excluded.recipients,
               subject=excluded.subject, date=excluded.date, attachments=excluded.attachments,
               unsub=excluded.unsub, one_click=excluded.one_click",
            params![
                id, thread_id, p.message_id, p.from.name, addr, recipients, p.subject, date,
                p.attachments.len() as u32, p.list_unsubscribe, p.one_click
            ],
        )?;
        let n = old.unwrap_or_else(|| tx.last_insert_rowid());
        let details = Details {
            to: p.to.clone(),
            cc: p.cc.clone(),
            reply_to: p.reply_to.clone(),
            references: p.references.clone(),
            files: p.attachments.clone(),
        };
        tx.execute(
            "INSERT OR REPLACE INTO bodies VALUES(?, ?, ?, ?)",
            params![
                n,
                p.body,
                serde_json::to_string(&p.links)?,
                serde_json::to_string(&details)?
            ],
        )?;
        tx.execute("DELETE FROM search WHERE rowid = ?", [n])?;
        tx.execute(
            "INSERT INTO search(rowid, subject, sender, recipients, body) VALUES(?, ?, ?, ?, ?)",
            params![
                n,
                p.subject,
                format!("{} {addr}", p.from.name),
                recipients,
                p.body
            ],
        )?;
        write_labels(&tx, n, labels.iter().map(String::as_str))?;
        reapply_pending(&tx, &[(n, id.to_string())])?;
        tx.execute("DELETE FROM wanted WHERE id = ?", [id])?;
        // A send that broke partway did arrive if its email turns up here.
        if labels.iter().any(|l| l == "SENT") && !p.message_id.is_empty() {
            tx.execute(
                "DELETE FROM outbox WHERE state = 'uncertain' AND message_id = ?",
                [&p.message_id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Erases local copies. Only call this for mail Gmail says is gone.
    pub(crate) fn erase(&mut self, ids: &[String]) -> Result<u32> {
        let mut erased = 0;
        for chunk in ids.chunks(500) {
            let tx = self.db.transaction()?;
            for id in chunk {
                let n: Option<i64> = tx
                    .prepare_cached("SELECT n FROM messages WHERE id = ?")?
                    .query_row([id], |r| r.get(0))
                    .optional()?;
                tx.execute("DELETE FROM wanted WHERE id = ?", [id])?;
                let Some(n) = n else { continue };
                for sql in [
                    "DELETE FROM messages WHERE n = ?",
                    "DELETE FROM bodies WHERE n = ?",
                    "DELETE FROM message_labels WHERE n = ?",
                    "DELETE FROM search WHERE rowid = ?",
                ] {
                    tx.prepare_cached(sql)?.execute([n])?;
                }
                erased += 1;
            }
            tx.commit()?;
            for id in chunk {
                if let Ok(path) = self.dir.raw_file(id) {
                    std::fs::remove_file(path).ok();
                }
            }
        }
        Ok(erased)
    }

    pub fn labels_of(&self, id: &str) -> Result<BTreeSet<String>> {
        Ok(self
            .db
            .prepare_cached("SELECT label FROM message_labels JOIN messages USING(n) WHERE id = ?")?
            .query_map([id], |r| r.get(0))?
            .collect::<Result<_, _>>()?)
    }

    pub fn has(&self, id: &str) -> Result<bool> {
        Ok(self
            .db
            .prepare_cached("SELECT 1 FROM messages WHERE id = ?")?
            .exists([id])?)
    }

    // ---- reading ----

    fn filter(&self, q: &Query) -> (String, Vec<Value>) {
        let mut sql = String::from(" FROM messages m");
        let mut args: Vec<Value> = vec![];
        let mut wheres: Vec<String> = vec![];
        let search = SearchTerms::parse(&q.search);
        if !search.fts.is_empty() {
            sql.push_str(" JOIN search ON search.rowid = m.n");
            wheres.push("search MATCH ?".into());
            args.push(search.fts.into());
        }
        if q.folder != ALL_MAIL {
            sql.push_str(" JOIN message_labels l ON l.n = m.n");
            wheres.push("l.label = ?".into());
            args.push(q.folder.clone().into());
        }
        // Trash and spam only show up in their own folders.
        if q.folder != TRASH && q.folder != SPAM {
            wheres.push("m.hidden = 0".into());
        }
        if let Some((from, to)) = q.time.range(chrono::Local::now()) {
            wheres.push("m.date >= ? AND m.date < ?".into());
            args.extend([from.into(), to.into()]);
        }
        if let Some(category) = &q.category {
            wheres.push("m.category = ?".into());
            args.push(category.clone().into());
        }
        wheres.extend(search.flags.iter().map(|f| f.to_string()));
        if !wheres.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&wheres.join(" AND "));
        }
        (sql, args)
    }

    pub fn list(&self, q: &Query, limit: u32, offset: u32) -> Result<Vec<Row>> {
        let (from, args) = self.filter(q);
        let order = if q.oldest_first { "ASC" } else { "DESC" };
        let sql = format!(
            "SELECT {ROW}{from} ORDER BY m.date {order}, m.n {order} LIMIT {limit} OFFSET {offset}"
        );
        let mut st = self.db.prepare_cached(&sql)?;
        Ok(st
            .query_map(params_from_iter(args), read_row)?
            .collect::<Result<_, _>>()?)
    }

    pub fn total(&self, q: &Query) -> Result<u32> {
        let (from, args) = self.filter(q);
        Ok(self
            .db
            .prepare_cached(&format!("SELECT count(*){from}"))?
            .query_row(params_from_iter(args), |r| r.get(0))?)
    }

    /// Emails per category within the current folder and time range.
    pub fn category_counts(&self, q: &Query) -> Result<Vec<(String, u32)>> {
        let q = Query {
            category: None,
            ..q.clone()
        };
        let (from, args) = self.filter(&q);
        let mut st = self.db.prepare_cached(&format!(
            "SELECT coalesce(m.category, ''), count(*){from} GROUP BY 1"
        ))?;
        let found: Vec<(String, u32)> = st
            .query_map(params_from_iter(args), |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        Ok(crate::ai::CATEGORIES
            .iter()
            .map(|c| {
                let n = found
                    .iter()
                    .find(|(name, _)| name == c)
                    .map_or(0, |(_, n)| *n);
                (c.to_string(), n)
            })
            .collect())
    }

    /// Emails older or newer than the one shown, in the same list.
    pub fn neighbours(&self, q: &Query, id: &str) -> Result<(Option<String>, Option<String>)> {
        let at: Option<(i64, i64)> = self
            .db
            .query_row("SELECT date, n FROM messages WHERE id = ?", [id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?;
        let Some((date, n)) = at else {
            return Ok((None, None));
        };
        let (from, args) = self.filter(q);
        let joiner = if from.contains(" WHERE ") {
            "AND"
        } else {
            "WHERE"
        };
        let find = |cmp: &str, order: &str| -> Result<Option<String>> {
            let mut args = args.clone();
            args.extend([date.into(), n.into()]);
            let sql = format!(
                "SELECT m.id{from} {joiner} (m.date, m.n) {cmp} (?, ?) ORDER BY m.date {order}, m.n {order} LIMIT 1"
            );
            Ok(self
                .db
                .prepare_cached(&sql)?
                .query_row(params_from_iter(args), |r| r.get(0))
                .optional()?)
        };
        let newer = find(">", "ASC")?;
        let older = find("<", "DESC")?;
        Ok(if q.oldest_first {
            (older, newer)
        } else {
            (newer, older)
        })
    }

    pub fn mail(&self, id: &str) -> Result<Option<Mail>> {
        let row = self
            .db
            .prepare_cached(&format!(
                "SELECT {ROW}, m.thread_id, m.message_id, b.body, b.links, b.details
                 FROM messages m JOIN bodies b USING(n) WHERE m.id = ?"
            ))?
            .query_row([id], |r| {
                Ok((
                    read_row(r)?,
                    r.get::<_, String>(ROW_COLUMNS)?,
                    r.get::<_, String>(ROW_COLUMNS + 1)?,
                    r.get::<_, String>(ROW_COLUMNS + 2)?,
                    r.get::<_, String>(ROW_COLUMNS + 3)?,
                    r.get::<_, String>(ROW_COLUMNS + 4)?,
                ))
            })
            .optional()?;
        let Some((row, thread_id, message_id, body, links, details)) = row else {
            return Ok(None);
        };
        let d: Details = serde_json::from_str(&details)?;
        Ok(Some(Mail {
            row,
            thread_id,
            message_id,
            body,
            links: serde_json::from_str(&links)?,
            to: d.to,
            cc: d.cc,
            reply_to: d.reply_to,
            references: d.references,
            files: d.files,
            labels: self.labels_of(id)?,
        }))
    }

    /// Built-in folders first, then the user's own labels by name.
    pub fn folders(&self) -> Result<Vec<Folder>> {
        let mut unread: std::collections::HashMap<String, u32> = self
            .db
            .prepare_cached(
                "SELECT l.label, count(*) FROM messages m JOIN message_labels l USING(n)
                 WHERE m.unread = 1 AND (m.hidden = 0 OR l.label = 'SPAM') GROUP BY l.label",
            )?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let mut folders: Vec<Folder> = [
            (INBOX, "Inbox"),
            (STARRED, "Flagged"),
            ("SENT", "Sent"),
            ("DRAFT", "Drafts"),
            (ALL_MAIL, "All mail"),
            (SPAM, "Spam"),
            (TRASH, "Trash"),
        ]
        .into_iter()
        .map(|(id, name)| Folder {
            id: id.into(),
            name: name.into(),
            unread: if matches!(id, INBOX | SPAM) {
                unread.remove(id).unwrap_or(0)
            } else {
                0
            },
        })
        .collect();
        let mut st = self.db.prepare_cached(
            "SELECT id, name FROM labels WHERE kind = 'user' ORDER BY name COLLATE NOCASE",
        )?;
        for own in st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
            let (id, name) = own?;
            folders.push(Folder {
                unread: unread.remove(&id).unwrap_or(0),
                name: parse::one_line(&name),
                id,
            });
        }
        Ok(folders)
    }

    pub fn set_labels(&mut self, labels: &[(String, String, String)]) -> Result<()> {
        let tx = self.db.transaction()?;
        tx.execute("DELETE FROM labels", [])?;
        for (id, name, kind) in labels {
            tx.execute(
                "INSERT OR REPLACE INTO labels VALUES(?, ?, ?)",
                [id, name, kind],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn status(&self) -> Result<Status> {
        let meta = |k: &str| self.meta(k);
        Ok(Status {
            email: meta("email")?.unwrap_or_default(),
            last_sync: meta("last_sync")?.and_then(|v| v.parse().ok()),
            listed: meta("history_id")?.is_some(),
            stored: self.count("SELECT count(*) FROM messages")?,
            waiting: self.count("SELECT count(*) FROM wanted")?,
            pending_changes: self.count("SELECT count(*) FROM ops")?,
            outbox_problems: self
                .count("SELECT count(*) FROM outbox WHERE state IN ('uncertain', 'failed')")?,
            sending: self
                .count("SELECT count(*) FROM outbox WHERE state IN ('queued', 'sending')")?,
            error: meta("error")?.unwrap_or_default(),
            sign_in_needed: meta("sign_in_needed")?.is_some(),
            erase_pending: meta("erase_pending")?.and_then(|v| v.parse().ok()),
        })
    }

    /// Asks whichever app is syncing to check Gmail now.
    pub fn request_sync(&self) -> Result<()> {
        self.set_meta("sync_requested", &crate::now_ms().to_string())
    }

    /// The user agreed that a large erase is right; the next full comparison may do it.
    pub fn approve_erase(&self) -> Result<()> {
        let Some(count) = self.meta("erase_pending")? else {
            return Ok(());
        };
        self.set_meta("erase_approved", &count)?;
        self.set_meta("full_needed", "1")?;
        self.clear_meta("erase_pending")?;
        self.request_sync()
    }
}

const ROW: &str = "m.id, m.from_name, m.from_addr, m.recipients, m.subject, m.date, m.unread, m.flagged, m.attachments, m.unsub IS NOT NULL, m.category";
const ROW_COLUMNS: usize = 11;

fn read_row(r: &rusqlite::Row) -> rusqlite::Result<Row> {
    Ok(Row {
        id: r.get(0)?,
        from: Addr {
            name: r.get(1)?,
            addr: r.get(2)?,
        },
        recipients: r.get(3)?,
        subject: r.get(4)?,
        date: r.get(5)?,
        unread: r.get(6)?,
        flagged: r.get(7)?,
        attachments: r.get(8)?,
        unsubscribable: r.get(9)?,
        category: r.get(10)?,
    })
}

/// Replaces a message's labels and refreshes the columns derived from them.
pub(crate) fn write_labels<'a>(
    tx: &Transaction,
    n: i64,
    labels: impl Iterator<Item = &'a str>,
) -> Result<()> {
    tx.prepare_cached("DELETE FROM message_labels WHERE n = ?")?
        .execute([n])?;
    let mut st = tx.prepare_cached("INSERT OR IGNORE INTO message_labels VALUES(?, ?)")?;
    for label in labels {
        st.execute(params![label, n])?;
    }
    refresh_flags(tx, n)
}

/// Adds and removes labels on one message. Returns what actually changed.
pub(crate) fn change_labels(
    tx: &Transaction,
    n: i64,
    add: &[String],
    remove: &[String],
) -> Result<(Vec<String>, Vec<String>)> {
    let mut added = vec![];
    let mut removed = vec![];
    for label in add {
        if tx
            .prepare_cached("INSERT OR IGNORE INTO message_labels VALUES(?, ?)")?
            .execute(params![label, n])?
            > 0
        {
            added.push(label.clone());
        }
    }
    for label in remove {
        if tx
            .prepare_cached("DELETE FROM message_labels WHERE label = ? AND n = ?")?
            .execute(params![label, n])?
            > 0
        {
            removed.push(label.clone());
        }
    }
    if !(added.is_empty() && removed.is_empty()) {
        refresh_flags(tx, n)?;
    }
    Ok((added, removed))
}

fn refresh_flags(tx: &Transaction, n: i64) -> Result<()> {
    tx.prepare_cached(
        "UPDATE messages SET
           unread = EXISTS(SELECT 1 FROM message_labels WHERE label = 'UNREAD' AND n = ?1),
           flagged = EXISTS(SELECT 1 FROM message_labels WHERE label = 'STARRED' AND n = ?1),
           hidden = EXISTS(SELECT 1 FROM message_labels WHERE label IN ('TRASH', 'SPAM') AND n = ?1)
         WHERE n = ?1",
    )?
    .execute([n])?;
    Ok(())
}

/// Puts local changes that Gmail has not seen yet back on top of labels that came from Gmail.
pub(crate) fn reapply_pending(tx: &Transaction, touched: &[(i64, String)]) -> Result<()> {
    if touched.is_empty() {
        return Ok(());
    }
    let mut st =
        tx.prepare_cached("SELECT ids, add_labels, remove_labels FROM ops ORDER BY seq")?;
    let ops: Vec<(String, String, String)> = st
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;
    for (ids, add, remove) in ops {
        let ids: std::collections::HashSet<String> =
            serde_json::from_str(&ids).context("bad queue row")?;
        let (add, remove): (Vec<String>, Vec<String>) =
            (serde_json::from_str(&add)?, serde_json::from_str(&remove)?);
        for (n, id) in touched {
            if ids.contains(id) {
                change_labels(tx, *n, &add, &remove)?;
            }
        }
    }
    Ok(())
}

/// Turns what the user typed into a safe full-text query plus simple filters.
struct SearchTerms {
    fts: String,
    flags: Vec<&'static str>,
}

impl SearchTerms {
    fn parse(input: &str) -> Self {
        let mut fts = vec![];
        let mut flags = vec![];
        for word in split_words(input) {
            match word.to_lowercase().as_str() {
                "is:unread" | "~n" => flags.push("m.unread = 1"),
                "is:read" => flags.push("m.unread = 0"),
                "is:flagged" | "is:starred" | "~f" => flags.push("m.flagged = 1"),
                "has:attachment" => flags.push("m.attachments > 0"),
                _ => {
                    let (column, text) = match word.split_once(':') {
                        Some(("from", t)) => ("sender : ", t),
                        Some(("to", t)) => ("recipients : ", t),
                        Some(("subject", t)) => ("subject : ", t),
                        Some(("body", t)) => ("body : ", t),
                        _ => ("", word.as_str()),
                    };
                    if text.chars().any(char::is_alphanumeric) {
                        fts.push(format!("{column}\"{}\"*", text.replace('"', "")));
                    }
                }
            }
        }
        Self {
            fts: fts.join(" AND "),
            flags,
        }
    }
}

/// Splits on spaces, keeping "quoted phrases" (also after `from:`) together.
fn split_words(input: &str) -> Vec<String> {
    let mut words = vec![];
    let mut word = String::new();
    let mut quoted = false;
    for c in input.chars() {
        match c {
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
            }
            c => word.push(c),
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
}
