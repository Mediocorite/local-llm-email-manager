//! Mail storage, Gmail sync and every action, shared by the terminal and web apps.

pub mod actions;
pub mod ai;
pub mod auth;
pub mod compose;
pub mod demo;
pub mod gmail;
pub mod home;
pub mod keys;
pub mod parse;
pub mod store;
pub mod sync;
pub mod unsub;
pub mod when;

pub use home::{Home, PersonDir, Settings};
pub use store::{Mail, Query, Row, Store};

/// The only place the display name is set. See OQ-1 in DECISIONS.md.
pub const APP_NAME: &str = "Mail";

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub(crate) fn random_hex(bytes: usize) -> anyhow::Result<String> {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).map_err(|e| anyhow::anyhow!("no random numbers: {e}"))?;
    Ok(buf.iter().map(|b| format!("{b:02x}")).collect())
}

/// A random name that cannot be guessed.
pub fn random_id() -> anyhow::Result<String> {
    random_hex(16)
}

/// Address of this email in Gmail's web app, for the right Google account.
pub fn gmail_link(account: &str, id: &str) -> String {
    let account: String = url::form_urlencoded::byte_serialize(account.as_bytes()).collect();
    format!("https://mail.google.com/mail/?authuser={account}#all/{id}")
}
