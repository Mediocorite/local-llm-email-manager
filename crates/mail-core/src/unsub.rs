//! Mailing lists: grouping by sender and leaving them.

use crate::{
    actions::Change,
    compose::{Draft, valid_address},
    now_ms, parse,
    store::Store,
};
use anyhow::{Context, Result, bail};
use rusqlite::{OptionalExtension, params};
use std::{
    net::{IpAddr, SocketAddr},
    time::Duration,
};
use url::Url;

#[derive(Clone, Debug, PartialEq)]
pub struct Subscription {
    pub sender: String,
    pub name: String,
    pub total: u32,
    pub unread: u32,
    /// Flagged emails are kept by "delete all".
    pub flagged: u32,
    pub latest: i64,
    pub unsubscribed: bool,
    /// Email that arrived more than two days after unsubscribing.
    pub still_sending: bool,
}

impl Subscription {
    pub fn deletable(&self) -> u32 {
        self.total - self.flagged
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Method {
    /// One web request, no page to visit.
    OneClick(Url),
    /// Send this email.
    Email {
        to: String,
        subject: String,
        body: String,
    },
    /// The user finishes on the sender's page.
    Page(Url),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Done(String),
    /// Open this address; the user finishes there.
    OpenPage(String),
}

const LISTED: &str = "unsub IS NOT NULL AND hidden = 0";

impl Store {
    pub fn subscriptions(&self) -> Result<Vec<Subscription>> {
        // SQLite takes from_name from the row that holds max(date).
        let sql = format!(
            "SELECT m.from_addr, m.from_name, count(*), sum(m.unread), sum(m.flagged), max(m.date), u.at
             FROM messages m LEFT JOIN unsubscribed u ON u.sender = m.from_addr
             WHERE {LISTED} AND m.from_addr <> '' GROUP BY m.from_addr ORDER BY count(*) DESC, max(m.date) DESC"
        );
        let mut st = self.db.prepare_cached(&sql)?;
        Ok(st
            .query_map([], |r| {
                let latest: i64 = r.get(5)?;
                let left: Option<i64> = r.get(6)?;
                Ok(Subscription {
                    sender: r.get(0)?,
                    name: r.get(1)?,
                    total: r.get(2)?,
                    unread: r.get(3)?,
                    flagged: r.get(4)?,
                    latest,
                    unsubscribed: left.is_some(),
                    still_sending: left.is_some_and(|at| latest > at + 2 * 24 * 3600 * 1000),
                })
            })?
            .collect::<Result<_, _>>()?)
    }

    /// How to leave this sender's list, from their latest email that is not spam.
    pub fn unsubscribe_method(&self, sender: &str) -> Result<Method> {
        let found: Option<(String, bool)> = self
            .db
            .query_row(
                &format!("SELECT unsub, one_click FROM messages WHERE from_addr = ? AND {LISTED} ORDER BY date DESC LIMIT 1"),
                [sender.to_lowercase()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (header, one_click) = found.context("no mailing-list email from this sender")?;
        method(&header, one_click)
            .context("this sender's unsubscribe details are unusable; try Open in Gmail")
    }

    /// Steps that need no network. Returns the web request to make, if there is one.
    pub fn begin_unsubscribe(&mut self, sender: &str) -> Result<Step> {
        Ok(match self.unsubscribe_method(sender)? {
            Method::OneClick(url) => Step::Request(url),
            Method::Email { to, subject, body } => {
                self.send(&Draft {
                    to: to.clone(),
                    subject,
                    body,
                    ..Default::default()
                })?;
                self.record_unsubscribe(sender, "email", &to)?;
                Step::Finished(Outcome::Done(format!("Unsubscribe email queued to {to}")))
            }
            Method::Page(url) => {
                self.record_unsubscribe(sender, "page", url.as_str())?;
                Step::Finished(Outcome::OpenPage(url.into()))
            }
        })
    }

    pub fn record_unsubscribe(&self, sender: &str, method: &str, target: &str) -> Result<()> {
        self.db.execute(
            "INSERT OR REPLACE INTO unsubscribed VALUES(?, ?, ?, ?)",
            params![sender.to_lowercase(), now_ms(), method, target],
        )?;
        Ok(())
    }

    /// Trashes a sender's mailing-list email. Flagged email and email without an
    /// unsubscribe header (most receipts) is kept.
    pub fn delete_all_from(&mut self, sender: &str) -> Result<Option<String>> {
        let ids: Vec<String> = self
            .db
            .prepare_cached(&format!(
                "SELECT id FROM messages WHERE from_addr = ? AND flagged = 0 AND {LISTED}"
            ))?
            .query_map([sender.to_lowercase()], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        self.apply(&ids, Change::Trash)
    }
}

pub enum Step {
    Request(Url),
    Finished(Outcome),
}

/// Runs the whole unsubscribe on the current thread.
pub async fn unsubscribe(store: &mut Store, sender: &str) -> Result<Outcome> {
    match store.begin_unsubscribe(sender)? {
        Step::Finished(outcome) => Ok(outcome),
        Step::Request(url) => {
            one_click(&url).await?;
            store.record_unsubscribe(sender, "one-click", url.as_str())?;
            Ok(Outcome::Done(format!("Unsubscribed from {sender}")))
        }
    }
}

/// Reads a List-Unsubscribe header. Preference: one-click, email, web page.
pub fn method(header: &str, one_click: bool) -> Option<Method> {
    let urls: Vec<Url> = header
        .split('<')
        .skip(1)
        .filter_map(|p| p.split_once('>'))
        .filter_map(|(u, _)| Url::parse(&u.replace(' ', "")).ok())
        .collect();
    let https = urls
        .iter()
        .find(|u| u.scheme() == "https" && u.host().is_some());
    if let (true, Some(url)) = (one_click, https) {
        return Some(Method::OneClick(url.clone()));
    }
    if let Some(email) = urls
        .iter()
        .filter(|u| u.scheme() == "mailto")
        .find_map(mailto)
    {
        return Some(email);
    }
    let page = https.or_else(|| {
        urls.iter()
            .find(|u| u.scheme() == "http" && u.host().is_some())
    });
    page.map(|u| Method::Page(u.clone()))
}

/// Only the address, subject and body are used, so a sender cannot add other recipients.
fn mailto(url: &Url) -> Option<Method> {
    // The url crate decodes query values but not the path.
    let to = percent_decode(url.path());
    if !valid_address(&to) {
        return None;
    }
    let get = |name: &str| {
        url.query_pairs()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.into_owned())
    };
    Some(Method::Email {
        to,
        subject: parse::one_line(&get("subject").unwrap_or_else(|| "unsubscribe".into())),
        body: get("body").unwrap_or_else(|| "unsubscribe".into()),
    })
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        let hex = (b[i] == b'%')
            .then(|| s.get(i + 1..i + 3))
            .flatten()
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(hex.unwrap_or(b[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Sends the one-click request (RFC 8058). The address comes from an email, so it is
/// only allowed to reach public servers, and redirects are not followed.
pub async fn one_click(url: &Url) -> Result<()> {
    if url.scheme() != "https" || url.port_or_known_default() != Some(443) {
        bail!("the unsubscribe address is not a normal https address");
    }
    let host = url
        .host_str()
        .context("the unsubscribe address has no host")?;
    let lookup = host.trim_start_matches('[').trim_end_matches(']');
    let addrs: Vec<SocketAddr> = tokio::time::timeout(
        Duration::from_secs(10),
        tokio::net::lookup_host((lookup, 443)),
    )
    .await
    .context("looking up the unsubscribe server took too long")?
    .context("cannot find the unsubscribe server")?
    .collect();
    if addrs.is_empty() || addrs.iter().any(|a| !is_public(a.ip())) {
        bail!("the unsubscribe address points to a private network, so it was blocked");
    }
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .https_only(true)
        .timeout(Duration::from_secs(20))
        // Use the addresses just checked, so a second lookup cannot swap them.
        .resolve_to_addrs(host, &addrs)
        .build()?;
    post(&client, url).await
}

async fn post(client: &reqwest::Client, url: &Url) -> Result<()> {
    let reply = client
        .post(url.clone())
        .header("content-type", "application/x-www-form-urlencoded")
        .body("List-Unsubscribe=One-Click")
        .send()
        .await
        .map_err(|e| e.without_url())
        .context("the unsubscribe request did not go through")?;
    let status = reply.status();
    if !status.is_success() {
        bail!(
            "the sender's server answered {status}, so you may still be subscribed; try Open in Gmail"
        );
    }
    Ok(())
}

fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, c, _] = v4.octets();
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_multicast()
                || v4.is_documentation()
                || a == 0
                || a >= 240
                || (a == 100 && (64..128).contains(&b)) // shared range, used by Tailscale
                || (a == 192 && b == 0 && c == 0)
                || (a == 198 && (18..20).contains(&b)))
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_public(v4.into());
            }
            let s = v6.segments();
            // Only 2000::/3 is public; drop the tunnel and documentation ranges inside it.
            (s[0] & 0xe000) == 0x2000
                && s[0] != 0x2002
                && !(s[0] == 0x2001 && (s[1] < 0x200 || s[1] == 0xdb8))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preference_order() {
        let both = "<mailto:u@l.example?subject=stop%20it>, <https://l.example/u?a=1>";
        assert!(matches!(method(both, true), Some(Method::OneClick(_))));
        assert_eq!(
            method(both, false),
            Some(Method::Email {
                to: "u@l.example".into(),
                subject: "stop it".into(),
                body: "unsubscribe".into()
            })
        );
        assert!(matches!(
            method("<https://l.example/u>", false),
            Some(Method::Page(_))
        ));
        // One-click needs https.
        assert!(matches!(
            method("<http://l.example/u>", true),
            Some(Method::Page(_))
        ));
        assert_eq!(
            method("<javascript:alert(1)>, <ftp://x.example>", true),
            None
        );
    }

    #[test]
    fn mailto_cannot_add_recipients() {
        assert_eq!(method("<mailto:a@b.example,c@d.example>", false), None);
        let m = method(
            "<mailto:a@b.example?subject=x%0d%0aBcc:c@d.example&cc=e@f.example>",
            false,
        );
        let Some(Method::Email { to, subject, .. }) = m else {
            panic!()
        };
        assert_eq!(
            (to.as_str(), subject.as_str()),
            ("a@b.example", "x Bcc:c@d.example")
        );
    }

    #[test]
    fn private_addresses() {
        for ip in [
            "127.0.0.1",
            "10.1.1.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.100.1.1",
            "0.0.0.0",
            "::1",
            "fe80::1",
            "fd00::1",
            "::ffff:127.0.0.1",
            "64:ff9b::7f00:1",
            "2002:7f00:1::",
        ] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["1.1.1.1", "142.250.1.1", "2606:4700::1111"] {
            assert!(is_public(ip.parse().unwrap()), "{ip}");
        }
    }

    #[tokio::test]
    async fn one_click_request_and_answers() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        for (answer, ok) in [
            ("200 OK", true),
            ("302 Found\r\nLocation: http://127.0.0.1/", false),
            ("404 Not Found", false),
        ] {
            let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url =
                Url::parse(&format!("http://{}/u?id=1", server.local_addr().unwrap())).unwrap();
            let seen = tokio::spawn(async move {
                let (mut socket, _) = server.accept().await.unwrap();
                let mut text = String::new();
                let mut buf = [0u8; 2048];
                while !text.contains("One-Click") {
                    let n = socket.read(&mut buf).await.unwrap();
                    text.push_str(&String::from_utf8_lossy(&buf[..n]));
                }
                socket
                    .write_all(format!("HTTP/1.1 {answer}\r\nContent-Length: 0\r\n\r\n").as_bytes())
                    .await
                    .unwrap();
                text
            });
            let client = reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap();
            assert_eq!(post(&client, &url).await.is_ok(), ok, "{answer}");
            let text = seen.await.unwrap();
            assert!(
                text.starts_with("POST /u?id=1 ") && text.ends_with("List-Unsubscribe=One-Click")
            );
        }
    }

    #[tokio::test]
    async fn blocks_local_targets() {
        for url in [
            "https://127.0.0.1/",
            "https://localhost/",
            "https://[::1]/",
            "http://example.com/",
            "https://example.com:8443/",
        ] {
            assert!(one_click(&Url::parse(url).unwrap()).await.is_err(), "{url}");
        }
    }
}
