//! Writing, replying and forwarding in plain text.

use crate::{
    now_ms,
    parse::{self, Addr},
    random_hex,
    store::{Mail, Store},
    when,
};
use anyhow::{Context, Result, bail};
use mail_builder::{MessageBuilder, headers::address::Address};
use rusqlite::params;

/// Gmail refuses anything bigger once encoded.
const MAX_SIZE: usize = 25 * 1024 * 1024;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Draft {
    pub to: String,
    pub cc: String,
    pub bcc: String,
    pub subject: String,
    pub body: String,
    /// The email being answered; keeps the reply in its thread.
    pub reply_to: Option<String>,
    /// The email being forwarded; its attachments are added when sending.
    pub forward_of: Option<String>,
}

#[derive(Clone, Debug)]
pub struct OutboxItem {
    pub seq: i64,
    /// queued, sending, uncertain or failed
    pub state: String,
    pub recipients: String,
    pub subject: String,
    pub created: i64,
    pub error: String,
}

impl Draft {
    pub fn reply(mail: &Mail, me: &str, everyone: bool) -> Self {
        let is_me = |a: &Addr| a.addr.eq_ignore_ascii_case(me);
        let sender = vec![mail.row.from.clone()];
        let mut to = if is_me(&mail.row.from) {
            mail.to.clone() // following up on my own email
        } else if mail.reply_to.is_empty() {
            sender
        } else {
            mail.reply_to.clone()
        };
        if to.is_empty() {
            to = mail.reply_to.clone();
        }
        let mut cc: Vec<Addr> = vec![];
        if everyone {
            for a in mail.to.iter().chain(&mail.cc) {
                let known = to
                    .iter()
                    .chain(&cc)
                    .any(|b| b.addr.eq_ignore_ascii_case(&a.addr));
                if !known && !is_me(a) {
                    cc.push(a.clone());
                }
            }
        }
        let quoted: String = mail
            .body
            .lines()
            .map(|l| {
                if l.starts_with('>') {
                    format!(">{l}\n")
                } else {
                    format!("> {l}\n")
                }
            })
            .collect();
        Self {
            to: parse::join(&to),
            cc: parse::join(&cc),
            subject: prefixed("Re:", &mail.row.subject),
            body: format!(
                "\n\nOn {}, {} wrote:\n{quoted}",
                when::long(mail.row.date),
                mail.row.from.short()
            ),
            reply_to: Some(mail.row.id.clone()),
            ..Default::default()
        }
    }

    pub fn forward(mail: &Mail) -> Self {
        // Numbered links mean nothing to the person receiving this, so list the addresses.
        let links: String = mail
            .links
            .iter()
            .enumerate()
            .map(|(i, l)| format!("[{}] {l}\n", i + 1))
            .collect();
        Self {
            subject: prefixed("Fwd:", &mail.row.subject),
            body: format!(
                "\n\n---------- Forwarded message ----------\nFrom: {}\nDate: {}\nSubject: {}\nTo: {}\n\n{}\n{}",
                mail.row.from.full(),
                when::long(mail.row.date),
                mail.row.subject,
                parse::join(&mail.to),
                mail.body,
                if links.is_empty() {
                    links
                } else {
                    format!("\nLinks:\n{links}")
                }
            ),
            forward_of: Some(mail.row.id.clone()),
            ..Default::default()
        }
    }

    /// Text for `$EDITOR`: a few headers, an empty line, then the message.
    pub fn to_text(&self) -> String {
        format!(
            "To: {}\nCc: {}\nBcc: {}\nSubject: {}\n\n{}",
            self.to, self.cc, self.bcc, self.subject, self.body
        )
    }

    /// Reads the edited text back, keeping what is being answered or forwarded.
    pub fn update_from_text(&mut self, text: &str) -> Result<()> {
        let (mut to, mut cc, mut bcc, mut subject) = Default::default();
        let mut lines = text.lines();
        for line in lines.by_ref() {
            if line.trim().is_empty() {
                break;
            }
            let (name, value) = line
                .split_once(':')
                .context("keep the To, Cc, Bcc and Subject lines at the top, then an empty line")?;
            let slot: &mut String = match name.trim().to_lowercase().as_str() {
                "to" => &mut to,
                "cc" => &mut cc,
                "bcc" => &mut bcc,
                "subject" => &mut subject,
                other => bail!("\"{other}:\" is not a line I know; use To, Cc, Bcc or Subject"),
            };
            *slot = value.trim().to_string();
        }
        (self.to, self.cc, self.bcc, self.subject) = (to, cc, bcc, subject);
        self.body = lines.collect::<Vec<_>>().join("\n");
        Ok(())
    }
}

fn prefixed(prefix: &str, subject: &str) -> String {
    let has = subject
        .get(..prefix.len())
        .is_some_and(|s| s.eq_ignore_ascii_case(prefix));
    if has {
        subject.into()
    } else {
        format!("{prefix} {subject}").trim().to_string()
    }
}

/// Reads `Name <a@b.c>, "Last, First" <d@e.f>, g@h.i`.
pub fn parse_addresses(input: &str) -> Result<Vec<Addr>> {
    let mut parts = vec![String::new()];
    let mut quoted = false;
    for c in input.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                parts.last_mut().unwrap().push(c);
            }
            ',' | ';' if !quoted => parts.push(String::new()),
            c => parts.last_mut().unwrap().push(c),
        }
    }
    let mut out = vec![];
    for part in parts.iter().map(|p| p.trim()).filter(|p| !p.is_empty()) {
        let (name, addr) = match part.rsplit_once('<') {
            Some((name, addr)) => (
                name.trim().trim_matches('"').trim(),
                addr.strip_suffix('>')
                    .with_context(|| format!("\"{part}\" is missing a >"))?,
            ),
            None => ("", part),
        };
        if !valid_address(addr) {
            bail!("\"{addr}\" is not an email address");
        }
        out.push(Addr {
            name: parse::one_line(name),
            addr: addr.into(),
        });
    }
    Ok(out)
}

pub fn valid_address(addr: &str) -> bool {
    let Some((user, domain)) = addr.rsplit_once('@') else {
        return false;
    };
    !user.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && addr.len() <= 254
        && !addr
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || "<>\",;:()[]\\".contains(c))
}

fn header_list(list: &[Addr]) -> Address<'_> {
    Address::new_list(
        list.iter()
            .map(|a| {
                Address::new_address(
                    (!a.name.is_empty()).then_some(a.name.as_str()),
                    a.addr.as_str(),
                )
            })
            .collect(),
    )
}

impl Store {
    /// Checks the draft, builds the email and puts it in the outbox.
    pub fn send(&mut self, draft: &Draft) -> Result<()> {
        let to = parse_addresses(&draft.to).context("To")?;
        let cc = parse_addresses(&draft.cc).context("Cc")?;
        let bcc = parse_addresses(&draft.bcc).context("Bcc")?;
        if to.is_empty() && cc.is_empty() && bcc.is_empty() {
            bail!("add at least one recipient");
        }
        let me = self.meta("email")?.context("sign in before sending")?;
        let domain = me
            .rsplit_once('@')
            .map_or("localhost", |(_, d)| d)
            .to_string();
        let name = self.dir.settings()?.display_name;
        let message_id = format!("{}@{domain}", random_hex(16)?);
        let subject = parse::one_line(&draft.subject);
        let mut mail = MessageBuilder::new()
            .message_id(message_id.as_str())
            .from(Address::new_address(
                (!name.is_empty()).then_some(name.as_str()),
                me.as_str(),
            ))
            .subject(subject.as_str())
            .text_body(draft.body.replace("\r\n", "\n"));
        if !to.is_empty() {
            mail = mail.to(header_list(&to));
        }
        if !cc.is_empty() {
            mail = mail.cc(header_list(&cc));
        }
        if !bcc.is_empty() {
            mail = mail.bcc(header_list(&bcc));
        }
        let mut thread = None;
        if let Some(id) = &draft.reply_to {
            let original = self
                .mail(id)?
                .context("the email you are answering is gone")?;
            if !original.message_id.is_empty() {
                let mut chain = original.references.clone();
                chain.push(original.message_id.clone());
                // Long threads: keep the first and the latest ones.
                if chain.len() > 20 {
                    chain.drain(1..chain.len() - 19);
                }
                mail = mail.in_reply_to(original.message_id.clone()).references(
                    mail_builder::headers::message_id::MessageId::new_list(chain.into_iter()),
                );
            }
            thread = Some(original.thread_id);
        }
        if let Some(id) = &draft.forward_of {
            for file in parse::attachments(&self.dir.read_raw(id)?) {
                mail = mail.attachment(file.info.mime, file.info.name, file.bytes);
            }
        }
        let raw = mail.write_to_vec()?;
        if raw.len() > MAX_SIZE {
            bail!(
                "this email is {} MB; Gmail's limit is 25 MB",
                raw.len() / 1024 / 1024
            );
        }
        let everyone: Vec<Addr> = to.into_iter().chain(cc).chain(bcc).collect();
        self.db.execute(
            "INSERT INTO outbox(state, recipients, subject, message_id, thread_id, raw, created) VALUES('queued', ?, ?, ?, ?, ?, ?)",
            params![parse::join(&everyone), subject, message_id, thread, raw, now_ms()],
        )?;
        Ok(())
    }

    pub fn outbox(&self) -> Result<Vec<OutboxItem>> {
        let mut st = self.db.prepare_cached(
            "SELECT seq, state, recipients, subject, created, error FROM outbox ORDER BY seq DESC",
        )?;
        Ok(st
            .query_map([], |r| {
                Ok(OutboxItem {
                    seq: r.get(0)?,
                    state: r.get(1)?,
                    recipients: r.get(2)?,
                    subject: r.get(3)?,
                    created: r.get(4)?,
                    error: r.get(5)?,
                })
            })?
            .collect::<Result<_, _>>()?)
    }

    /// The user chose to send a stuck email again.
    pub fn outbox_retry(&self, seq: i64) -> Result<bool> {
        Ok(self.db.execute(
            "UPDATE outbox SET state = 'queued', error = '', not_before = 0 WHERE seq = ? AND state IN ('failed', 'uncertain')",
            [seq],
        )? > 0)
    }

    /// Drops an email from the outbox unless it is being sent right now.
    pub fn outbox_discard(&self, seq: i64) -> Result<bool> {
        Ok(self.db.execute(
            "DELETE FROM outbox WHERE seq = ? AND state <> 'sending'",
            [seq],
        )? > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        let list =
            parse_addresses("a@b.example, \"Doe, Jo\" <jo@d.example>; Sam <s@e.example>,").unwrap();
        assert_eq!(list.len(), 3);
        assert_eq!(list[1].name, "Doe, Jo");
        assert_eq!(
            parse::join(&list),
            "a@b.example, \"Doe, Jo\" <jo@d.example>, Sam <s@e.example>"
        );
        for bad in [
            "nope",
            "a@b",
            "a@b.example\r\nBcc: x@y.example",
            "Sam <s@e.example",
            "a b@c.example",
        ] {
            assert!(parse_addresses(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn editor_round_trip() {
        let mut d = Draft {
            to: "a@b.example".into(),
            subject: "Hi: there".into(),
            body: "One\n\nTwo".into(),
            reply_to: Some("1".into()),
            ..Default::default()
        };
        let before = d.clone();
        d.update_from_text(&before.to_text()).unwrap();
        assert_eq!(d, before);
        assert!(d.update_from_text("hello\n\nworld").is_err());
    }

    #[test]
    fn prefixes() {
        assert_eq!(prefixed("Re:", "RE: hi"), "RE: hi");
        assert_eq!(prefixed("Re:", "é"), "Re: é");
    }
}
