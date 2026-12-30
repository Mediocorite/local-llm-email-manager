//! The few Gmail API calls the app needs, with rate limiting and retries.

use crate::{
    auth::{Client, Token},
    home::PersonDir,
};
use anyhow::Result;
use base64::{
    Engine, alphabet,
    engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig},
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{fmt, time::Duration};
use tokio::{sync::Mutex, time::Instant};

/// Server addresses. Tests point these at a fake Gmail.
#[derive(Clone, Debug)]
pub struct Endpoints {
    pub api: String,
    pub upload: String,
    pub token: String,
    pub sign_in: String,
    /// First wait before repeating a failed request; each next wait is three times longer.
    pub retry_wait: Duration,
    pub units_per_second: f64,
}

impl Endpoints {
    pub fn google() -> Self {
        Self {
            api: "https://gmail.googleapis.com/gmail/v1/users/me".into(),
            upload: "https://gmail.googleapis.com/upload/gmail/v1/users/me".into(),
            token: "https://oauth2.googleapis.com/token".into(),
            sign_in: "https://accounts.google.com/o/oauth2/v2/auth".into(),
            retry_wait: Duration::from_millis(500),
            // Gmail allows 6000 units a minute per person. Stay under it, leaving room for actions.
            units_per_second: 90.0,
        }
    }

    pub fn fake(port: u16) -> Self {
        let base = format!("http://127.0.0.1:{port}");
        Self {
            api: format!("{base}/gmail"),
            upload: format!("{base}/upload"),
            token: format!("{base}/token"),
            sign_in: format!("{base}/auth"),
            retry_wait: Duration::from_millis(5),
            units_per_second: 6000.0,
        }
    }

    /// Google, unless `MAIL_FAKE_GMAIL_PORT` names a fake server on this computer.
    pub fn from_env() -> Self {
        match std::env::var("MAIL_FAKE_GMAIL_PORT")
            .ok()
            .and_then(|p| p.parse().ok())
        {
            Some(port) => Self::fake(port),
            None => Self::google(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ApiError {
    /// Google no longer accepts the saved sign-in.
    SignIn,
    NotFound,
    /// Gmail understood and refused. Retrying will not help.
    Refused(String),
    /// Gmail said to slow down; nothing happened.
    Busy,
    /// The request never reached Gmail.
    Offline,
    /// The request may or may not have been carried out.
    Unknown(String),
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SignIn => write!(f, "Google sign-in has expired; sign in again"),
            Self::NotFound => write!(f, "Gmail does not have this email any more"),
            Self::Refused(why) => write!(f, "Gmail refused: {why}"),
            Self::Busy => write!(f, "Gmail asked the app to slow down"),
            Self::Offline => write!(f, "cannot reach Gmail"),
            Self::Unknown(why) => write!(f, "Gmail did not answer properly: {why}"),
        }
    }
}
impl std::error::Error for ApiError {}

type Api<T> = std::result::Result<T, ApiError>;

const BURST: f64 = 600.0;

pub struct Gmail {
    http: reqwest::Client,
    ends: Endpoints,
    client: Client,
    dir: PersonDir,
    token: Mutex<Token>,
    budget: Mutex<(f64, Instant)>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    pub email_address: String,
    pub history_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub id: String,
    pub thread_id: String,
    #[serde(default)]
    pub label_ids: Vec<String>,
    #[serde(default)]
    pub internal_date: String,
    #[serde(default)]
    pub raw: String,
}

#[derive(Deserialize)]
pub struct Label {
    pub id: String,
    pub name: String,
    #[serde(rename = "type", default)]
    pub kind: String,
}

#[derive(Deserialize)]
pub struct IdOnly {
    pub id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    #[serde(default)]
    pub messages: Vec<IdOnly>,
    pub next_page_token: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryPage {
    #[serde(default)]
    pub history: Vec<HistoryRecord>,
    pub next_page_token: Option<String>,
    pub history_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryRecord {
    #[serde(default)]
    pub messages_added: Vec<HistoryMessage>,
    #[serde(default)]
    pub messages_deleted: Vec<HistoryMessage>,
    #[serde(default)]
    pub labels_added: Vec<HistoryLabels>,
    #[serde(default)]
    pub labels_removed: Vec<HistoryLabels>,
}

#[derive(Deserialize)]
pub struct HistoryMessage {
    pub message: IdOnly,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryLabels {
    pub message: IdOnly,
    #[serde(default)]
    pub label_ids: Vec<String>,
}

impl Gmail {
    pub fn new(dir: &PersonDir, client: Client, ends: Endpoints) -> Result<Self> {
        let token = Token::load(dir)?;
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(120))
            .connect_timeout(Duration::from_secs(15))
            .build()?;
        Ok(Self {
            http,
            ends,
            client,
            dir: dir.clone(),
            token: Mutex::new(token),
            budget: Mutex::new((BURST, Instant::now())),
        })
    }

    pub async fn profile(&self) -> Api<Profile> {
        self.get("/profile", &[], 1).await
    }

    pub async fn labels(&self) -> Api<Vec<Label>> {
        #[derive(Deserialize)]
        struct Reply {
            #[serde(default)]
            labels: Vec<Label>,
        }
        Ok(self.get::<Reply>("/labels", &[], 1).await?.labels)
    }

    /// Ids of all emails, newest first, spam and trash included. Optionally only one label.
    pub async fn list(&self, label: Option<&str>, page: Option<&str>) -> Api<Page> {
        let mut query = vec![("maxResults", "500"), ("includeSpamTrash", "true")];
        query.extend(label.map(|l| ("labelIds", l)));
        query.extend(page.map(|p| ("pageToken", p)));
        self.get("/messages", &query, 5).await
    }

    /// Downloads one email in its original form.
    pub async fn message(&self, id: &str) -> Api<(Message, Vec<u8>)> {
        let m: Message = self
            .get(&format!("/messages/{id}"), &[("format", "raw")], 60)
            .await?;
        let raw =
            decode_url(&m.raw).ok_or_else(|| ApiError::Unknown("unreadable email data".into()))?;
        Ok((m, raw))
    }

    pub async fn exists(&self, id: &str) -> Api<bool> {
        match self
            .get::<Value>(&format!("/messages/{id}"), &[("format", "minimal")], 20)
            .await
        {
            Ok(_) => Ok(true),
            Err(ApiError::NotFound) => Ok(false),
            Err(e) => Err(e),
        }
    }

    pub async fn history(&self, since: &str, page: Option<&str>) -> Api<HistoryPage> {
        let mut query = vec![("startHistoryId", since), ("maxResults", "500")];
        query.extend(page.map(|p| ("pageToken", p)));
        self.get("/history", &query, 2).await
    }

    pub async fn change_labels(
        &self,
        ids: &[String],
        add: &[String],
        remove: &[String],
    ) -> Api<()> {
        self.spend(50).await;
        let body = json!({"ids": ids, "addLabelIds": add, "removeLabelIds": remove});
        self.retrying(|| {
            self.http
                .post(format!("{}/messages/batchModify", self.ends.api))
                .json(&body)
        })
        .await?;
        Ok(())
    }

    /// Sends an email. Never repeats the request unless Gmail clearly did not act on it.
    pub async fn send(&self, raw: &[u8], thread: Option<&str>) -> Api<String> {
        self.spend(100).await;
        let boundary = crate::random_hex(16).map_err(|_| ApiError::Offline)?;
        let info = match thread {
            Some(t) => json!({"threadId": t}),
            None => json!({}),
        };
        let mut body = format!(
            "--{boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n{info}\r\n--{boundary}\r\nContent-Type: message/rfc822\r\n\r\n"
        )
        .into_bytes();
        body.extend_from_slice(raw);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        let make = || {
            self.http
                .post(format!(
                    "{}/messages/send?uploadType=multipart",
                    self.ends.upload
                ))
                .header(
                    "content-type",
                    format!("multipart/related; boundary={boundary}"),
                )
                .body(body.clone())
        };
        // A 401 means Gmail did nothing, so one retry with a fresh token is safe.
        let reply = match self.once(&make, false).await {
            Err(ApiError::SignIn) => self.once(&make, true).await?,
            other => other?,
        };
        let sent: IdOnly = reply
            .json()
            .await
            .map_err(|_| ApiError::Unknown("the reply was cut off".into()))?;
        Ok(sent.id)
    }

    async fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, &str)],
        cost: u32,
    ) -> Api<T> {
        self.spend(cost).await;
        let url = url::Url::parse_with_params(&format!("{}{path}", self.ends.api), query)
            .map_err(|e| ApiError::Refused(e.to_string()))?;
        let mut last = ApiError::Offline;
        // The body can also be cut off, so reading it is part of the retry.
        for _ in 0..3 {
            let reply = self.retrying(|| self.http.get(url.clone())).await?;
            match reply.json().await {
                Ok(value) => return Ok(value),
                Err(e) => last = ApiError::Unknown(e.without_url().to_string()),
            }
        }
        Err(last)
    }

    /// For requests that are safe to repeat.
    async fn retrying(&self, make: impl Fn() -> reqwest::RequestBuilder) -> Api<reqwest::Response> {
        let mut wait = self.ends.retry_wait;
        let mut refresh = false;
        for attempt in 0..5 {
            match self.once(&make, refresh).await {
                Err(ApiError::SignIn) if !refresh => {
                    refresh = true;
                    continue;
                }
                Err(ApiError::Busy | ApiError::Unknown(_)) if attempt < 4 => {
                    tokio::time::sleep(wait).await;
                    wait *= 3;
                }
                other => return other,
            }
        }
        Err(ApiError::Busy)
    }

    async fn once(
        &self,
        make: &impl Fn() -> reqwest::RequestBuilder,
        refresh: bool,
    ) -> Api<reqwest::Response> {
        let access = {
            let mut token = self.token.lock().await;
            if refresh || token.expired() {
                token.refresh(&self.http, &self.client, &self.ends).await?;
                token
                    .save(&self.dir)
                    .map_err(|e| ApiError::Unknown(e.to_string()))?;
            }
            token.access_token.clone()
        };
        let reply = make()
            .bearer_auth(access)
            .send()
            .await
            .map_err(network_error)?;
        let status = reply.status().as_u16();
        if reply.status().is_success() {
            return Ok(reply);
        }
        let body: Value = reply.json().await.unwrap_or_default();
        let message = body["error"]["message"]
            .as_str()
            .unwrap_or("no reason given")
            .to_string();
        let reason = body["error"]["errors"][0]["reason"]
            .as_str()
            .unwrap_or("")
            .to_string();
        Err(match status {
            401 => ApiError::SignIn,
            404 | 410 => ApiError::NotFound,
            429 => ApiError::Busy,
            403 if reason.contains("ateLimitExceeded") || reason == "quotaExceeded" => {
                ApiError::Busy
            }
            500.. => ApiError::Unknown(format!("error {status}")),
            _ => ApiError::Refused(message),
        })
    }

    /// Waits until the request fits Gmail's per-minute allowance.
    /// Cheap calls go ahead at once and are paid back by later downloads.
    async fn spend(&self, units: u32) {
        let wait = {
            let mut budget = self.budget.lock().await;
            let now = Instant::now();
            let have = (budget.0
                + now.duration_since(budget.1).as_secs_f64() * self.ends.units_per_second)
                .min(BURST);
            *budget = (have - units as f64, now);
            if units == 60 && budget.0 < 0.0 {
                -budget.0 / self.ends.units_per_second
            } else {
                0.0
            }
        };
        if wait > 0.0 {
            tokio::time::sleep(Duration::from_secs_f64(wait)).await;
        }
    }
}

pub(crate) fn network_error(e: reqwest::Error) -> ApiError {
    if e.is_connect() {
        ApiError::Offline
    } else {
        ApiError::Unknown(e.without_url().to_string())
    }
}

fn decode_url(s: &str) -> Option<Vec<u8>> {
    const ENGINE: GeneralPurpose = GeneralPurpose::new(
        &alphabet::URL_SAFE,
        GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
    );
    ENGINE.decode(s).ok()
}
