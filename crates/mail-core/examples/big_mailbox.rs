//! Times the queries behind every screen on a large invented mailbox.

use mail_core::{Home, Query, Store, actions::Change, parse, when::TimeFilter};
use std::time::Instant;

fn main() -> anyhow::Result<()> {
    let n: usize = std::env::args()
        .nth(1)
        .and_then(|v| v.parse().ok())
        .unwrap_or(50_000);
    let tmp = tempfile::tempdir()?;
    let dir = Home::at(tmp.path())?.add_person("big")?;
    let mut s = Store::open(&dir)?;
    let t = Instant::now();
    let words = "invoice meeting travel report question update weekly offer security team"
        .split(' ')
        .collect::<Vec<_>>();
    for i in 0..n {
        let body = (0..150)
            .map(|k| words[(i * 7 + k * 3) % 10])
            .collect::<Vec<_>>()
            .join(" ");
        let unsub = if i % 2 == 0 {
            "List-Unsubscribe: <https://list.example/u>\r\n"
        } else {
            ""
        };
        let raw = format!(
            "From: Sender {0} <s{0}@list.example>\r\nTo: a@demo.example\r\nSubject: {1} number{i}\r\n{unsub}\r\n{body}\r\n",
            i % 700,
            words[i % 10]
        );
        let mut labels = vec!["CATEGORY_UPDATES".to_string()];
        if i % 3 != 0 {
            labels.push("INBOX".into());
        }
        if i % 4 == 0 {
            labels.push("UNREAD".into());
        }
        s.save_mail(
            &format!("{i:016x}"),
            "t",
            mail_core::now_ms() - i as i64 * 1_800_000,
            &labels,
            &parse::parse(raw.as_bytes()),
        )?;
    }
    println!(
        "{n} emails stored: {:.1} ms each",
        t.elapsed().as_secs_f64() * 1000.0 / n as f64
    );
    let mut time =
        |name: &str, f: &mut dyn FnMut(&mut Store) -> anyhow::Result<()>| -> anyhow::Result<()> {
            f(&mut s)?;
            let t = Instant::now();
            f(&mut s)?;
            println!("{name:<28}{:>8.1} ms", t.elapsed().as_secs_f64() * 1000.0);
            Ok(())
        };
    let q = Query::default();
    time("inbox, first 500", &mut |s| s.list(&q, 500, 0).map(drop))?;
    time("inbox count", &mut |s| s.total(&q).map(drop))?;
    time("five time filter counts", &mut |s| {
        TimeFilter::ALL.iter().try_for_each(|t| {
            s.total(&Query {
                time: *t,
                ..q.clone()
            })
            .map(drop)
        })
    })?;
    time("category counts", &mut |s| s.category_counts(&q).map(drop))?;
    time("folders", &mut |s| s.folders().map(drop))?;
    time("subscriptions", &mut |s| s.subscriptions().map(drop))?;
    time("status", &mut |s| s.status().map(drop))?;
    time("search, common word", &mut |s| {
        s.list(
            &Query {
                search: "invoice".into(),
                ..q.clone()
            },
            500,
            0,
        )
        .map(drop)
    })?;
    time("search, rare word", &mut |s| {
        s.list(
            &Query {
                search: "number4242".into(),
                ..q.clone()
            },
            500,
            0,
        )
        .map(drop)
    })?;
    let ids: Vec<String> = s.list(&q, 1000, 0)?.into_iter().map(|r| r.id).collect();
    let t = Instant::now();
    s.apply(&ids, Change::Trash)?;
    println!(
        "trash 1000                  {:>8.1} ms",
        t.elapsed().as_secs_f64() * 1000.0
    );
    println!(
        "database: {} MB",
        std::fs::metadata(dir.db_file())?.len() / 1_000_000
    );
    Ok(())
}
