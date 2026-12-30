//! Routes, and the checks that decide whose mail a request may see.

use crate::pages::{self, Shell, list_url};
use anyhow::{Context, Result};
use askama::Template;
use axum::{
    Router,
    body::Body,
    extract::{Path, RawQuery, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
};
use mail_core::{
    Home, PersonDir, Query, Store,
    actions::Change,
    compose::Draft,
    gmail_link,
    keys::{self, Action, KeyMap},
    parse,
    unsub::{self, Outcome, Step},
    when::TimeFilter,
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

const PAGE: u32 = 50;
const MAX_FORM: usize = 2 * 1024 * 1024;

pub struct Site {
    home: Home,
    /// Person whose mail opens on this computer without Tailscale.
    local: Option<String>,
    demo: bool,
    /// A line to show on each person's next page, and whether to offer undo with it.
    notes: Mutex<HashMap<String, (String, bool)>>,
    /// Compose forms that were already sent.
    used: Mutex<Vec<String>>,
}

/// The person this request belongs to. Only `identify` creates it.
#[derive(Clone)]
struct Who(String);

type Page = Result<Response, Failure>;

struct Failure(anyhow::Error);

impl<E: Into<anyhow::Error>> From<E> for Failure {
    fn from(e: E) -> Self {
        Self(e.into())
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        plain(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("Something went wrong: {:#}", self.0),
        )
    }
}

fn plain(status: StatusCode, text: &str) -> Response {
    (status, text.to_string()).into_response()
}

pub fn app(home: Home, local: Option<String>, demo: bool) -> Router {
    let site = Arc::new(Site {
        home,
        local,
        demo,
        notes: Mutex::default(),
        used: Mutex::default(),
    });
    Router::new()
        .route("/", get(list))
        .route("/m/{id}", get(read))
        .route("/m/{id}/file/{index}", get(file))
        .route("/act", post(act))
        .route("/undo", post(undo))
        .route("/sync", post(sync_now))
        .route("/compose", get(compose).post(send))
        .route("/subscriptions", get(subscriptions))
        .route("/subscriptions/confirm", get(confirm_delete))
        .route("/subscriptions/leave", post(leave))
        .route("/outbox", get(outbox).post(outbox_change))
        .route("/settings", get(settings).post(save_settings))
        .route("/settings/erase", post(approve_erase))
        .route("/help", get(help))
        .route("/version", get(version))
        .layer(axum::extract::DefaultBodyLimit::max(MAX_FORM))
        .layer(middleware::from_fn_with_state(site.clone(), identify))
        .route("/static/{*path}", get(asset))
        .layer(middleware::from_fn(security_headers))
        .with_state(site)
}

// ---- who may see what ----

/// Lets a request through only if it clearly belongs to a known person.
async fn identify(State(site): State<Arc<Site>>, mut request: Request, next: Next) -> Response {
    let headers = request.headers();
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    let who = match person_for(&site, host, headers) {
        Ok(who) => who,
        Err(why) => return plain(StatusCode::FORBIDDEN, &why),
    };
    if request.method() != Method::GET
        && request.method() != Method::HEAD
        && !from_own_page(host, headers)
    {
        return plain(
            StatusCode::FORBIDDEN,
            "This request did not come from the app's own page.",
        );
    }
    request.extensions_mut().insert(Who(who));
    next.run(request).await
}

fn person_for(site: &Site, host: &str, headers: &HeaderMap) -> Result<String, String> {
    let name = host.rsplit_once(':').map_or(host, |(name, port)| {
        if port.bytes().all(|b| b.is_ascii_digit()) {
            name
        } else {
            host
        }
    });
    // Checking the host stops other websites from reaching the app through a made-up domain.
    if name.to_ascii_lowercase().ends_with(".ts.net") {
        // Tailscale Serve sets this header itself and removes any copy sent by a visitor.
        let login = headers
            .get("tailscale-user-login")
            .and_then(|h| h.to_str().ok())
            .unwrap_or("");
        if login.is_empty() {
            return Err("Tailscale did not say who you are.".into());
        }
        return match site.home.person_for_login(login) {
            Ok(Some(id)) => Ok(id),
            Ok(None) => Err(format!(
                "{login} has no mail here. On the laptop, run: mail-tui allow {login}"
            )),
            Err(_) => Err("The list of people could not be read.".into()),
        };
    }
    let direct =
        !headers.contains_key("x-forwarded-for") && !headers.contains_key("tailscale-user-login");
    match (&site.local, name) {
        (Some(id), "localhost" | "127.0.0.1" | "[::1]") if direct => Ok(id.clone()),
        _ => Err(
            "Open this app through its Tailscale address, or start it with --local NAME.".into(),
        ),
    }
}

/// True if a browser says the form was on this site.
fn from_own_page(host: &str, headers: &HeaderMap) -> bool {
    let text = |name: &str| headers.get(name).and_then(|h| h.to_str().ok());
    if let Some(site) = text("sec-fetch-site")
        && site != "same-origin"
    {
        return false;
    }
    match text("origin") {
        Some(origin) => origin
            .split_once("://")
            .is_some_and(|(_, h)| h.eq_ignore_ascii_case(host)),
        None => text("sec-fetch-site") == Some("same-origin"),
    }
}

async fn security_headers(request: Request, next: Next) -> Response {
    let is_static = request.uri().path().starts_with("/static/");
    let mut reply = next.run(request).await;
    let headers = reply.headers_mut();
    for (name, value) in [
        (
            "content-security-policy",
            "default-src 'none'; style-src 'self'; script-src 'self'; font-src 'self'; img-src 'self'; manifest-src 'self'; connect-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'",
        ),
        ("x-content-type-options", "nosniff"),
        // "no-referrer" would hide the origin that `from_own_page` checks.
        ("referrer-policy", "same-origin"),
        ("cross-origin-opener-policy", "same-origin"),
        (
            "cache-control",
            if is_static {
                "max-age=3600"
            } else {
                "no-store"
            },
        ),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    reply
}

// ---- helpers ----

/// Form or query fields, in order. Names may repeat.
struct Fields(Vec<(String, String)>);

impl Fields {
    fn new(text: &str) -> Self {
        Self(
            url::form_urlencoded::parse(text.as_bytes())
                .into_owned()
                .collect(),
        )
    }
    fn get(&self, name: &str) -> &str {
        self.0
            .iter()
            .find(|(k, _)| k == name)
            .map_or("", |(_, v)| v.as_str())
    }
    fn all(&self, name: &str) -> Vec<String> {
        self.0
            .iter()
            .filter(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
            .collect()
    }
    fn query(&self) -> Query {
        let folder = self.get("folder");
        Query {
            folder: if folder.is_empty() {
                Query::default().folder
            } else {
                folder.into()
            },
            time: TimeFilter::from_name(self.get("time")),
            category: Some(self.get("category").to_string()).filter(|c| !c.is_empty()),
            search: self.get("q").trim().into(),
            oldest_first: self.get("sort") == "oldest",
        }
    }
    /// Where to go afterwards. Only addresses inside this site are followed.
    fn back(&self) -> &str {
        let back = self.get("back");
        let inside =
            back.starts_with('/') && !back.starts_with("//") && !back.contains(['\\', '\r', '\n']);
        if inside { back } else { "/" }
    }
}

/// Database work for one person, away from the threads that serve requests.
struct Desk {
    site: Arc<Site>,
    who: String,
    dir: PersonDir,
    store: Store,
}

impl Desk {
    fn note(&self, text: impl Into<String>) {
        self.tell(text.into(), false);
    }

    fn tell(&self, text: String, undo: bool) {
        if let Ok(mut notes) = self.site.notes.lock() {
            notes.insert(self.who.clone(), (text, undo));
        }
    }

    fn shell(&self, page: &'static str, title: &str, query: Query) -> Result<Shell> {
        let settings = self.dir.settings()?;
        let map = KeyMap::new(&settings.keys);
        let status = self.store.status()?;
        let categories = self.store.category_counts(&query)?;
        let times = TimeFilter::ALL
            .into_iter()
            .map(|time| {
                Ok((
                    time,
                    self.store.total(&Query {
                        time,
                        ..query.clone()
                    })?,
                ))
            })
            .collect::<Result<_>>()?;
        let (note, can_undo) = self
            .site
            .notes
            .lock()
            .ok()
            .and_then(|mut n| n.remove(&self.who))
            .unwrap_or_default();
        Ok(Shell {
            title: title.into(),
            email: status.email.clone(),
            folders: self.store.folders()?,
            times,
            show_categories: settings.ai_enabled || categories.iter().any(|c| c.1 > 0),
            categories,
            subscriptions: self.store.subscriptions()?.len(),
            note,
            can_undo,
            demo: self.site.demo,
            version: self.version()?,
            status,
            keys: pages::keys_json(&map, page),
            map,
            page,
            query,
        })
    }

    /// Changes when the list may look different.
    fn version(&self) -> Result<String> {
        let get = |k: &str| Ok::<_, anyhow::Error>(self.store.meta(k)?.unwrap_or_default());
        Ok(format!(
            "{}.{}.{}",
            get("history_id")?,
            self.store.count("SELECT count(*) FROM messages")?,
            self.store
                .count("SELECT count(*) FROM messages WHERE category IS NOT NULL")?
        ))
    }
}

async fn desk<T: Send + 'static>(
    site: Arc<Site>,
    who: Who,
    work: impl FnOnce(&mut Desk) -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(move || {
        let dir = site.home.person(&who.0)?;
        let store = Store::open(&dir)?;
        work(&mut Desk {
            site,
            who: who.0,
            dir,
            store,
        })
    })
    .await?
}

fn html(page: impl Template) -> Result<Response> {
    Ok(Html(page.render()?).into_response())
}

fn go(to: &str) -> Response {
    Redirect::to(to).into_response()
}

type Me = axum::Extension<Who>;
type Shared = State<Arc<Site>>;

// ---- reading ----

async fn list(State(site): Shared, axum::Extension(who): Me, RawQuery(q): RawQuery) -> Page {
    Ok(desk(site, who, move |d| {
        let fields = Fields::new(&q.unwrap_or_default());
        let query = fields.query();
        let page: u32 = fields.get("page").parse().unwrap_or(0).min(1_000_000);
        let total = d.store.total(&query)?;
        let rows = d.store.list(&query, PAGE, page * PAGE)?;
        let mut shell = d.shell("list", "", query.clone())?;
        shell.title = shell.folder_name().to_string();
        html(pages::List {
            shell,
            rows,
            total,
            first: page * PAGE,
            here: list_url(&query, page),
            newer: (page > 0).then(|| list_url(&query, page - 1)),
            older: ((page + 1) * PAGE < total).then(|| list_url(&query, page + 1)),
        })
    })
    .await?)
}

async fn read(
    State(site): Shared,
    axum::Extension(who): Me,
    Path(id): Path<String>,
    RawQuery(q): RawQuery,
) -> Page {
    Ok(desk(site, who, move |d| {
        let query = Fields::new(&q.unwrap_or_default()).query();
        // Found before marking it read, because that can take it out of the list.
        let (prev, next) = d.store.neighbours(&query, &id)?;
        d.store.mark_opened(&id)?;
        let Some(mail) = d.store.mail(&id)? else {
            d.note("That email is not here any more");
            return Ok(go(&list_url(&query, 0)));
        };
        let back = list_url(&query, 0);
        let link = |id: String| format!("/m/{id}{}", &back[1..]);
        let shell = d.shell("mail", &mail.row.subject, query)?;
        html(pages::Read {
            gmail: gmail_link(&shell.email, &id),
            prev: prev.map(link),
            next: next.map(link),
            here: link(id),
            back,
            shell,
            mail,
        })
    })
    .await?)
}

async fn file(
    State(site): Shared,
    axum::Extension(who): Me,
    Path((id, index)): Path<(String, usize)>,
) -> Page {
    Ok(desk(site, who, move |d| {
        let file = parse::attachments(&d.dir.read_raw(&id)?)
            .into_iter()
            .nth(index)
            .context("no such attachment")?;
        let name: String =
            url::form_urlencoded::byte_serialize(file.info.name.as_bytes()).collect();
        // Always a download with a neutral type, so an attachment can never run as a page here.
        let disposition = format!("attachment; filename*=UTF-8''{}", name.replace('+', "%20"));
        Ok((
            [
                (header::CONTENT_TYPE, "application/octet-stream".to_string()),
                (header::CONTENT_DISPOSITION, disposition),
            ],
            Body::from(file.bytes),
        )
            .into_response())
    })
    .await?)
}

async fn version(State(site): Shared, axum::Extension(who): Me) -> Page {
    Ok(desk(site, who, |d| Ok(d.version()?.into_response())).await?)
}

// ---- actions ----

async fn act(State(site): Shared, axum::Extension(who): Me, body: String) -> Page {
    Ok(desk(site, who, move |d| {
        let f = Fields::new(&body);
        let ids = f.all("id");
        let change = match f.get("do") {
            "trash" => Change::Trash,
            "archive" => Change::Archive,
            "inbox" => Change::ToInbox,
            "read" => Change::Read,
            "unread" => Change::Unread,
            "flag" => Change::Flag,
            "unflag" => Change::Unflag,
            _ => anyhow::bail!("unknown action"),
        };
        let done = d.store.apply(&ids, change)?;
        match done {
            Some(text) => d.tell(text, true),
            None if ids.is_empty() => d.note("Select an email first"),
            None => d.note("Nothing to change"),
        }
        Ok(go(f.back()))
    })
    .await?)
}

async fn undo(State(site): Shared, axum::Extension(who): Me, body: String) -> Page {
    Ok(desk(site, who, move |d| {
        let text = d
            .store
            .undo()?
            .map_or("Nothing to undo".into(), |what| format!("Undone: {what}"));
        d.note(text);
        Ok(go(Fields::new(&body).back()))
    })
    .await?)
}

async fn sync_now(State(site): Shared, axum::Extension(who): Me, body: String) -> Page {
    Ok(desk(site, who, move |d| {
        d.store.request_sync()?;
        d.note(if d.site.demo {
            "The demo does not sync"
        } else {
            "Checking Gmail"
        });
        Ok(go(Fields::new(&body).back()))
    })
    .await?)
}

// ---- writing ----

/// The starting draft for a reply or forward, or an empty one.
fn start_draft(d: &Desk, mode: &str, id: &str) -> Result<(Draft, &'static str)> {
    let mail = || d.store.mail(id)?.context("that email is not here any more");
    let me = d.store.meta("email")?.unwrap_or_default();
    Ok(match mode {
        "reply" => (Draft::reply(&mail()?, &me, false), "Reply"),
        "all" => (Draft::reply(&mail()?, &me, true), "Reply to all"),
        "forward" => (Draft::forward(&mail()?), "Forward"),
        _ => (Draft::default(), "New message"),
    })
}

fn compose_page(d: &Desk, draft: Draft, heading: &'static str, error: String) -> Result<Response> {
    let files = match &draft.forward_of {
        Some(id) => d
            .store
            .mail(id)?
            .map(|m| m.files.into_iter().map(|f| f.name).collect())
            .unwrap_or_default(),
        None => vec![],
    };
    let shell = d.shell("compose", heading, Query::default())?;
    html(pages::Compose {
        shell,
        draft,
        error,
        once: mail_core::random_id()?,
        files,
    })
}

async fn compose(State(site): Shared, axum::Extension(who): Me, RawQuery(q): RawQuery) -> Page {
    Ok(desk(site, who, move |d| {
        let f = Fields::new(&q.unwrap_or_default());
        let (draft, heading) = start_draft(d, f.get("mode"), f.get("id"))?;
        compose_page(d, draft, heading, String::new())
    })
    .await?)
}

async fn send(State(site): Shared, axum::Extension(who): Me, body: String) -> Page {
    Ok(desk(site, who, move |d| {
        let f = Fields::new(&body);
        let own = |name: &str| f.get(name).to_string();
        let some = |name: &str| Some(own(name)).filter(|v| !v.is_empty());
        let draft = Draft {
            to: own("to"),
            cc: own("cc"),
            bcc: own("bcc"),
            subject: own("subject"),
            body: own("body").replace("\r\n", "\n"),
            reply_to: some("reply_to"),
            forward_of: some("forward_of"),
        };
        let once = own("once");
        {
            let mut used = d
                .site
                .used
                .lock()
                .map_err(|_| anyhow::anyhow!("try again"))?;
            if used.contains(&once) {
                d.note("Already in the outbox");
                return Ok(go("/"));
            }
            // Held until the email is queued, so two quick taps cannot both pass.
            if let Err(e) = d.store.send(&draft) {
                drop(used);
                return compose_page(d, draft, "Not sent yet", format!("{e:#}"));
            }
            used.push(once);
            if used.len() > 1000 {
                used.drain(..500);
            }
        }
        d.note(if d.site.demo {
            "In the outbox. The demo never sends."
        } else {
            "Sending"
        });
        Ok(go("/"))
    })
    .await?)
}

async fn outbox(State(site): Shared, axum::Extension(who): Me) -> Page {
    Ok(desk(site, who, |d| {
        html(pages::Outbox {
            items: d.store.outbox()?,
            shell: d.shell("outbox", "Outbox", Query::default())?,
        })
    })
    .await?)
}

async fn outbox_change(State(site): Shared, axum::Extension(who): Me, body: String) -> Page {
    Ok(desk(site, who, move |d| {
        let f = Fields::new(&body);
        let seq: i64 = f.get("seq").parse()?;
        let done = match f.get("do") {
            "retry" => d.store.outbox_retry(seq)?,
            "discard" => d.store.outbox_discard(seq)?,
            _ => false,
        };
        if !done {
            d.note("That email is no longer waiting");
        }
        Ok(go("/outbox"))
    })
    .await?)
}

// ---- subscriptions ----

async fn subscriptions(State(site): Shared, axum::Extension(who): Me) -> Page {
    Ok(desk(site, who, |d| {
        html(pages::Subs {
            subs: d.store.subscriptions()?,
            shell: d.shell("subs", "Subscriptions", Query::default())?,
        })
    })
    .await?)
}

async fn confirm_delete(
    State(site): Shared,
    axum::Extension(who): Me,
    RawQuery(q): RawQuery,
) -> Page {
    Ok(desk(site, who, move |d| {
        let f = Fields::new(&q.unwrap_or_default());
        let sender = f.get("sender").to_string();
        let Some(sub) = d.store.subscriptions()?.into_iter().find(|s| s.sender == sender) else {
            d.note("No mailing-list email from that sender");
            return Ok(go("/subscriptions"));
        };
        let leave = !sub.unsubscribed || sub.still_sending;
        let mut text = format!(
            "This moves {} mailing-list emails from {sender} to trash. Other email from this address, such as receipts, stays.",
            sub.deletable()
        );
        if sub.flagged > 0 {
            text.push_str(&format!(" {} flagged emails stay too.", sub.flagged));
        }
        let mut fields = vec![("sender", sender), ("delete", "1".into())];
        if leave {
            fields.push(("unsubscribe", "1".into()));
        }
        html(pages::Confirm {
            shell: d.shell("confirm", "Please confirm", Query::default())?,
            heading: if leave { "Unsubscribe and delete all?".into() } else { "Delete all?".into() },
            text,
            action: "/subscriptions/leave",
            fields,
            button: if leave { "Unsubscribe + delete all".into() } else { "Delete all".into() },
            link: None,
            back: "/subscriptions",
        })
    })
    .await?)
}

async fn leave(State(site): Shared, axum::Extension(who): Me, body: String) -> Page {
    let f = Fields::new(&body);
    let sender = f.get("sender").to_string();
    let (leaving, delete) = (f.get("unsubscribe") == "1", f.get("delete") == "1");
    let mut page = None;
    if leaving {
        let result = unsubscribe(&site, &who, &sender).await;
        match result {
            Ok(Outcome::Done(text)) => {
                desk(site.clone(), who.clone(), move |d| {
                    d.note(text);
                    Ok(())
                })
                .await?;
            }
            Ok(Outcome::OpenPage(url)) => page = Some(url),
            Err(e) => {
                let text = format!("Not unsubscribed, nothing deleted: {e:#}");
                desk(site, who, move |d| {
                    d.note(text);
                    Ok(())
                })
                .await?;
                return Ok(go("/subscriptions"));
            }
        }
    }
    Ok(desk(site, who, move |d| {
        let deleted = if delete {
            d.store.delete_all_from(&sender)?
        } else {
            None
        };
        if let Some(url) = page {
            return html(pages::Confirm {
                shell: d.shell("confirm", "One more step", Query::default())?,
                heading: "Finish on the sender's page".into(),
                text: format!(
                    "{sender} only lets you unsubscribe on its own page. {}",
                    deleted.map(|t| format!("{t}.")).unwrap_or_default()
                ),
                action: "",
                fields: vec![],
                button: String::new(),
                link: Some(url),
                back: "/subscriptions",
            });
        }
        if let Some(text) = deleted {
            d.tell(
                if leaving {
                    format!("Unsubscribed from {sender}. {text}")
                } else {
                    text
                },
                true,
            );
        }
        Ok(go("/subscriptions"))
    })
    .await?)
}

async fn unsubscribe(site: &Arc<Site>, who: &Who, sender: &str) -> Result<Outcome> {
    let name = sender.to_string();
    if site.demo {
        return desk(site.clone(), who.clone(), move |d| {
            d.store.record_unsubscribe(&name, "demo", "")?;
            Ok(Outcome::Done(
                "The demo only pretends to unsubscribe".into(),
            ))
        })
        .await;
    }
    let step = desk(site.clone(), who.clone(), move |d| {
        d.store.begin_unsubscribe(&name)
    })
    .await?;
    match step {
        Step::Finished(outcome) => Ok(outcome),
        Step::Request(url) => {
            unsub::one_click(&url).await?;
            let name = sender.to_string();
            desk(site.clone(), who.clone(), move |d| {
                d.store
                    .record_unsubscribe(&name, "one-click", url.as_str())?;
                Ok(Outcome::Done(format!("Unsubscribed from {name}")))
            })
            .await
        }
    }
}

// ---- settings ----

fn settings_page(d: &Desk, errors: Vec<String>) -> Result<Response> {
    html(pages::SettingsPage {
        shell: d.shell("settings", "Settings", Query::default())?,
        settings: d.dir.settings()?,
        ai_error: d.store.meta("ai_error")?.unwrap_or_default(),
        errors,
    })
}

async fn settings(State(site): Shared, axum::Extension(who): Me) -> Page {
    Ok(desk(site, who, |d| settings_page(d, vec![])).await?)
}

async fn save_settings(State(site): Shared, axum::Extension(who): Me, body: String) -> Page {
    Ok(desk(site, who, move |d| {
        let f = Fields::new(&body);
        let mut settings = d.dir.settings()?;
        settings.display_name = parse::one_line(f.get("display_name"));
        settings.ai_enabled = f.get("ai_enabled") == "1";
        let model = f.get("ai_model").trim();
        if !model.is_empty() {
            settings.ai_model = model.into();
        }
        // Read all keys first, then check them together, so two actions can swap keys.
        let mut new = settings.keys.clone();
        for a in Action::ALL {
            let keys: Vec<String> = f
                .get(&format!("key-{}", a.name()))
                .split_whitespace()
                .map(String::from)
                .collect();
            if !keys.is_empty() {
                new.insert(a.name().into(), keys);
            }
        }
        let errors = keys::check(&mut new);
        if errors.is_empty() {
            settings.keys = new;
        }
        d.dir.save_settings(&settings)?;
        if errors.is_empty() {
            d.note("Settings saved");
            return Ok(go("/settings"));
        }
        settings_page(d, errors)
    })
    .await?)
}

async fn approve_erase(State(site): Shared, axum::Extension(who): Me) -> Page {
    Ok(desk(site, who, |d| {
        d.store.approve_erase()?;
        d.note("Checking Gmail once more, then erasing");
        Ok(go("/settings"))
    })
    .await?)
}

async fn help(State(site): Shared, axum::Extension(who): Me) -> Page {
    Ok(desk(site, who, |d| {
        html(pages::Help {
            shell: d.shell("help", "All keys", Query::default())?,
        })
    })
    .await?)
}

async fn asset(Path(path): Path<String>) -> Response {
    let (kind, bytes): (&str, &'static [u8]) = match path.as_str() {
        "app.css" => ("text/css", include_bytes!("../static/app.css")),
        "app.js" => ("text/javascript", include_bytes!("../static/app.js")),
        "icon.svg" => ("image/svg+xml", include_bytes!("../static/icon.svg")),
        "app.webmanifest" => (
            "application/manifest+json",
            include_bytes!("../static/app.webmanifest"),
        ),
        "fonts/red-hat-display.woff2" => (
            "font/woff2",
            include_bytes!("../static/fonts/red-hat-display.woff2"),
        ),
        "fonts/radio-canada-big.woff2" => (
            "font/woff2",
            include_bytes!("../static/fonts/radio-canada-big.woff2"),
        ),
        "fonts/spline-sans-mono.woff2" => (
            "font/woff2",
            include_bytes!("../static/fonts/spline-sans-mono.woff2"),
        ),
        _ => return plain(StatusCode::NOT_FOUND, "Nothing here."),
    };
    ([(header::CONTENT_TYPE, kind)], bytes).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;
    use tower::ServiceExt;

    struct Web {
        app: Router,
        home: Home,
        _tmp: tempfile::TempDir,
    }

    const TAILNET: &str = "laptop.tail1234.ts.net";

    impl Web {
        fn new(local: Option<&str>) -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let home = Home::at(tmp.path()).unwrap();
            mail_core::demo::fill(&home.add_person("alex").unwrap()).unwrap();
            home.add_person("mina").unwrap();
            home.allow_login("alex", "alex@login.example").unwrap();
            home.allow_login("mina", "mina@login.example").unwrap();
            Self {
                app: app(home.clone(), local.map(String::from), true),
                home,
                _tmp: tmp,
            }
        }

        async fn send(
            &self,
            method: &str,
            path: &str,
            headers: &[(&str, &str)],
            body: &str,
        ) -> (u16, HeaderMap, String) {
            let mut request = Request::builder().method(method).uri(path);
            for (k, v) in headers {
                request = request.header(*k, *v);
            }
            let reply = self
                .app
                .clone()
                .oneshot(request.body(Body::from(body.to_string())).unwrap())
                .await
                .unwrap();
            let (parts, body) = reply.into_parts();
            let bytes = to_bytes(body, usize::MAX).await.unwrap();
            (
                parts.status.as_u16(),
                parts.headers,
                String::from_utf8_lossy(&bytes).into_owned(),
            )
        }

        async fn get(&self, path: &str) -> (u16, HeaderMap, String) {
            self.send(
                "GET",
                path,
                &[
                    ("host", TAILNET),
                    ("tailscale-user-login", "alex@login.example"),
                ],
                "",
            )
            .await
        }

        async fn post(&self, path: &str, body: &str) -> (u16, HeaderMap, String) {
            let origin = format!("https://{TAILNET}");
            self.send(
                "POST",
                path,
                &[
                    ("host", TAILNET),
                    ("tailscale-user-login", "alex@login.example"),
                    ("origin", &origin),
                ],
                body,
            )
            .await
        }

        fn store(&self) -> Store {
            Store::open(&self.home.person("alex").unwrap()).unwrap()
        }

        fn find(&self, search: &str) -> String {
            let q = Query {
                folder: "ALL".into(),
                search: search.into(),
                ..Default::default()
            };
            self.store().list(&q, 1, 0).unwrap()[0].id.clone()
        }
    }

    #[tokio::test]
    async fn only_known_people_get_in() {
        let w = Web::new(None);
        let status = async |headers: &[(&str, &str)]| w.send("GET", "/", headers, "").await.0;
        assert_eq!(
            status(&[
                ("host", TAILNET),
                ("tailscale-user-login", "Alex@login.example")
            ])
            .await,
            200
        );
        assert_eq!(
            status(&[
                ("host", TAILNET),
                ("tailscale-user-login", "eve@login.example")
            ])
            .await,
            403
        );
        assert_eq!(status(&[("host", TAILNET)]).await, 403);
        assert_eq!(status(&[]).await, 403);
        assert_eq!(status(&[("host", "localhost:8484")]).await, 403);
        // Another website pointing its domain at this computer.
        assert_eq!(
            status(&[
                ("host", "evil.example"),
                ("tailscale-user-login", "alex@login.example")
            ])
            .await,
            403
        );
        assert_eq!(
            status(&[
                ("host", "evil-ts.net"),
                ("tailscale-user-login", "alex@login.example")
            ])
            .await,
            403
        );

        let w = Web::new(Some("alex"));
        let status = async |headers: &[(&str, &str)]| w.send("GET", "/", headers, "").await.0;
        assert_eq!(status(&[("host", "localhost:8484")]).await, 200);
        assert_eq!(
            status(&[("host", "localhost:8484"), ("x-forwarded-for", "1.2.3.4")]).await,
            403
        );
        assert_eq!(status(&[("host", "evil.example")]).await, 403);
        assert_eq!(status(&[("host", TAILNET)]).await, 403);
    }

    #[tokio::test]
    async fn people_see_only_their_own_mail() {
        let w = Web::new(None);
        let id = w.find("invoice");
        assert!(w.get("/").await.2.contains("Lumen Bank"));
        let mina = [
            ("host", TAILNET),
            ("tailscale-user-login", "mina@login.example"),
        ];
        assert!(!w.send("GET", "/", &mina, "").await.2.contains("Lumen Bank"));
        assert_eq!(w.send("GET", &format!("/m/{id}"), &mina, "").await.0, 303);
        assert_eq!(
            w.send("GET", &format!("/m/{id}/file/0"), &mina, "").await.0,
            500
        );
    }

    #[tokio::test]
    async fn changes_must_come_from_our_pages() {
        let w = Web::new(None);
        let body = format!("id={}&do=trash", w.find("invoice"));
        let me = ("tailscale-user-login", "alex@login.example");
        for bad in [
            vec![("host", TAILNET), me],
            vec![("host", TAILNET), me, ("origin", "https://evil.example")],
            vec![("host", TAILNET), me, ("origin", "null")],
            vec![
                ("host", TAILNET),
                me,
                ("origin", "https://laptop.tail1234.ts.net"),
                ("sec-fetch-site", "cross-site"),
            ],
        ] {
            assert_eq!(w.send("POST", "/act", &bad, &body).await.0, 403);
        }
        let before = w.store().total(&Query::default()).unwrap();
        let (status, headers, _) = w.post("/act", &format!("{body}&back=/?q=x")).await;
        assert_eq!(
            (status, headers["location"].to_str().unwrap()),
            (303, "/?q=x")
        );
        assert_eq!(w.store().total(&Query::default()).unwrap(), before - 1);
        assert!(w.get("/").await.2.contains("1 email moved to trash"));
        // Never send people to another site.
        for back in ["https://evil.example", "//evil.example", "/\\evil.example"] {
            assert_eq!(
                w.post("/undo", &format!("back={back}")).await.1["location"],
                "/"
            );
        }
    }

    #[tokio::test]
    async fn every_page_renders() {
        let w = Web::new(None);
        let id = w.find("photos");
        for path in [
            "/",
            "/?folder=TRASH",
            "/?folder=SENT",
            "/?q=deals&time=last-month&category=Other&sort=oldest&page=1",
            "/?page=999999999",
            "/?q=%22",
            "/subscriptions",
            "/subscriptions/confirm?sender=offers%40dailydeals.example",
            "/outbox",
            "/settings",
            "/help",
            "/compose",
            "/version",
        ] {
            let (status, headers, _) = w.get(path).await;
            assert_eq!(status, 200, "{path}");
            assert!(
                headers["content-security-policy"]
                    .to_str()
                    .unwrap()
                    .contains("default-src 'none'")
            );
        }
        for mode in ["reply", "all", "forward"] {
            assert_eq!(w.get(&format!("/compose?mode={mode}&id={id}")).await.0, 200);
        }
        assert!(w.get(&format!("/m/{id}")).await.2.contains("workshop.jpg"));
        let (_, headers, _) = w.get(&format!("/m/{id}/file/0")).await;
        assert_eq!(headers["content-type"], "application/octet-stream");
        assert!(
            headers["content-disposition"]
                .to_str()
                .unwrap()
                .starts_with("attachment")
        );
        assert_eq!(w.send("GET", "/static/app.css", &[], "").await.0, 200);
        assert_eq!(
            w.send("GET", "/static/..%2fsrc%2fmain.rs", &[], "").await.0,
            404
        );
    }

    #[tokio::test]
    async fn email_text_cannot_become_html() {
        let w = Web::new(None);
        let raw = b"From: \"<script>x</script>\" <a@b.example>\r\nSubject: <img src=x>\r\n\r\n<script>alert(1)</script> \"><b>\r\n";
        w.store()
            .save_mail(
                "abc123",
                "abc123",
                mail_core::now_ms(),
                &["INBOX".into()],
                &parse::parse(raw),
            )
            .unwrap();
        for path in ["/", "/m/abc123", "/compose?mode=reply&id=abc123"] {
            let text = w.get(path).await.2;
            assert!(
                !text.contains("<script>") && !text.contains("<img"),
                "{path}"
            );
        }
    }

    #[tokio::test]
    async fn a_double_tap_sends_once() {
        let w = Web::new(None);
        let (status, _, text) = w
            .post("/compose", "once=1&to=nope&subject=Hello&body=kept+text")
            .await;
        assert!(
            status == 200 && text.contains("not an email address") && text.contains("kept text")
        );
        for _ in 0..2 {
            assert_eq!(
                w.post(
                    "/compose",
                    "once=2&to=pat@demo.example&subject=Hello&body=a%0D%0Ab"
                )
                .await
                .0,
                303
            );
        }
        assert_eq!(w.store().outbox().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn unsubscribe_and_delete_all() {
        let w = Web::new(None);
        let page = w
            .get("/subscriptions/confirm?sender=offers%40dailydeals.example")
            .await
            .2;
        assert!(page.contains("moves 3 mailing-list emails"));
        w.post(
            "/subscriptions/leave",
            "sender=offers%40dailydeals.example&unsubscribe=1&delete=1",
        )
        .await;
        let left = w
            .store()
            .list(
                &Query {
                    folder: "ALL".into(),
                    search: "from:dailydeals".into(),
                    ..Default::default()
                },
                9,
                0,
            )
            .unwrap();
        assert_eq!(left.len(), 1);
        assert!(left[0].subject.contains("shipped"));
    }

    #[tokio::test]
    async fn keys_are_checked_together() {
        let w = Web::new(None);
        // Swapping two keys is fine.
        assert_eq!(
            w.post("/settings", "key-delete=a&key-archive=d&ai_model=m")
                .await
                .0,
            303
        );
        assert!(w.get("/").await.2.contains("&#34;a&#34;:&#34;delete&#34;"));
        let (status, _, text) = w.post("/settings", "key-delete=j").await;
        assert!(status == 200 && text.contains("j is used for both"));
        assert_eq!(
            w.home.person("alex").unwrap().settings().unwrap().keys["delete"],
            ["a"]
        );
    }
}
