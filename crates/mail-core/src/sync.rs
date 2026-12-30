//! Keeps the local copy and Gmail the same. Only one app syncs a person's mail at a time.

use crate::{
    ai,
    auth::Client,
    gmail::{ApiError, Endpoints, Gmail},
    home::{Home, PersonDir},
    now_ms, parse,
    store::{Store, change_labels, reapply_pending, write_labels},
};
use anyhow::{Context, Result};
use futures::{StreamExt, stream};
use rusqlite::{OptionalExtension, params};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::Duration,
};

const PULL_EVERY_MS: i64 = 30_000;
const LABELS_EVERY_MS: i64 = 600_000;
/// Emails downloaded before the syncer looks at actions and new mail again.
const DOWNLOAD_CHUNK: u32 = 24;
/// Small mailboxes can lose this many without asking.
const ERASE_FLOOR: usize = 20;

pub struct Syncer {
    pub store: Store,
    gmail: Gmail,
    last_labels: i64,
}

impl Syncer {
    /// Call only while holding the "sync" lock.
    pub fn new(dir: &PersonDir, client: Client, ends: Endpoints) -> Result<Self> {
        let store = Store::open(dir)?;
        // The app stopped while sending, so nobody knows whether these went out.
        store.db.execute(
            "UPDATE outbox SET state = 'uncertain', error = 'the app closed while sending' WHERE state = 'sending'",
            [],
        )?;
        Ok(Self {
            gmail: Gmail::new(dir, client, ends)?,
            store,
            last_labels: 0,
        })
    }

    /// One round: send local changes, fetch remote ones, then download a few emails.
    /// Returns true if there is more to do right away.
    pub async fn step(&mut self) -> Result<bool> {
        self.push_changes().await?;
        self.push_outbox().await?;
        if self.store.meta("history_id")?.is_none() || self.store.meta("full_needed")?.is_some() {
            self.compare().await?;
        }
        if self.pull_due()? {
            self.pull().await?;
        }
        self.download().await
    }

    fn number(&self, key: &str) -> Result<i64> {
        Ok(self
            .store
            .meta(key)?
            .and_then(|v| v.parse().ok())
            .unwrap_or(0))
    }

    fn pull_due(&self) -> Result<bool> {
        let last = self.number("last_sync")?;
        Ok(now_ms() - last >= PULL_EVERY_MS || self.number("sync_requested")? > last)
    }

    // ---- local changes to Gmail ----

    async fn push_changes(&mut self) -> Result<()> {
        loop {
            let next: Option<(i64, String, String, String)> = self
                .store
                .db
                .query_row(
                    "SELECT seq, ids, add_labels, remove_labels FROM ops ORDER BY seq LIMIT 1",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            let Some((seq, ids, add, remove)) = next else {
                return Ok(());
            };
            let ids: Vec<String> = serde_json::from_str(&ids)?;
            let (add, remove): (Vec<String>, Vec<String>) =
                (serde_json::from_str(&add)?, serde_json::from_str(&remove)?);
            let mut refused = vec![];
            // One bad email makes Gmail refuse the whole group. Halving the group finds it in few requests.
            let mut groups = vec![ids.as_slice()];
            while let Some(group) = groups.pop() {
                match self.gmail.change_labels(group, &add, &remove).await {
                    Ok(()) => {}
                    Err(ApiError::NotFound | ApiError::Refused(_)) if group.len() > 1 => {
                        let (a, b) = group.split_at(group.len() / 2);
                        groups.extend([b, a]);
                    }
                    Err(ApiError::NotFound | ApiError::Refused(_)) => {
                        refused.extend(group.iter().cloned())
                    }
                    Err(e) => return Err(e.into()),
                }
            }
            let tx = self.store.db.transaction()?;
            tx.execute("DELETE FROM ops WHERE seq = ?", [seq])?;
            // Download refused emails again so the screen shows what Gmail really has.
            for id in &refused {
                tx.execute(
                    "INSERT OR REPLACE INTO wanted VALUES(?, ?)",
                    params![id, -now_ms()],
                )?;
            }
            tx.commit()?;
        }
    }

    async fn push_outbox(&mut self) -> Result<()> {
        loop {
            let next: Option<(i64, Vec<u8>, Option<String>)> = self
                .store
                .db
                .query_row(
                    "SELECT seq, raw, thread_id FROM outbox WHERE state = 'queued' AND not_before <= ? ORDER BY seq LIMIT 1",
                    [now_ms()],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let Some((seq, raw, thread)) = next else {
                return Ok(());
            };
            // Saved before sending: a crash from here on must not lead to a second send.
            let claimed = self.store.db.execute(
                "UPDATE outbox SET state = 'sending' WHERE seq = ? AND state = 'queued'",
                [seq],
            )?;
            if claimed == 0 {
                continue; // discarded a moment ago
            }
            let set = |store: &Store, state: &str, error: &str, not_before: i64| {
                store.db.execute(
                    "UPDATE outbox SET state = ?, error = ?, not_before = ? WHERE seq = ?",
                    params![state, error, not_before, seq],
                )
            };
            match self.gmail.send(&raw, thread.as_deref()).await {
                Ok(id) => {
                    let tx = self.store.db.transaction()?;
                    tx.execute("DELETE FROM outbox WHERE seq = ?", [seq])?;
                    tx.execute(
                        "INSERT OR IGNORE INTO wanted VALUES(?, ?)",
                        params![id, -now_ms()],
                    )?;
                    tx.commit()?;
                }
                Err(e @ (ApiError::Offline | ApiError::Busy | ApiError::SignIn)) => {
                    set(&self.store, "queued", &e.to_string(), now_ms() + 60_000)?;
                    return Err(e.into());
                }
                Err(e @ (ApiError::Refused(_) | ApiError::NotFound)) => {
                    set(&self.store, "failed", &e.to_string(), 0)?;
                }
                Err(e @ ApiError::Unknown(_)) => {
                    set(&self.store, "uncertain", &e.to_string(), 0)?;
                }
            }
        }
    }

    // ---- Gmail's changes to here ----

    /// Asks Gmail what changed since last time.
    async fn pull(&mut self) -> Result<()> {
        let asked_at = now_ms();
        let since = self
            .store
            .meta("history_id")?
            .context("no starting point")?;
        let mut page: Option<String> = None;
        let mut wanted: Vec<String> = vec![];
        let mut deleted: HashSet<String> = HashSet::new();
        let mut labels: Vec<(String, bool, Vec<String>)> = vec![];
        let newest = loop {
            let reply = match self.gmail.history(&since, page.as_deref()).await {
                Err(ApiError::NotFound) => {
                    // The saved place is too old. Compare everything on the next round.
                    self.store.set_meta("full_needed", "1")?;
                    return Ok(());
                }
                other => other?,
            };
            for record in reply.history {
                wanted.extend(record.messages_added.into_iter().map(|m| m.message.id));
                deleted.extend(record.messages_deleted.into_iter().map(|m| m.message.id));
                labels.extend(
                    record
                        .labels_added
                        .into_iter()
                        .map(|l| (l.message.id, true, l.label_ids)),
                );
                labels.extend(
                    record
                        .labels_removed
                        .into_iter()
                        .map(|l| (l.message.id, false, l.label_ids)),
                );
            }
            page = reply.next_page_token;
            if page.is_none() {
                break reply.history_id;
            }
        };
        let gone: Vec<String> = deleted.iter().cloned().collect();
        self.store.erase(&gone)?;
        let tx = self.store.db.transaction()?;
        let mut touched = vec![];
        for (id, adding, names) in &labels {
            let n: Option<i64> = tx
                .prepare_cached("SELECT n FROM messages WHERE id = ?")?
                .query_row([id], |r| r.get(0))
                .optional()?;
            // Emails not here yet are downloaded with their current labels.
            let Some(n) = n else { continue };
            let (add, remove): (&[String], &[String]) =
                if *adding { (names, &[]) } else { (&[], names) };
            change_labels(&tx, n, add, remove)?;
            touched.push((n, id.clone()));
        }
        reapply_pending(&tx, &touched)?;
        for id in wanted.iter().filter(|id| !deleted.contains(*id)) {
            if !tx
                .prepare_cached("SELECT 1 FROM messages WHERE id = ?")?
                .exists([id])?
            {
                // A negative rank puts new mail ahead of the first big download.
                tx.execute(
                    "INSERT OR REPLACE INTO wanted VALUES(?, ?)",
                    params![id, -asked_at],
                )?;
            }
        }
        tx.execute(
            "INSERT OR REPLACE INTO meta VALUES('history_id', ?)",
            [&newest],
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO meta VALUES('last_sync', ?)",
            [asked_at.to_string()],
        )?;
        tx.commit()?;

        let known = self
            .store
            .db
            .prepare("SELECT id FROM labels")?
            .query_map([], |r| r.get(0))?
            .collect::<Result<HashSet<String>, _>>()?;
        let new_label = labels.iter().flat_map(|l| &l.2).any(|l| !known.contains(l));
        if new_label || now_ms() - self.last_labels > LABELS_EVERY_MS {
            self.pull_labels().await?;
        }
        Ok(())
    }

    async fn pull_labels(&mut self) -> Result<Vec<String>> {
        let labels = self.gmail.labels().await?;
        let ids = labels.iter().map(|l| l.id.clone()).collect();
        self.store.set_labels(
            &labels
                .into_iter()
                .map(|l| (l.id, l.name, l.kind))
                .collect::<Vec<_>>(),
        )?;
        self.last_labels = now_ms();
        Ok(ids)
    }

    async fn list_all(&self, label: Option<&str>) -> Result<Vec<String>> {
        let mut ids = vec![];
        let mut page: Option<String> = None;
        loop {
            let reply = self.gmail.list(label, page.as_deref()).await?;
            ids.extend(reply.messages.into_iter().map(|m| m.id));
            page = reply.next_page_token;
            if page.is_none() {
                return Ok(ids);
            }
        }
    }

    /// Full comparison: used the first time, and when the change log has expired.
    /// Nothing is written until every list has arrived, so a failure changes nothing.
    async fn compare(&mut self) -> Result<()> {
        // Changes made while this runs are picked up afterwards from this point.
        let start = self.gmail.profile().await?;
        if let Some(known) = self
            .store
            .meta("email")?
            .filter(|k| !k.eq_ignore_ascii_case(&start.email_address))
        {
            anyhow::bail!(
                "this folder belongs to {known}, but Google says {}",
                start.email_address
            );
        }
        self.store.set_meta("email", &start.email_address)?;
        let local: HashSet<String> = self
            .store
            .db
            .prepare("SELECT id FROM messages")?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        let label_ids = self.pull_labels().await?;
        let remote = self.list_all(None).await?;
        let remote_set: HashSet<&String> = remote.iter().collect();

        // Listing by label costs far less than asking about every email.
        let mut labels: HashMap<String, BTreeSet<String>> = HashMap::new();
        if !local.is_empty() {
            for label in &label_ids {
                for id in self.list_all(Some(label)).await? {
                    if local.contains(&id) {
                        labels.entry(id).or_default().insert(label.clone());
                    }
                }
            }
        }
        let mut gone: Vec<String> = local
            .iter()
            .filter(|id| !remote_set.contains(id))
            .cloned()
            .collect();
        // Spot-check before trusting a list that says local mail is gone.
        for id in gone.iter().take(20) {
            if self.gmail.exists(id).await? {
                anyhow::bail!(
                    "Gmail's list was incomplete, so nothing was erased; trying again later"
                );
            }
        }
        // Approval covers the number the user saw, not whatever turns up later.
        let approved = self.number("erase_approved")? as usize;
        if gone.len() > ERASE_FLOOR
            && gone.len() * 5 > local.len()
            && gone.len() > approved + ERASE_FLOOR
        {
            self.store
                .set_meta("erase_pending", &gone.len().to_string())?;
            gone.clear();
        } else {
            self.store.clear_meta("erase_pending")?;
        }

        let tx = self.store.db.transaction()?;
        let mut touched = vec![];
        for id in local.iter().filter(|id| remote_set.contains(id)) {
            let n: Option<i64> = tx
                .prepare_cached("SELECT n FROM messages WHERE id = ?")?
                .query_row([id], |r| r.get(0))
                .optional()?;
            let Some(n) = n else { continue };
            write_labels(
                &tx,
                n,
                labels.get(id).into_iter().flatten().map(String::as_str),
            )?;
            touched.push((n, id.clone()));
        }
        reapply_pending(&tx, &touched)?;
        tx.execute("DELETE FROM wanted", [])?;
        for (rank, id) in remote
            .iter()
            .enumerate()
            .filter(|(_, id)| !local.contains(*id))
        {
            tx.prepare_cached("INSERT OR IGNORE INTO wanted VALUES(?, ?)")?
                .execute(params![id, rank as i64])?;
        }
        tx.execute(
            "INSERT OR REPLACE INTO meta VALUES('history_id', ?)",
            [&start.history_id],
        )?;
        tx.execute(
            "DELETE FROM meta WHERE key IN ('full_needed', 'erase_approved')",
            [],
        )?;
        tx.commit()?;
        self.store.erase(&gone)?;
        Ok(())
    }

    /// Downloads the next few emails, newest first. Returns true if more are waiting.
    async fn download(&mut self) -> Result<bool> {
        let ids: Vec<String> = self
            .store
            .db
            .prepare_cached("SELECT id FROM wanted ORDER BY rank LIMIT ?")?
            .query_map([DOWNLOAD_CHUNK], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        if ids.is_empty() {
            return Ok(false);
        }
        let gmail = &self.gmail;
        let mut replies = stream::iter(ids.iter().cloned())
            .map(|id| async move { (gmail.message(&id).await, id) })
            .buffer_unordered(8);
        let store = &mut self.store;
        while let Some((reply, id)) = replies.next().await {
            match reply {
                Ok((m, raw)) => {
                    store.dir.write_raw(&m.id, &raw)?;
                    let parsed = parse::parse(&raw);
                    let date = m.internal_date.parse().unwrap_or(0);
                    store.save_mail(&m.id, &m.thread_id, date, &m.label_ids, &parsed)?;
                }
                Err(ApiError::NotFound) => {
                    drop_wanted(store, &id)?;
                }
                Err(ApiError::Refused(why)) => {
                    drop_wanted(store, &id)?;
                    store.set_meta(
                        "error",
                        &format!("Gmail would not hand over one email: {why}"),
                    )?;
                }
                Err(e) => {
                    if matches!(e, ApiError::Unknown(_)) {
                        // Move it to the back so one bad email cannot hold up the rest.
                        store.db.execute(
                            "UPDATE wanted SET rank = abs(rank) + 1000000 WHERE id = ?",
                            [&id],
                        )?;
                    }
                    return Err(e.into());
                }
            }
        }
        Ok(store.count("SELECT count(*) FROM wanted")? > 0)
    }
}

/// Stops trying to download an email. If a copy is stored here, Gmail's change log decides its fate.
fn drop_wanted(store: &mut Store, id: &str) -> Result<()> {
    store.db.execute("DELETE FROM wanted WHERE id = ?", [id])?;
    Ok(())
}

/// A background syncer. Dropping it without `stop` leaves the thread to end with the app.
pub struct Worker {
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
}

impl Worker {
    /// Starts syncing whenever no other app is already doing it.
    pub fn start(home: &Home, dir: &PersonDir) -> Worker {
        let stop = Arc::new(AtomicBool::new(false));
        let mut threads = vec![];
        {
            let (home, dir, stop) = (home.clone(), dir.clone(), stop.clone());
            threads.push(std::thread::spawn(move || {
                run_alone(&dir, "sync", &stop, |stop| {
                    sync_until_stopped(&home, &dir, stop)
                });
            }));
        }
        {
            let (dir, stop) = (dir.clone(), stop.clone());
            threads.push(std::thread::spawn(move || {
                run_alone(&dir, "ai", &stop, |stop| ai::tag_until_stopped(&dir, stop));
            }));
        }
        Worker { stop, threads }
    }

    /// Asks the threads to finish and waits a little for the current request.
    pub fn stop(self, wait: Duration) {
        self.stop.store(true, Ordering::Relaxed);
        let until = std::time::Instant::now() + wait;
        while self.threads.iter().any(|t| !t.is_finished()) && std::time::Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

fn run_alone(dir: &PersonDir, lock: &str, stop: &AtomicBool, work: impl Fn(&AtomicBool)) {
    while !stop.load(Ordering::Relaxed) {
        if let Ok(Some(_held)) = dir.try_lock(lock) {
            work(stop);
        }
        nap(stop, Duration::from_secs(2));
    }
}

pub(crate) fn nap(stop: &AtomicBool, time: Duration) {
    let until = std::time::Instant::now() + time;
    while !stop.load(Ordering::Relaxed) && std::time::Instant::now() < until {
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn sync_until_stopped(home: &Home, dir: &PersonDir, stop: &AtomicBool) {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(_) => return,
    };
    let mut syncer: Option<Syncer> = None;
    let mut wait = 2;
    while !stop.load(Ordering::Relaxed) {
        if syncer.is_none() {
            // Re-read after a new sign-in or a fixed client file.
            syncer = Client::load(home)
                .and_then(|c| Syncer::new(dir, c, Endpoints::from_env()))
                .ok();
        }
        let Some(s) = &mut syncer else {
            nap(stop, Duration::from_secs(2));
            continue;
        };
        match runtime.block_on(s.step()) {
            Ok(more) => {
                wait = 2;
                s.store.clear_meta("error").ok();
                s.store.clear_meta("sign_in_needed").ok();
                if !more {
                    nap(stop, Duration::from_millis(700));
                }
            }
            Err(e) => {
                s.store.set_meta("error", &e.to_string()).ok();
                if matches!(e.downcast_ref(), Some(ApiError::SignIn)) {
                    s.store.set_meta("sign_in_needed", "1").ok();
                    syncer = None;
                }
                nap(stop, Duration::from_secs(wait));
                wait = (wait * 2).min(60);
            }
        }
    }
}

/// Counts used by the `status` command.
pub fn summary(store: &Store) -> Result<BTreeMap<&'static str, String>> {
    let s = store.status()?;
    let minutes = s.waiting.div_ceil(90);
    Ok(BTreeMap::from([
        ("account", s.email),
        ("emails here", s.stored.to_string()),
        (
            "still to download",
            if s.waiting == 0 {
                "0".into()
            } else {
                format!("{} (about {minutes} min)", s.waiting)
            },
        ),
        ("changes waiting", s.pending_changes.to_string()),
        (
            "last sync",
            s.last_sync.map_or("never".into(), crate::when::long),
        ),
        (
            "problem",
            if s.error.is_empty() {
                "none".into()
            } else {
                s.error
            },
        ),
    ]))
}
