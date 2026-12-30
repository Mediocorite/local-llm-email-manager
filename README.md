# Local email manager

A private Gmail client that runs on your own computer. It keeps a full local copy of your mail and has two front ends: a terminal app with NeoMutt keys, and a web app that works on a phone over Tailscale.

- Reads, searches, archives, deletes, flags, writes, replies and forwards. Every action shows at once and reaches Gmail in the background.
- Lists mailing lists by sender, with Unsubscribe and Unsubscribe + delete all.
- Shows text only. Remote images are never loaded, and every email has an Open in Gmail button.
- Can sort inbox email into categories with a local Ollama model. This is off by default, and tags never move or delete mail.
- Contacts Google, the unsubscribe addresses you choose, and nothing else.

Deleting means Gmail's trash. The permission it asks Google for cannot permanently delete mail.

## Try it without Google

You need [Rust](https://rustup.rs) 1.89 or newer and a C compiler.

```bash
cargo run -p mail-tui -- --demo
```

```bash
cargo run -p mail-web -- --demo
```

The second one opens at `http://localhost:8484`. Both use invented email in a temporary folder.

## Set up

### 1. Install

```bash
cargo install --locked --path crates/mail-tui
```

```bash
cargo install --locked --path crates/mail-web
```

### 2. Create your Google client

Google only lets registered apps read Gmail, so you register your own private one. Google's Personal mode is made for this: only your account can use the app, it needs no review, and the sign-in does not expire every 7 days.

1. Open the [Personal mode page](https://console.cloud.google.com/auth/overview/personal) with the Google account whose mail you want.
2. Let it create a new project, choose **Desktop app**, agree to the terms and press **Continue**.
3. Press **Download JSON** before closing the box. Google shows the secret only once.
4. Open the [Gmail API page](https://console.cloud.google.com/apis/enableflow;apiid=gmail.googleapis.com), select the new project and press **Enable**.

### 3. Sign in

```bash
mail-tui signin --client PATH_TO_THE_JSON_FILE
```

Your browser opens. Choose the same Google account and allow the Gmail permission. `client_user_mismatch` means you picked a different account. After that, delete the downloaded JSON file, because the app keeps a private copy.

### 4. Start

```bash
mail-tui
```

The first download is slow because Gmail limits it to about 100 emails a minute. Ten thousand emails take about two hours. Newest mail comes first, you can use the app meanwhile, and it continues where it stopped.

### 5. Phone

Your phone and computer must be in the same Tailscale network.

```bash
mail-tui allow YOUR_TAILSCALE_LOGIN
```

```bash
mail-web install-service
```

```bash
sudo tailscale serve --bg 8484
```

The first time, Tailscale may print a link asking you to turn on HTTPS for your network. Open it, agree, and run the command again if it stopped.

Open the `https://....ts.net` address that the last command prints, and add it to your home screen. The computer has to be on. Do not use `tailscale funnel`, which is for public sites.

## Keys

Press `?` in either app for all keys. Change them in Settings (`,`).

| Key | Action | Key | Action |
|---|---|---|---|
| `j` `k` | next, previous | `m` | new message |
| `enter` | open | `r` `g` `f` | reply, reply to all, forward |
| `d` `u` | delete, undo | `c` | change folder |
| `a` | archive | `/` | search |
| `t` `T` | tag one, tag all | `S` | subscriptions |
| `N` `F` | read or unread, flag | `O` | open in Gmail |

Search understands words, `"phrases"`, `from:`, `to:`, `subject:`, `body:`, `is:unread`, `is:flagged` and `has:attachment`.

## More than one person

Each person has their own folder, database and Google sign-in. **This does not work yet with a Personal mode client** (I-17 in [ISSUES.md](ISSUES.md)), so do not sign in a second person for now.

```bash
mail-tui signin --person mina
```

```bash
mail-tui allow --person mina THEIR_TAILSCALE_LOGIN
```

## Your data

Everything is in `local-llm-email-manager` inside your system's data folder (`$XDG_DATA_HOME` or `~/.local/share` on Linux). Set `MAIL_HOME` to use another place.

| File | What it is |
|---|---|
| `people/NAME/raw/` | every email in its original form |
| `people/NAME/mail.db` | the index used by the apps |
| `people/NAME/token.json` | your Google sign-in; treat it like a password |
| `people/NAME/settings.json` | your settings |

To back up, close both apps and copy the folder to an encrypted place. If you use the service, stop it first:

```bash
systemctl --user stop mail-web
```

To cut off access, remove the app at [myaccount.google.com/connections](https://myaccount.google.com/connections).

## Working on it

`crates/mail-core` holds storage, sync and every action. `crates/mail-tui` and `crates/mail-web` are the two front ends. See [PLAN.md](PLAN.md), [DECISIONS.md](DECISIONS.md) and [ISSUES.md](ISSUES.md).

```bash
cargo test --workspace
```

The tests use a fake Gmail server. To use the apps against it, run `cargo run -p mail-core --example fake_gmail` and set `MAIL_FAKE_GMAIL_PORT=8499` and a temporary `MAIL_HOME` for the apps.
