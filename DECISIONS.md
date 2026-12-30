# DECISIONS

Add rows; never rewrite old ones. To reverse a decision, add a new row that supersedes it.

| ID | Date | Decision | Why | Alternatives |
|---|---|---|---|---|
| ADR-001 | 2026-12-25 | Rewrite in Rust, in this repo, replacing the Python app | One fast core for a TUI and a web app; existing links keep working | New repo, renamed repo |
| ADR-002 | 2026-12-25 | Gmail API with the `gmail.modify` permission | Reports exactly what changed; cannot permanently delete mail | IMAP with an app password, lieer + notmuch |
| ADR-003 | 2026-12-25 | Local mail mirrors Gmail, and raw email is kept | Full local copy; deletes behave the same in both places | Keep deleted mail locally |
| ADR-004 | 2026-12-25 | One folder and database per person | A query bug cannot mix two people's mail | Shared database with an owner column |
| ADR-005 | 2026-12-25 | Runs on a laptop, reached through Tailscale | Private, free, and close to the local model | VPS, home server |
| ADR-006 | 2026-12-25 | Plain-text writing in v1 | Completes CRUD with little UI work | No writing, full compose |
| ADR-007 | 2026-12-25 | Text-only reading, with "Open in Gmail" | No tracking images and no HTML viewer to secure | Original HTML with images blocked |
| ADR-008 | 2026-12-25 | Subscriptions screen grouped by sender, user approves each unsubscribe | Clears marketing mail quickly without losing wanted mail | Per email only, automatic |
| ADR-009 | 2026-12-25 | Web pages rendered by Rust | Mockups carry over; little JavaScript | JavaScript app, WebAssembly |
| ADR-010 | 2026-12-25 | NeoMutt keys by default, changeable in Settings | Familiar and remappable | Mockup keys |
| ADR-011 | 2026-12-25 | Claude writes v1; the user learns Rust on a later project | Tuesday deadline alongside other projects | User writes it with coaching |
| ADR-012 | 2026-12-25 | Apps use `mail-core` directly, with one syncer at a time | TUI stays fast and works without the web app | TUI as a client of a server |
| ADR-013 | 2026-12-25 | Actions apply to all tagged emails, without NeoMutt's `;` prefix | Same behaviour as the web app's checkboxes | Require `;` |
| ADR-014 | 2026-12-25 | HTML email is read in one pass by our own small reader | A tree-building parser took over 4 minutes on hostile nested HTML | `scraper` / `html5ever` |
| ADR-015 | 2026-12-25 | "Delete all" keeps flagged email | A flag means the user wanted it | Trash everything |
| ADR-016 | 2026-12-25 | Time filter starts at "Any time", with calendar weeks and months | Hiding older mail by default would look like missing mail | Mockup's "This week" |
| ADR-017 | 2026-12-25 | AI sorting is off by default and uses `qwen3:4b` | The user decides where AI is used; the model was already installed and fits 4 GB | On by default, larger model |
| ADR-018 | 2026-12-31 | The Google client is created in Google's Personal mode | No review, no 7-day sign-out, no warning screen; confirmed to allow `gmail.modify` | External app set to "In production" |

## Open questions
- **OQ-1**: What is the app called? Until decided, crate names stay neutral and the display name lives in one constant.
- **OQ-2**: Does "Open in Gmail" land on the exact email on a phone? Test in M5.
- **OQ-3**: Which categories should AI sorting use? The M7 list comes from the mockup.
