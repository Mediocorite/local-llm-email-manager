//! Google sign-in for a desktop app: the browser signs in, Google calls back on this computer.

use crate::{
    gmail::{ApiError, Endpoints, Gmail, network_error},
    home::{Home, PersonDir, read_json, write_json},
    now_ms, random_hex,
    store::Store,
};
use anyhow::{Context, Result, bail};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, path::Path, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
use url::Url;

/// Read, change and send. This permission cannot permanently delete mail.
const SCOPE: &str = "https://www.googleapis.com/auth/gmail.modify";

/// The "Desktop app" client downloaded from Google Cloud.
#[derive(Clone, Deserialize)]
pub struct Client {
    client_id: String,
    #[serde(default)]
    client_secret: String,
}

impl Client {
    pub fn read(path: &Path) -> Result<Self> {
        #[derive(Deserialize)]
        struct File {
            installed: Option<Client>,
        }
        let file: Option<File> = read_json(path)?;
        let Some(file) = file else {
            bail!(
                "no Google client file yet; run the signin command with --client and the file from Google Cloud"
            )
        };
        file.installed.context(
            "this Google client is not of the \"Desktop app\" type; create one of that type",
        )
    }

    pub fn fake() -> Self {
        Self {
            client_id: "fake".into(),
            client_secret: String::new(),
        }
    }

    /// The saved client, or a stand-in when a fake Gmail is used.
    pub fn load(home: &Home) -> Result<Self> {
        if std::env::var_os("MAIL_FAKE_GMAIL_PORT").is_some() {
            return Ok(Self::fake());
        }
        Self::read(&home.client_file())
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Token {
    pub access_token: String,
    pub refresh_token: String,
    /// Milliseconds since 1970.
    pub expires_at: i64,
}

#[derive(Deserialize)]
struct TokenReply {
    access_token: String,
    expires_in: i64,
    refresh_token: Option<String>,
    #[serde(default)]
    scope: String,
}

impl Token {
    pub fn load(dir: &PersonDir) -> Result<Self> {
        read_json(&dir.token_file())?.context("not signed in to Google yet")
    }

    pub fn save(&self, dir: &PersonDir) -> Result<()> {
        write_json(&dir.token_file(), self)
    }

    pub fn expired(&self) -> bool {
        self.expires_at < now_ms() + 60_000
    }

    pub async fn refresh(
        &mut self,
        http: &reqwest::Client,
        client: &Client,
        ends: &Endpoints,
    ) -> Result<(), ApiError> {
        let form = [
            ("client_id", client.client_id.as_str()),
            ("client_secret", &client.client_secret),
            ("refresh_token", &self.refresh_token),
            ("grant_type", "refresh_token"),
        ];
        // Nothing has been asked of Gmail yet, so any failure here counts as "never reached".
        let reply = post_form(http, &ends.token, &form)
            .await
            .map_err(|_| ApiError::Offline)?;
        if matches!(reply.status().as_u16(), 400 | 401) {
            return Err(ApiError::SignIn);
        }
        if !reply.status().is_success() {
            return Err(ApiError::Offline);
        }
        let new: TokenReply = reply.json().await.map_err(|_| ApiError::Offline)?;
        self.access_token = new.access_token;
        self.expires_at = now_ms() + new.expires_in * 1000;
        if let Some(refresh) = new.refresh_token {
            self.refresh_token = refresh;
        }
        Ok(())
    }
}

async fn post_form(
    http: &reqwest::Client,
    url: &str,
    form: &[(&str, &str)],
) -> Result<reqwest::Response, ApiError> {
    let body = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(form)
        .finish();
    http.post(url)
        .header("content-type", "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await
        .map_err(network_error)
}

/// Runs the whole sign-in. `show` receives the address to open in a browser.
/// Returns the Gmail address that signed in.
pub async fn sign_in(
    dir: &PersonDir,
    client: Client,
    ends: Endpoints,
    show: impl FnOnce(&str),
) -> Result<String> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let redirect = format!("http://127.0.0.1:{}", listener.local_addr()?.port());
    let state = random_hex(16)?;
    let verifier = random_hex(32)?;
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let store = Store::open(dir)?;
    let known = store.meta("email")?;
    let mut query = vec![
        ("client_id", client.client_id.as_str()),
        ("redirect_uri", &redirect),
        ("response_type", "code"),
        ("scope", SCOPE),
        ("state", &state),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
        ("access_type", "offline"),
        ("prompt", "consent"),
    ];
    if let Some(email) = &known {
        query.push(("login_hint", email));
    }
    show(Url::parse_with_params(&ends.sign_in, &query)?.as_str());

    let code = tokio::time::timeout(Duration::from_secs(600), wait_for_code(&listener, &state))
        .await
        .context("nobody signed in within 10 minutes")??;

    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()?;
    let form = [
        ("client_id", client.client_id.as_str()),
        ("client_secret", &client.client_secret),
        ("code", &code),
        ("code_verifier", &verifier),
        ("redirect_uri", &redirect),
        ("grant_type", "authorization_code"),
    ];
    let reply = post_form(&http, &ends.token, &form).await?;
    if !reply.status().is_success() {
        bail!("Google refused the sign-in ({})", reply.status());
    }
    let reply: TokenReply = reply
        .json()
        .await
        .context("Google's answer was not readable")?;
    if !reply.scope.split(' ').any(|s| s == SCOPE) {
        bail!("the Gmail permission was not ticked on Google's page; sign in again and allow it");
    }
    let token = Token {
        access_token: reply.access_token,
        refresh_token: reply
            .refresh_token
            .context("Google did not send a lasting sign-in; try again")?,
        expires_at: now_ms() + reply.expires_in * 1000,
    };

    // Check the account before saving, so one person's folder never mixes two mailboxes.
    let old = Token::load(dir).ok();
    token.save(dir)?;
    let email = match Gmail::new(dir, client, ends)?.profile().await {
        Ok(p) => p.email_address,
        Err(e) => {
            restore(dir, old)?;
            return Err(e)
                .context("signed in, but Gmail did not answer; is the Gmail API enabled?");
        }
    };
    if let Some(known) = known.filter(|k| !k.eq_ignore_ascii_case(&email)) {
        restore(dir, old)?;
        bail!(
            "this folder belongs to {known}, but you signed in as {email}; use another --person name"
        );
    }
    store.set_meta("email", &email)?;
    store.clear_meta("sign_in_needed")?;
    store.clear_meta("error")?;
    Ok(email)
}

fn restore(dir: &PersonDir, old: Option<Token>) -> Result<()> {
    match old {
        Some(token) => token.save(dir),
        None => Ok(std::fs::remove_file(dir.token_file())?),
    }
}

async fn wait_for_code(listener: &TcpListener, state: &str) -> Result<String> {
    loop {
        let (mut socket, _) = listener.accept().await?;
        let mut buf = vec![0u8; 8192];
        let mut len = 0;
        // Only the request line matters.
        while len < buf.len() && !buf[..len].contains(&b'\n') {
            match tokio::time::timeout(Duration::from_secs(5), socket.read(&mut buf[len..])).await {
                Ok(Ok(n)) if n > 0 => len += n,
                _ => break,
            }
        }
        let request = String::from_utf8_lossy(&buf[..len]);
        let path = request.split(' ').nth(1).unwrap_or("/");
        let params: HashMap<String, String> = Url::parse(&format!("http://localhost{path}"))
            .map(|u| u.query_pairs().into_owned().collect())
            .unwrap_or_default();
        // Ignore anything that did not start from this sign-in, such as favicon requests.
        let ours = params.get("state").is_some_and(|s| s == state);
        let (status, text) = match (ours, params.get("code")) {
            (true, Some(_)) => (
                "200 OK",
                "Signed in. You can close this tab and go back to the app.",
            ),
            (true, None) => ("200 OK", "Sign-in was cancelled. You can close this tab."),
            _ => ("404 Not Found", "Nothing here."),
        };
        let reply = format!(
            "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
            text.len()
        );
        socket.write_all(reply.as_bytes()).await.ok();
        socket.shutdown().await.ok();
        if ours {
            return params
                .get("code")
                .cloned()
                .context("sign-in was cancelled on Google's page");
        }
    }
}
