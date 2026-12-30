<!-- Hard cap 50 lines. Overwrite fields, don't append. -->
# PROGRESS

## Status
v1 is on `master`. It is signed in to real Gmail and the whole mailbox (about 7,200 emails) downloaded without errors. Mail actions, unsubscribe and phone access are not confirmed against the real services yet.

## Current milestone
The open "Check with the user" steps of M2 to M5 (PLAN.md section 5).

## Next action
Work through "To finish v1" below, top to bottom.

## To finish v1 (user, with Claude fixing what breaks)
1. Compare the newest inbox emails with Gmail, including read state, and open a marketing email to judge the text.
2. On one unimportant email try `a`, `u`, `d`, checking Gmail each time. Send yourself one test email.
3. Delete the downloaded client JSON file; the app keeps its own copy.
4. Phone: turn on Tailscale, then `mail-tui allow LOGIN`, `mail-web install-service`, `sudo tailscale serve --bg 8484` (README.md, step 5). Check "Open in Gmail" there.
5. Unsubscribe from two or three real senders before any bulk use.
6. Make a first backup (README.md, "Your data").

## After v1 (order not decided)
PLAN.md section 7: job email extraction, AI categories, second person, drafts, conversations, app name.

## Blockers
None. Open problems are in ISSUES.md.

## Recent sessions
| Date | What changed | Next step |
|---|---|---|
| 2026-12-25 | Planned the Rust rewrite with the user; wrote PLAN.md and DECISIONS.md | User confirms the plan |
| 2026-12-25 | Built the core, terminal app, web app, subscriptions and AI sorting; removed the Python app | User signs in to Google |
| 2026-12-31 | Installed the apps; user signed in through Google's Personal mode; full download done; merged to `master` | Finish the v1 checks |
