//! Actions change the local database at once and queue the same change for Gmail.

use crate::store::{INBOX, SPAM, STARRED, Store, TRASH, UNREAD, change_labels};
use anyhow::Result;
use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Trash,
    Archive,
    /// Back to the inbox, out of trash or spam.
    ToInbox,
    Read,
    Unread,
    Flag,
    Unflag,
}

impl Change {
    fn labels(self) -> (&'static [&'static str], &'static [&'static str]) {
        match self {
            Change::Trash => (&[TRASH], &[INBOX]),
            Change::Archive => (&[], &[INBOX]),
            Change::ToInbox => (&[INBOX], &[TRASH, SPAM]),
            Change::Read => (&[], &[UNREAD]),
            Change::Unread => (&[UNREAD], &[]),
            Change::Flag => (&[STARRED], &[]),
            Change::Unflag => (&[], &[STARRED]),
        }
    }

    fn done(self, n: usize) -> String {
        let mails = if n == 1 {
            "1 email".to_string()
        } else {
            format!("{n} emails")
        };
        match self {
            Change::Trash => format!("{mails} moved to trash"),
            Change::Archive => format!("{mails} archived"),
            Change::ToInbox => format!("{mails} moved to the inbox"),
            Change::Read => format!("{mails} marked read"),
            Change::Unread => format!("{mails} marked unread"),
            Change::Flag => format!("{mails} flagged"),
            Change::Unflag => format!("{mails} unflagged"),
        }
    }
}

/// Emails that got the same label change. Undo needs this because a mixed selection
/// (some in the inbox, some not) must go back to exactly where each email was.
#[derive(Serialize, Deserialize)]
struct Group {
    ids: Vec<String>,
    added: Vec<String>,
    removed: Vec<String>,
}

impl Store {
    /// Applies a change and returns a line describing it, or None if nothing needed changing.
    pub fn apply(&mut self, ids: &[String], change: Change) -> Result<Option<String>> {
        let (add, remove) = change.labels();
        let groups = self.change(ids, add, remove)?;
        let n: usize = groups.iter().map(|g| g.ids.len()).sum();
        if n == 0 {
            return Ok(None);
        }
        let text = change.done(n);
        self.db.execute(
            "INSERT INTO undo(label, groups) VALUES(?, ?)",
            params![text, serde_json::to_string(&groups)?],
        )?;
        self.db.execute(
            "DELETE FROM undo WHERE seq <= (SELECT max(seq) FROM undo) - 100",
            [],
        )?;
        Ok(Some(text))
    }

    /// Marks an opened email read. Not an undo step, so `u` still undoes the last real action.
    pub fn mark_opened(&mut self, id: &str) -> Result<()> {
        self.change(&[id.to_string()], &[], &[UNREAD])?;
        Ok(())
    }

    /// Reverses the latest action. Returns what was undone.
    pub fn undo(&mut self) -> Result<Option<String>> {
        let last: Option<(i64, String, String)> = self
            .db
            .query_row(
                "SELECT seq, label, groups FROM undo ORDER BY seq DESC LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((seq, label, groups)) = last else {
            return Ok(None);
        };
        let groups: Vec<Group> = serde_json::from_str(&groups)?;
        let tx = self.db.transaction()?;
        for g in &groups {
            for id in &g.ids {
                if let Some(n) = row_number(&tx, id)? {
                    change_labels(&tx, n, &g.removed, &g.added)?;
                }
            }
            queue(&tx, &g.ids, &g.removed, &g.added)?;
        }
        tx.execute("DELETE FROM undo WHERE seq = ?", [seq])?;
        tx.commit()?;
        Ok(Some(label))
    }

    fn change(&mut self, ids: &[String], add: &[&str], remove: &[&str]) -> Result<Vec<Group>> {
        let own = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let (add, remove) = (own(add), own(remove));
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let mut groups: BTreeMap<(Vec<String>, Vec<String>), Vec<String>> = BTreeMap::new();
        for id in ids {
            let Some(n) = row_number(&tx, id)? else {
                continue;
            };
            let (added, removed) = change_labels(&tx, n, &add, &remove)?;
            if !(added.is_empty() && removed.is_empty()) {
                groups.entry((added, removed)).or_default().push(id.clone());
            }
        }
        let groups: Vec<Group> = groups
            .into_iter()
            .map(|((added, removed), ids)| Group {
                ids,
                added,
                removed,
            })
            .collect();
        let all: Vec<String> = groups.iter().flat_map(|g| g.ids.clone()).collect();
        queue(&tx, &all, &add, &remove)?;
        tx.commit()?;
        Ok(groups)
    }
}

fn row_number(tx: &Transaction, id: &str) -> Result<Option<i64>> {
    Ok(tx
        .prepare_cached("SELECT n FROM messages WHERE id = ?")?
        .query_row([id], |r| r.get(0))
        .optional()?)
}

/// Gmail accepts at most 1000 emails per change.
fn queue(tx: &Transaction, ids: &[String], add: &[String], remove: &[String]) -> Result<()> {
    for ids in ids.chunks(1000) {
        tx.execute(
            "INSERT INTO ops(ids, add_labels, remove_labels) VALUES(?, ?, ?)",
            params![
                serde_json::to_string(ids)?,
                serde_json::to_string(add)?,
                serde_json::to_string(remove)?
            ],
        )?;
    }
    Ok(())
}
