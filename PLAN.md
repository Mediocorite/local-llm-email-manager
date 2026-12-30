# PLAN: Rust email client for Gmail

Target: a working v1 by Tuesday 2026-12-29. The app name is undecided; "VexMail" is only the mockup name.

## 1. What v1 is

A private email client for Gmail that runs on a laptop. It has two front ends, a terminal app (TUI) and a mobile-ready web app reached over Tailscale. Both can read, search, trash, archive, flag, write and unsubscribe.

**Not in v1:** user-defined scraping hooks, job-email parsing, rich-text writing, attaching new files, HTML rendering, a chat box.

## 2. How it fits together

```
mail-tui ───────┐
                ├──▶ mail-core ──▶ one folder per person
mail-web ───────┘        │         (mail.db, raw/*.eml, Google token, settings)
   ▲                     │
   │ Tailscale Serve     └──▶ Gmail API
 phone
```

| Crate | Job | Main libraries |
|---|---|---|
| `mail-core` | Google sign-in, sync, storage, search, actions, sending, unsubscribing | `tokio`, `reqwest` (rustls), `rusqlite` (bundled SQLite), `mail-parser` |
| `mail-tui` | Terminal app | `ratatui`, `crossterm` |
| `mail-web` | Web pages for phone and desktop, plus background sync | `axum`, `askama` |

- Both apps use `mail-core` directly, so the TUI works even when the web app is not running.
- SQLite runs in WAL mode so both apps can be open together. A lock per person means only one of them syncs at a time.
- An action changes the local database at once and joins a queue. The syncer then sends it to Gmail. The screen never waits for the network.

## 3. Behaviour

### Sync
- First sync downloads all mail, newest first, and can resume after an interruption. The app is usable while it runs. Gmail's limits cap it at about 100 emails a minute.
- After that it asks Gmail what changed about every 30 seconds, using the Gmail history log.
- If the saved place in that log has expired, it runs one full comparison.
- Every email is saved in its original raw form as a `.eml` file.

### Deleting (mirror)
- Delete means Gmail's trash. Gmail empties the trash after 30 days, and the local copy goes then too.
- A local email is erased only when Gmail reports it deleted, or when a full comparison finished without errors. Failed sign-ins and failed syncs erase nothing.
- If a full comparison would erase more than 20% of local mail, it stops and asks.
- The app requests the `gmail.modify` permission, which cannot permanently delete mail.

### Reading
- Text only in both apps, with numbered links. Remote images are never loaded.
- Every email has an "Open in Gmail" button.

### Writing
- New message, reply, group reply and forward, in plain text. Replies stay in their thread. Forwards keep the original attachments.
- The TUI opens `$EDITOR`, then asks before sending. The web app uses a text box.
- A send that fails partway is shown as "may have been sent" and is never retried automatically, so nothing goes out twice.

### Subscriptions screen
- Groups mailing-list email by sender, busiest first, with total and unread counts.
- Each sender has **Unsubscribe** and **Unsubscribe + delete all**. After unsubscribing, the second button becomes **Delete all**.
- Method, in order of preference: one-click web request, unsubscribe email, open the web page.
- "Delete all" asks once with the count and only trashes email that carries an unsubscribe header, so most receipts from the same address are kept.
- Spam is skipped. One-click requests go to public HTTPS addresses only.

### Keys
- NeoMutt defaults. Where the mockups differ, NeoMutt wins: `m` new message, `c` change folder, `t` tag.
- Actions NeoMutt lacks (archive, unsubscribe, open in Gmail, sidebar, time filter) get free keys, all shown on the `?` screen.
- Each person can change keys in Settings, in either app.

### Separate people
- Each person has their own folder, database, Google sign-in and settings. No data is shared.
- The web app listens on localhost only, behind Tailscale Serve, and identifies people by the login Tailscale passes on. Unknown logins are refused.
- Requests that change anything must come from the app's own pages.

## 4. Privacy rules for this public repo
- Mail, tokens, the Google client file and settings live in the system's user data folder, never in the repo.
- Test emails are invented. No real mail, names or addresses in code, tests, screenshots or commits.
- Logs never contain email content or tokens.
- Fonts and styles ship with the app. No outside servers are contacted except Google and unsubscribe links.

## 5. Milestones

Each milestone ends with passing tests and something usable. Dates are targets.

### M1: Read-only core (Fri 25 to Sat 26)
- [x] Cargo workspace with the three crates; the Python app and `launch.ps1` removed
- [x] Per-person storage, email parsing, full-text search
- [x] Google sign-in, first sync, change sync, mirror safety rules
- [x] Tests against a fake Gmail server, including expired history and failed syncs

### M2: Read-only TUI (Sat 26)
- [x] Inbox, folders, time filter, search and reading view, following the mockup
- [x] NeoMutt keys and the `?` screen
- [ ] **Check with the user:** real inbox matches Gmail

### M3: Actions (Sun 27)
- [x] Trash, undo, archive, read/unread, flag, tagging many at once
- [x] New message, reply, group reply, forward
- [x] Key settings
- [ ] **Check with the user:** try each action on a few real emails

### M4: Subscriptions (Sun 27 to Mon 28)
- [x] Subscriptions screen, three unsubscribe methods, delete all
- [ ] **Check with the user:** unsubscribe from two or three real senders before any bulk use

### M5: Phone and web app (Mon 28)
- [x] Mockup turned into templates: inbox, reading, writing, subscriptions, settings
- [x] Tailscale login, access by unknown people refused
- [ ] Start automatically with the laptop (`mail-web install-service` is written; the user runs it)
- [ ] **Check with the user:** works on the phone, and "Open in Gmail" lands on the right email

### M6: Finish (Tue 29)
- [x] New README with setup and backup steps
- [x] Merged to `master` at the user's request

### M7: Basic AI sorting (only if time allows)
- [x] A local Ollama model tags email as Security, Finance, Work, Urgent or Other
- [x] Tags stay in the app and never move, archive or delete anything

If time runs short, cut from the bottom: M7, then web Settings, then forwarding.

## 6. What the user needs to do
1. Done: create a Google client in Personal mode and enable the Gmail API.
2. Done: sign in when the app opens Google's page.
3. Do the "Check with the user" steps above.
4. Turn on Tailscale on the phone. Needed for M5.

## 7. After v1
- **AI sorting:** agree on the categories and exactly where AI is used.
- **Hooks:** user-defined rules with a filter, the HTML elements to extract, and a destination database. Indeed and LinkedIn job alerts come first. This is also a good first Rust feature for the user to write.
- **Job pipeline:** serve job emails as JSON to the separate job pipeline project.
- **Second person:** one Google client file per person (I-17 in ISSUES.md).
- **Reading and writing:** save drafts (I-10), group emails into conversations (I-11).
- **Name:** pick one (OQ-1).
- Attaching files, more than one Gmail account per person.
