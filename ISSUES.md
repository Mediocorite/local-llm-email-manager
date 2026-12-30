# ISSUES

Problems that were not resolved while building v1, as of 2026-12-31. Remove a line when it is settled.

## Needs the user
- **I-1: mail actions are not confirmed against real Gmail.** Sign-in and the first download of about 7,200 emails worked. Archive, delete, sending and catching up after a long break were tested only against the fake Gmail in `crates/mail-core/tests/fake`.
- **I-2: never opened from a phone through Tailscale.** The login checks were tested with imitated Tailscale headers, and the layout at phone size in a desktop browser.
- **I-3: "Open in Gmail" on a phone is untested.** The Gmail app may open the inbox instead of the email (OQ-2).
- **I-4: no real unsubscribe has been made.** The request format and the safety checks are tested; real senders' servers are not. Try two or three senders before bulk use.
- **I-5: auto-start is untested for real.** `mail-web install-service` writes a service file that systemd accepts, but it has not been installed.
- **I-6: the app has no name** (OQ-1). It shows "Mail", set in `APP_NAME` in `crates/mail-core/src/lib.rs` and in `crates/mail-web/static/app.webmanifest`.

## Limits that cannot be fixed here
- **I-7: the first download is slow.** Gmail charges 60 units per original email and allows 6000 a minute, so about 100 emails a minute at best. 50,000 emails take around 9 hours. IMAP would be faster but was not chosen (ADR-002).
- **I-8: a send can stay uncertain.** If Gmail's answer is lost, the app cannot know whether the email went out. It clears the warning if the email later appears in Sent. That relies on Gmail keeping the message id, which is unconfirmed.

## Known gaps
- **I-9: AI sorting makes mistakes.** `qwen3:4b` matched 12 of 14 expected tags on invented email. It tagged a flight check-in as Security and a digest as Work. The category list is still the mockup's (OQ-3). The first answer after a restart can take over a minute while the model loads.
- **I-10: drafts are not saved.** Closing a half-written email loses it. Gmail drafts can be read but not edited here.
- **I-11: emails are listed one by one**, not grouped into conversations.
- **I-12: some HTML email reads poorly as text**, mainly tables with many columns.
- **I-13: unsubscribe does not check the email's signature.** A forged email that Gmail did not mark as spam could make you contact its server. Only public HTTPS servers are contacted, and only after you press Unsubscribe.
- **I-14: `;` (tag-prefix) from NeoMutt is missing.** Actions always apply to tagged emails when there are any.
- **I-16: old commits still hold the Python app.** They contain an example settings file but, by its field names, no filled-in secrets. The full history was not searched.
- **I-17: a second person cannot sign in with a Personal mode client.** Google limits such a client to the account that made it, and the app keeps one client file for everyone. Signing in a second person with their own file would replace the first one and break the first person's sync. Fix: keep one client file per person.
