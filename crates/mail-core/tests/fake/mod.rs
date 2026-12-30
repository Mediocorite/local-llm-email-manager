//! A small stand-in for Gmail's API, used by tests and by the `fake_gmail` example.
#![allow(dead_code)]

use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, RawQuery, State},
    http::StatusCode,
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::URL_SAFE};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};

#[derive(Clone)]
pub struct Mail {
    pub raw: Vec<u8>,
    pub labels: BTreeSet<String>,
    pub date: i64,
}

#[derive(Default)]
pub struct Box_ {
    pub email: String,
    pub mails: BTreeMap<String, Mail>,
    pub history: Vec<(u64, Value)>,
    pub now: u64,
    /// History before this id has expired.
    pub floor: u64,
    pub sent: Vec<(Vec<u8>, Option<String>)>,
    /// Fail the next requests whose path contains the text, with this status.
    pub fail: Vec<(String, u16)>,
    /// Accept the next send, then cut the connection's answer short.
    pub break_send: bool,
    /// Leave these ids out of message lists although they exist.
    pub hide_from_list: BTreeSet<String>,
    pub calls: Vec<String>,
    next: u64,
}

#[derive(Clone, Default)]
pub struct Fake(pub Arc<Mutex<Box_>>);

impl Fake {
    pub fn new() -> Self {
        let f = Fake::default();
        {
            let mut b = f.0.lock().unwrap();
            b.email = "alex@demo.example".into();
            b.now = 1000;
        }
        f
    }

    pub fn add(&self, subject: &str, labels: &[&str]) -> String {
        let raw = format!(
            "From: Sender <sender@list.example>\r\nTo: alex@demo.example\r\nSubject: {subject}\r\nMessage-ID: <{subject}@list.example>\r\n\r\nBody of {subject}\r\n"
        );
        self.add_raw(raw.into_bytes(), labels)
    }

    pub fn add_raw(&self, raw: Vec<u8>, labels: &[&str]) -> String {
        let mut b = self.0.lock().unwrap();
        b.next += 1;
        let id = format!("{:016x}", 0x1900_0000_0000_0000u64 + b.next);
        let date = 1_766_000_000_000 + b.next as i64 * 60_000;
        b.mails.insert(
            id.clone(),
            Mail {
                raw,
                labels: labels.iter().map(|s| s.to_string()).collect(),
                date,
            },
        );
        b.record(json!({"messagesAdded": [{"message": {"id": id}}]}));
        id
    }

    pub fn label(&self, id: &str, add: &[&str], remove: &[&str]) {
        let mut b = self.0.lock().unwrap();
        let own = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        b.change(id, &own(add), &own(remove));
    }

    pub fn delete(&self, id: &str) {
        let mut b = self.0.lock().unwrap();
        b.mails.remove(id);
        b.record(json!({"messagesDeleted": [{"message": {"id": id}}]}));
    }

    pub fn labels(&self, id: &str) -> Vec<String> {
        self.0.lock().unwrap().mails[id]
            .labels
            .iter()
            .cloned()
            .collect()
    }

    pub fn expire_history(&self) {
        let mut b = self.0.lock().unwrap();
        b.now += 1;
        b.floor = b.now;
        b.history.clear();
    }

    pub fn fail_next(&self, path: &str, status: u16, times: usize) {
        let mut b = self.0.lock().unwrap();
        for _ in 0..times {
            b.fail.push((path.into(), status));
        }
    }

    /// Serves on a free port, or the given one, and returns the port.
    pub async fn serve(&self, port: u16) -> u16 {
        let app = Router::new()
            .route("/token", post(token))
            .route("/auth", get(sign_in))
            .route("/gmail/profile", get(profile))
            .route("/gmail/labels", get(labels))
            .route("/gmail/messages", get(list))
            .route("/gmail/messages/batchModify", post(modify))
            .route("/gmail/messages/{id}", get(message))
            .route("/gmail/history", get(history))
            .route("/upload/messages/send", post(send))
            .with_state(self.clone());
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        port
    }

    /// Notes the call, and answers with an error if a failure was arranged.
    fn enter(&self, path: &str) -> Option<Response> {
        let mut b = self.0.lock().unwrap();
        b.calls.push(path.into());
        let at = b.fail.iter().position(|(p, _)| path.contains(p.as_str()))?;
        let (_, status) = b.fail.remove(at);
        let reason = if status == 403 {
            "rateLimitExceeded"
        } else {
            "arranged"
        };
        Some(error(status, reason))
    }
}

impl Box_ {
    fn record(&mut self, mut v: Value) {
        self.now += 1;
        v["id"] = json!(self.now.to_string());
        self.history.push((self.now, v));
    }

    fn change(&mut self, id: &str, add: &[String], remove: &[String]) {
        let Some(mail) = self.mails.get_mut(id) else {
            return;
        };
        let added: Vec<_> = add
            .iter()
            .filter(|l| mail.labels.insert(l.to_string()))
            .cloned()
            .collect();
        let removed: Vec<_> = remove
            .iter()
            .filter(|l| mail.labels.remove(*l))
            .cloned()
            .collect();
        if !added.is_empty() {
            self.record(json!({"labelsAdded": [{"message": {"id": id}, "labelIds": added}]}));
        }
        if !removed.is_empty() {
            self.record(json!({"labelsRemoved": [{"message": {"id": id}, "labelIds": removed}]}));
        }
    }
}

fn error(status: u16, reason: &str) -> Response {
    let body = json!({"error": {"message": reason, "errors": [{"reason": reason}]}});
    (StatusCode::from_u16(status).unwrap(), Json(body)).into_response()
}

fn params(q: Option<String>) -> BTreeMap<String, String> {
    url::form_urlencoded::parse(q.unwrap_or_default().as_bytes())
        .into_owned()
        .collect()
}

async fn token(State(f): State<Fake>) -> Response {
    if let Some(e) = f.enter("/token") {
        return e;
    }
    Json(
        json!({"access_token": "a", "refresh_token": "r", "expires_in": 3600,
        "scope": "https://www.googleapis.com/auth/gmail.modify"}),
    )
    .into_response()
}

async fn sign_in(RawQuery(q): RawQuery) -> Redirect {
    let p = params(q);
    Redirect::to(&format!(
        "{}/?state={}&code=c",
        p["redirect_uri"], p["state"]
    ))
}

async fn profile(State(f): State<Fake>) -> Response {
    if let Some(e) = f.enter("/profile") {
        return e;
    }
    let b = f.0.lock().unwrap();
    Json(json!({"emailAddress": b.email, "historyId": b.now.to_string()})).into_response()
}

async fn labels(State(f): State<Fake>) -> Response {
    if let Some(e) = f.enter("/labels") {
        return e;
    }
    let mut all: Vec<Value> = [
        "INBOX", "TRASH", "SPAM", "UNREAD", "STARRED", "SENT", "DRAFT",
    ]
    .iter()
    .map(|l| json!({"id": l, "name": l, "type": "system"}))
    .collect();
    all.push(json!({"id": "Label_1", "name": "Projects", "type": "user"}));
    Json(json!({"labels": all})).into_response()
}

async fn list(State(f): State<Fake>, RawQuery(q): RawQuery) -> Response {
    if let Some(e) = f.enter("/list") {
        return e;
    }
    let p = params(q);
    let b = f.0.lock().unwrap();
    let mut ids: Vec<(&i64, &String)> = b
        .mails
        .iter()
        .filter(|(id, m)| {
            !b.hide_from_list.contains(*id)
                && p.get("labelIds").is_none_or(|l| m.labels.contains(l))
        })
        .map(|(id, m)| (&m.date, id))
        .collect();
    ids.sort_by(|a, b| b.cmp(a));
    // Small pages, so paging is always exercised.
    let start: usize = p.get("pageToken").map_or(0, |t| t.parse().unwrap());
    let page: Vec<Value> = ids
        .iter()
        .skip(start)
        .take(10)
        .map(|(_, id)| json!({"id": id}))
        .collect();
    let mut reply = json!({"messages": page});
    if start + 10 < ids.len() {
        reply["nextPageToken"] = json!((start + 10).to_string());
    }
    Json(reply).into_response()
}

async fn message(State(f): State<Fake>, Path(id): Path<String>) -> Response {
    if let Some(e) = f.enter(&format!("/message/{id}")) {
        return e;
    }
    let b = f.0.lock().unwrap();
    let Some(m) = b.mails.get(&id) else {
        return error(404, "notFound");
    };
    Json(
        json!({"id": id, "threadId": id, "labelIds": m.labels, "internalDate": m.date.to_string(),
        "raw": URL_SAFE.encode(&m.raw)}),
    )
    .into_response()
}

async fn modify(State(f): State<Fake>, Json(v): Json<Value>) -> Response {
    if let Some(e) = f.enter("/batchModify") {
        return e;
    }
    let strings = |k: &str| -> Vec<String> { serde_json::from_value(v[k].clone()).unwrap() };
    let mut b = f.0.lock().unwrap();
    let ids = strings("ids");
    if ids.iter().any(|id| !b.mails.contains_key(id)) {
        return error(404, "notFound");
    }
    for id in ids {
        b.change(&id, &strings("addLabelIds"), &strings("removeLabelIds"));
    }
    StatusCode::NO_CONTENT.into_response()
}

async fn history(State(f): State<Fake>, RawQuery(q): RawQuery) -> Response {
    if let Some(e) = f.enter("/history") {
        return e;
    }
    let p = params(q);
    let since: u64 = p["startHistoryId"].parse().unwrap();
    let b = f.0.lock().unwrap();
    if since < b.floor {
        return error(404, "notFound");
    }
    let all: Vec<&Value> = b
        .history
        .iter()
        .filter(|(n, _)| *n > since)
        .map(|(_, v)| v)
        .collect();
    let start: usize = p.get("pageToken").map_or(0, |t| t.parse().unwrap());
    let mut reply = json!({"historyId": b.now.to_string()});
    let page: Vec<_> = all.iter().skip(start).take(3).collect();
    if !page.is_empty() {
        reply["history"] = json!(page);
    }
    if start + 3 < all.len() {
        reply["nextPageToken"] = json!((start + 3).to_string());
    }
    Json(reply).into_response()
}

async fn send(State(f): State<Fake>, body: Bytes) -> Response {
    if let Some(e) = f.enter("/send") {
        return e;
    }
    let text = String::from_utf8_lossy(&body);
    let boundary = text.lines().next().unwrap().to_string();
    let mut parts = text.split(&boundary);
    let info: Value = serde_json::from_str(
        parts
            .nth(1)
            .unwrap()
            .split("\r\n\r\n")
            .nth(1)
            .unwrap()
            .trim(),
    )
    .unwrap();
    let part = parts.next().unwrap();
    let raw = part
        .split_once("\r\n\r\n")
        .unwrap()
        .1
        .trim_end()
        .to_string()
        .into_bytes();
    let thread = info["threadId"].as_str().map(String::from);
    f.0.lock().unwrap().sent.push((raw.clone(), thread));
    let id = f.add_raw(raw, &["SENT"]);
    if std::mem::take(&mut f.0.lock().unwrap().break_send) {
        return error(502, "arranged");
    }
    Json(json!({"id": id, "threadId": id})).into_response()
}
