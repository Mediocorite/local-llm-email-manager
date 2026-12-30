//! An invented mailbox for trying the app without Google. Every name and address is made up.

use crate::{home::PersonDir, now_ms, parse, store::Store};
use anyhow::Result;
use mail_builder::MessageBuilder;

const DAY: i64 = 24 * 3600 * 1000;
pub const EMAIL: &str = "alex@demo.example";

struct Demo {
    days: f64,
    from: (&'static str, &'static str),
    subject: &'static str,
    html: &'static str,
    labels: &'static [&'static str],
    category: &'static str,
    unsub: Option<&'static str>,
}

const MAILS: &[Demo] = &[
    Demo {
        days: 0.02,
        from: ("Lumen Bank", "alerts@lumenbank.example"),
        subject: "New sign-in from a phone",
        html: "<p>Hi Alex,</p><p>Your account was opened on a new phone. If this was you, there is nothing to do.</p><p><a href='https://lumenbank.example/security'>Check recent activity</a></p>",
        labels: &["INBOX", "UNREAD"],
        category: "Security",
        unsub: None,
    },
    Demo {
        days: 0.05,
        from: ("Trackline", "bot@trackline.example"),
        subject: "[ENG-412] Keyboard navigation spec assigned to you",
        html: "<p>Priya assigned <b>ENG-412</b> to you.</p><ul><li>Priority: High</li><li>Due: Friday</li></ul><p><a href='https://trackline.example/ENG-412'>Open issue</a></p>",
        labels: &["INBOX", "UNREAD", "Label_1"],
        category: "Work",
        unsub: None,
    },
    Demo {
        days: 0.1,
        from: ("Cloudpost", "billing@cloudpost.example"),
        subject: "Invoice INV-2093 is ready",
        html: "<p>Your invoice for December is ready.</p><table><tr><td>Total</td><td>$24.00</td></tr></table><p>The PDF is attached.</p>",
        labels: &["INBOX", "UNREAD"],
        category: "Finance",
        unsub: None,
    },
    Demo {
        days: 0.2,
        from: ("Northern Air", "checkin@northernair.example"),
        subject: "Check-in is open for your flight tomorrow",
        html: "<p>Flight NA 204 leaves tomorrow at 09:40.</p><p><a href='https://northernair.example/checkin?ref=DEMO'>Check in now</a></p>",
        labels: &["INBOX", "UNREAD", "STARRED"],
        category: "Urgent",
        unsub: None,
    },
    Demo {
        days: 1.0,
        from: ("Clara Rodriguez", "clara@studio.example"),
        subject: "Re: Architecture review and retry policy",
        html: "<p>Looks good to me. Two small things:</p><ol><li>Cap the retries at five.</li><li>Log the final failure.</li></ol><p>Shall we talk on Monday?</p><p>Clara</p>",
        labels: &["INBOX", "Label_1"],
        category: "Work",
        unsub: None,
    },
    Demo {
        days: 2.1,
        from: ("Daily Deals", "offers@dailydeals.example"),
        subject: "Last chance: 40% off everything",
        html: "<div style='display:none'>Hidden preview text</div><h1>40% off</h1><p>Only today. <a href='https://dailydeals.example/sale?utm=abc'>Shop the sale</a></p><p><a href='https://dailydeals.example/x'><img src='https://dailydeals.example/pixel.gif'></a></p>",
        labels: &["INBOX", "UNREAD"],
        category: "Other",
        unsub: Some("https"),
    },
    Demo {
        days: 3.3,
        from: ("Codehost", "noreply@codehost.example"),
        subject: "A new SSH key was added to your account",
        html: "<p>The key <code>laptop</code> was added. If this was not you, remove it now.</p>",
        labels: &["INBOX"],
        category: "Security",
        unsub: None,
    },
    Demo {
        days: 6.0,
        from: ("Notes Weekly", "digest@notesweekly.example"),
        subject: "Your weekly digest: 4 updates",
        html: "<h2>This week</h2><ul><li>Roadmap was edited</li><li>3 new comments</li></ul>",
        labels: &["INBOX"],
        category: "Other",
        unsub: Some("mailto"),
    },
    Demo {
        days: 9.0,
        from: ("Daily Deals", "offers@dailydeals.example"),
        subject: "Weekend flash sale",
        html: "<p>Two days only.</p>",
        labels: &["INBOX", "UNREAD"],
        category: "Other",
        unsub: Some("https"),
    },
    Demo {
        days: 12.0,
        from: ("Jobs Board", "alerts@jobsboard.example"),
        subject: "5 new jobs for \"rust developer\"",
        html: "<p>Platform engineer, Fjord Labs</p><p>Backend developer, Tern Systems</p>",
        labels: &["INBOX"],
        category: "Work",
        unsub: Some("page"),
    },
    Demo {
        days: 20.0,
        from: ("Daily Deals", "offers@dailydeals.example"),
        subject: "We miss you",
        html: "<p>Here is a coupon.</p>",
        labels: &["UNREAD"],
        category: "Other",
        unsub: Some("https"),
    },
    Demo {
        days: 33.0,
        from: ("Daily Deals", "offers@dailydeals.example"),
        subject: "Your order 1182 has shipped",
        html: "<p>Your parcel is on its way.</p>",
        labels: &["INBOX"],
        category: "Finance",
        unsub: None,
    },
    Demo {
        days: 40.0,
        from: ("Alex", EMAIL),
        subject: "Architecture review and retry policy",
        html: "<p>Hi Clara, could you look at the retry policy?</p>",
        labels: &["SENT"],
        category: "",
        unsub: None,
    },
    Demo {
        days: 370.0,
        from: ("Mina Park", "mina@studio.example"),
        subject: "Photos from the workshop",
        html: "<p>Here are the photos. It was a lovely day.</p>",
        labels: &["INBOX"],
        category: "Other",
        unsub: None,
    },
    Demo {
        days: 4.0,
        from: ("Prize Desk", "win@prizes.example"),
        subject: "You won!!!",
        html: "<p>Send your details.</p>",
        labels: &["SPAM", "UNREAD"],
        category: "",
        unsub: Some("https"),
    },
];

/// Fills an empty mailbox. Older filler email makes scrolling and paging real.
pub fn fill(dir: &PersonDir) -> Result<()> {
    let mut store = Store::open(dir)?;
    if store.count("SELECT count(*) FROM messages")? > 0 {
        return Ok(());
    }
    let now = now_ms();
    for (i, d) in MAILS.iter().enumerate() {
        let domain = d.from.1.rsplit('@').next().unwrap_or("demo.example");
        let mut m = MessageBuilder::new()
            .message_id(format!("{i}@{domain}"))
            .from(d.from)
            .to(if d.labels.contains(&"SENT") {
                ("Clara Rodriguez", "clara@studio.example")
            } else {
                ("Alex", EMAIL)
            })
            .subject(d.subject)
            .html_body(d.html);
        if let Some(kind) = d.unsub {
            let value = match kind {
                "https" => format!("<https://{domain}/unsubscribe?u=1>"),
                "mailto" => format!("<mailto:leave@{domain}?subject=unsubscribe>"),
                _ => format!("<https://{domain}/preferences>"),
            };
            m = m.header(
                "List-Unsubscribe",
                mail_builder::headers::raw::Raw::new(value),
            );
            if kind == "https" {
                m = m.header(
                    "List-Unsubscribe-Post",
                    mail_builder::headers::raw::Raw::new("List-Unsubscribe=One-Click"),
                );
            }
        }
        if d.subject.starts_with("Invoice") {
            m = m.attachment(
                "application/pdf",
                "INV-2093.pdf",
                b"%PDF-1.4 demo".as_slice(),
            );
        }
        if d.subject.starts_with("Photos") {
            m = m.attachment("image/jpeg", "workshop.jpg", vec![0u8; 40_000]);
        }
        save(
            &mut store,
            i,
            now - (d.days * DAY as f64) as i64,
            d.labels,
            &m.write_to_vec()?,
            d.category,
        )?;
    }
    for i in 0..120usize {
        let raw = MessageBuilder::new()
            .message_id(format!("n{i}@townnews.example"))
            .from(("Town News", "hello@townnews.example"))
            .to(("Alex", EMAIL))
            .subject(format!("Town News, issue {}", 120 - i))
            .header("List-Unsubscribe", mail_builder::headers::raw::Raw::new("<mailto:leave@townnews.example>"))
            .text_body("Roadworks on Mill Street.\n\nThe library opens late on Thursdays: https://townnews.example/library")
            .write_to_vec()?;
        let labels: &[&str] = if i % 5 == 0 {
            &["INBOX", "UNREAD"]
        } else {
            &["INBOX"]
        };
        save(
            &mut store,
            1000 + i,
            now - (8 + 3 * i as i64) * DAY,
            labels,
            &raw,
            "Other",
        )?;
    }
    store.set_labels(&[
        ("Label_1".into(), "Projects".into(), "user".into()),
        ("Label_2".into(), "Travel".into(), "user".into()),
    ])?;
    store.set_meta("email", EMAIL)?;
    store.set_meta("history_id", "1")?;
    store.set_meta("last_sync", &now.to_string())?;
    store.set_meta("demo", "1")
}

fn save(
    store: &mut Store,
    i: usize,
    date: i64,
    labels: &[&str],
    raw: &[u8],
    category: &str,
) -> Result<()> {
    let id = format!("{:016x}", 0x1900_0000_0000_0000u64 + i as u64);
    store.dir.write_raw(&id, raw)?;
    let labels: Vec<String> = labels.iter().map(|l| l.to_string()).collect();
    store.save_mail(&id, &id, date, &labels, &parse::parse(raw))?;
    if !category.is_empty() {
        store.set_category(&id, category)?;
    }
    Ok(())
}
