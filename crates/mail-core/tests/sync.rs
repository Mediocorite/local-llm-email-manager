//! Sync, actions and sending against the fake Gmail.

mod fake;

use fake::Fake;
use mail_core::{
    Home, PersonDir, Query, Store,
    actions::Change,
    auth::{self, Client},
    compose::Draft,
    gmail::Endpoints,
    sync::Syncer,
};

struct Setup {
    gmail: Fake,
    dir: PersonDir,
    ends: Endpoints,
    _tmp: tempfile::TempDir,
}

impl Setup {
    async fn new(mails: usize) -> Self {
        let gmail = Fake::new();
        for i in 0..mails {
            gmail.add(&format!("mail{i}"), &["INBOX", "UNREAD"]);
        }
        let ends = Endpoints::fake(gmail.serve(0).await);
        let tmp = tempfile::tempdir().unwrap();
        let dir = Home::at(tmp.path().join("home"))
            .unwrap()
            .add_person("alex")
            .unwrap();
        let email = sign_in(&dir, &ends).await.unwrap();
        assert_eq!(email, "alex@demo.example");
        Self {
            gmail,
            dir,
            ends,
            _tmp: tmp,
        }
    }

    fn syncer(&self) -> Syncer {
        Syncer::new(&self.dir, Client::fake(), self.ends.clone()).unwrap()
    }
}

async fn sign_in(dir: &PersonDir, ends: &Endpoints) -> anyhow::Result<String> {
    auth::sign_in(dir, Client::fake(), ends.clone(), |url| {
        let url = url.to_string();
        // Stands in for the browser: follows the fake page's redirect back to the app.
        tokio::spawn(async move { reqwest::get(url).await.unwrap() });
    })
    .await
}

async fn settle(s: &mut Syncer) {
    s.store.request_sync().unwrap();
    while s.step().await.unwrap() {}
}

fn inbox(s: &Store) -> Vec<String> {
    s.list(&Query::default(), 1000, 0)
        .unwrap()
        .into_iter()
        .map(|r| r.id)
        .collect()
}

fn folder(name: &str) -> Query {
    Query {
        folder: name.into(),
        ..Default::default()
    }
}

#[tokio::test]
async fn first_sync_then_changes() {
    let t = Setup::new(35).await;
    let mut s = t.syncer();
    settle(&mut s).await;
    let ids = inbox(&s.store);
    assert_eq!(ids.len(), 35);
    let newest = s.store.mail(&ids[0]).unwrap().unwrap();
    assert_eq!(
        (newest.row.subject.as_str(), newest.body.as_str()),
        ("mail34", "Body of mail34")
    );
    assert!(t.dir.raw_file(&ids[0]).unwrap().exists());

    // Changes made elsewhere arrive, including a new email that is gone again before we look.
    let new = t.gmail.add("fresh", &["INBOX"]);
    let brief = t.gmail.add("brief", &["INBOX"]);
    t.gmail.delete(&brief);
    t.gmail.label(&ids[1], &["Label_1"], &["INBOX", "UNREAD"]);
    t.gmail.delete(&ids[2]);
    settle(&mut s).await;
    let now = inbox(&s.store);
    assert_eq!(now[0], new);
    assert_eq!(now.len(), 34);
    assert!(!s.store.has(&ids[2]).unwrap() && !t.dir.raw_file(&ids[2]).unwrap().exists());
    assert_eq!(s.store.list(&folder("Label_1"), 10, 0).unwrap().len(), 1);
    assert_eq!(
        s.store
            .folders()
            .unwrap()
            .iter()
            .find(|f| f.id == "INBOX")
            .unwrap()
            .unread,
        33
    );
}

#[tokio::test]
async fn first_sync_resumes_after_interruption() {
    let t = Setup::new(60).await;
    let mut s = t.syncer();
    assert!(s.step().await.unwrap());
    let before = inbox(&s.store).len();
    assert!(before > 0 && before < 60);
    drop(s);
    let mut s = t.syncer();
    settle(&mut s).await;
    assert_eq!(inbox(&s.store).len(), 60);
    let downloads = t
        .gmail
        .0
        .lock()
        .unwrap()
        .calls
        .iter()
        .filter(|c| c.starts_with("/message/"))
        .count();
    assert_eq!(downloads, 60, "nothing is downloaded twice");
}

#[tokio::test]
async fn actions_reach_gmail_and_undo_restores_exactly() {
    let t = Setup::new(4).await;
    let mut s = t.syncer();
    settle(&mut s).await;
    let ids = inbox(&s.store);
    s.store.apply(&ids[..1], Change::Archive).unwrap();
    // A mixed selection: the first email is already out of the inbox.
    assert_eq!(
        s.store.apply(&ids[..2], Change::Trash).unwrap().unwrap(),
        "2 emails moved to trash"
    );
    assert_eq!(inbox(&s.store).len(), 2);
    assert_eq!(s.store.list(&folder("TRASH"), 10, 0).unwrap().len(), 2);
    settle(&mut s).await;
    assert_eq!(t.gmail.labels(&ids[1]), ["TRASH", "UNREAD"]);

    s.store.undo().unwrap();
    settle(&mut s).await;
    assert_eq!(t.gmail.labels(&ids[0]), ["UNREAD"]);
    assert_eq!(t.gmail.labels(&ids[1]), ["INBOX", "UNREAD"]);
    s.store.undo().unwrap();
    settle(&mut s).await;
    assert_eq!(t.gmail.labels(&ids[0]), ["INBOX", "UNREAD"]);
    assert_eq!(s.store.undo().unwrap(), None);
    assert_eq!(inbox(&s.store), ids);
}

#[tokio::test]
async fn unsent_local_changes_survive_remote_ones() {
    let t = Setup::new(2).await;
    let mut s = t.syncer();
    settle(&mut s).await;
    let ids = inbox(&s.store);
    s.store.apply(&ids[..1], Change::Flag).unwrap();
    t.gmail.label(&ids[0], &[], &["UNREAD"]);
    t.gmail.fail_next("/batchModify", 503, 5);
    s.store.request_sync().unwrap();
    assert!(s.step().await.is_err());
    assert!(s.store.list(&Query::default(), 1, 0).unwrap()[0].flagged);
    settle(&mut s).await;
    let row = &s.store.list(&Query::default(), 1, 0).unwrap()[0];
    assert!(row.flagged && !row.unread);
    assert_eq!(t.gmail.labels(&ids[0]), ["INBOX", "STARRED"]);
}

#[tokio::test]
async fn an_email_gone_from_gmail_does_not_block_others() {
    let t = Setup::new(64).await;
    let mut s = t.syncer();
    settle(&mut s).await;
    let ids = inbox(&s.store);
    t.gmail.delete(&ids[0]);
    s.store.apply(&ids, Change::Read).unwrap();
    settle(&mut s).await;
    assert_eq!(t.gmail.labels(&ids[1]), ["INBOX"]);
    assert_eq!(t.gmail.labels(&ids[63]), ["INBOX"]);
    assert_eq!(inbox(&s.store).len(), 63);
    let calls = t
        .gmail
        .0
        .lock()
        .unwrap()
        .calls
        .iter()
        .filter(|c| *c == "/batchModify")
        .count();
    assert!(calls <= 13, "{calls} requests to skip one email");
}

#[tokio::test]
async fn expired_history_compares_everything() {
    let t = Setup::new(30).await;
    let mut s = t.syncer();
    settle(&mut s).await;
    let ids = inbox(&s.store);
    t.gmail.delete(&ids[0]);
    t.gmail.label(&ids[1], &["STARRED"], &["INBOX"]);
    let new = t.gmail.add("later", &["INBOX"]);
    t.gmail.expire_history();
    settle(&mut s).await;
    settle(&mut s).await;
    assert!(!s.store.has(&ids[0]).unwrap());
    assert!(s.store.has(&new).unwrap());
    assert_eq!(
        s.store.list(&folder("STARRED"), 9, 0).unwrap()[0].id,
        ids[1]
    );
    assert_eq!(inbox(&s.store).len(), 29);
}

#[tokio::test]
async fn failures_and_bad_lists_erase_nothing() {
    let t = Setup::new(30).await;
    let mut s = t.syncer();
    settle(&mut s).await;
    let ids = inbox(&s.store);

    // A list that fails halfway.
    t.gmail.expire_history();
    s.store.request_sync().unwrap();
    s.step().await.unwrap();
    t.gmail.fail_next("/list", 400, 1);
    assert!(s.step().await.is_err());
    assert_eq!(inbox(&s.store).len(), 30);

    // A list that wrongly leaves out an email that still exists.
    t.gmail
        .0
        .lock()
        .unwrap()
        .hide_from_list
        .insert(ids[3].clone());
    assert!(
        s.step()
            .await
            .unwrap_err()
            .to_string()
            .contains("nothing was erased")
    );
    assert_eq!(inbox(&s.store).len(), 30);

    // An expired sign-in.
    t.gmail.0.lock().unwrap().hide_from_list.clear();
    t.gmail.fail_next("/profile", 401, 2);
    assert!(s.step().await.is_err());
    assert_eq!(inbox(&s.store).len(), 30);
    settle(&mut s).await;
    assert_eq!(inbox(&s.store).len(), 30);
}

#[tokio::test]
async fn large_erase_needs_approval() {
    let t = Setup::new(60).await;
    let mut s = t.syncer();
    settle(&mut s).await;
    let ids = inbox(&s.store);
    for id in &ids[..40] {
        t.gmail.delete(id);
    }
    t.gmail.expire_history();
    settle(&mut s).await;
    settle(&mut s).await;
    assert_eq!(s.store.status().unwrap().erase_pending, Some(40));
    assert_eq!(inbox(&s.store).len(), 60);
    s.store.approve_erase().unwrap();
    settle(&mut s).await;
    assert_eq!(inbox(&s.store).len(), 20);
    assert_eq!(s.store.status().unwrap().erase_pending, None);
}

#[tokio::test]
async fn another_account_is_refused() {
    let t = Setup::new(3).await;
    let mut s = t.syncer();
    settle(&mut s).await;
    t.gmail.0.lock().unwrap().email = "other@demo.example".into();
    assert!(
        sign_in(&t.dir, &t.ends)
            .await
            .unwrap_err()
            .to_string()
            .contains("belongs to")
    );
    s.store.set_meta("full_needed", "1").unwrap();
    assert!(s.step().await.is_err());
    assert_eq!(inbox(&s.store).len(), 3);
}

#[tokio::test]
async fn replies_go_out_once_in_their_thread() {
    let t = Setup::new(1).await;
    let mut s = t.syncer();
    settle(&mut s).await;
    let id = inbox(&s.store)[0].clone();
    let mail = s.store.mail(&id).unwrap().unwrap();
    let mut draft = Draft::reply(&mail, "alex@demo.example", true);
    assert_eq!(
        (draft.to.as_str(), draft.cc.as_str()),
        ("Sender <sender@list.example>", "")
    );
    draft.body = format!("Thanks — é\n{}", draft.body);
    draft.bcc = "hidden@demo.example".into();
    s.store.send(&draft).unwrap();
    settle(&mut s).await;
    let sent = t.gmail.0.lock().unwrap().sent.clone();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].1.as_deref(), Some(id.as_str()));
    let p = mail_core::parse::parse(&sent[0].0);
    assert_eq!(p.subject, "Re: mail0");
    assert_eq!(p.references, ["mail0@list.example"]);
    assert!(
        p.body.starts_with("Thanks — é") && p.body.contains("> Body of mail0"),
        "{}",
        p.body
    );
    assert!(String::from_utf8_lossy(&sent[0].0).contains("hidden@demo.example"));
    assert!(s.store.outbox().unwrap().is_empty());
    assert_eq!(s.store.list(&folder("SENT"), 9, 0).unwrap().len(), 1);
}

#[tokio::test]
async fn uncertain_sends_are_never_repeated() {
    let t = Setup::new(1).await;
    let mut s = t.syncer();
    settle(&mut s).await;
    let draft = |subject: &str| Draft {
        to: "x@demo.example".into(),
        subject: subject.into(),
        body: "hi".into(),
        ..Default::default()
    };

    // Refused for sure: kept as failed, and the user can retry.
    s.store.send(&draft("refused")).unwrap();
    t.gmail.fail_next("/send", 400, 1);
    settle(&mut s).await;
    let item = s.store.outbox().unwrap().remove(0);
    assert_eq!(item.state, "failed");
    assert!(s.store.outbox_retry(item.seq).unwrap());
    settle(&mut s).await;
    assert_eq!(t.gmail.0.lock().unwrap().sent.len(), 1);

    // Asked to slow down: stays queued for later.
    s.store.send(&draft("busy")).unwrap();
    t.gmail.fail_next("/send", 429, 1);
    assert!(s.step().await.is_err());
    let item = s.store.outbox().unwrap().remove(0);
    assert_eq!(item.state, "queued");
    s.store.outbox_discard(item.seq).unwrap();

    // The app dies while sending: the next start does not send again.
    s.store.send(&draft("crash")).unwrap();
    t.gmail.fail_next("/send", 500, 1);
    settle(&mut s).await;
    assert_eq!(s.store.outbox().unwrap()[0].state, "uncertain");
    for _ in 0..3 {
        settle(&mut s).await;
    }
    assert_eq!(t.gmail.0.lock().unwrap().sent.len(), 1);
    let seq = s.store.outbox().unwrap()[0].seq;
    s.store.outbox_discard(seq).unwrap();

    // It did arrive although the answer was lost: the warning clears itself.
    s.store.send(&draft("arrived")).unwrap();
    t.gmail.0.lock().unwrap().break_send = true;
    settle(&mut s).await;
    settle(&mut s).await;
    assert_eq!(t.gmail.0.lock().unwrap().sent.len(), 2);
    assert!(s.store.outbox().unwrap().is_empty());
}

#[tokio::test]
async fn forwards_keep_attachments() {
    let t = Setup::new(0).await;
    let raw = "From: a@b.example\r\nTo: alex@demo.example\r\nSubject: File\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=q\r\n\r\n--q\r\nContent-Type: text/plain\r\n\r\nSee file\r\n--q\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=\"a b.pdf\"\r\nContent-Transfer-Encoding: base64\r\n\r\nAAEC/w==\r\n--q--\r\n";
    let id = t.gmail.add_raw(raw.into(), &["INBOX"]);
    let mut s = t.syncer();
    settle(&mut s).await;
    let mut draft = Draft::forward(&s.store.mail(&id).unwrap().unwrap());
    assert!(s.store.send(&draft).is_err(), "needs a recipient");
    draft.to = "c@d.example".into();
    s.store.send(&draft).unwrap();
    settle(&mut s).await;
    let sent = t.gmail.0.lock().unwrap().sent[0].0.clone();
    let files = mail_core::parse::attachments(&sent);
    assert_eq!(
        (files[0].info.name.as_str(), files[0].bytes.as_slice()),
        ("a b.pdf", &[0u8, 1, 2, 255][..])
    );
}

#[tokio::test]
async fn search_and_subscriptions() {
    let t = Setup::new(0).await;
    let news = |n: u32, unsub: &str| {
        format!("From: News <News@List.example>\r\nTo: alex@demo.example\r\nSubject: Issue {n} café\r\n{unsub}\r\nHello \"reader\" number{n}\r\n").into_bytes()
    };
    let header = "List-Unsubscribe: <mailto:leave@list.example?subject=bye>\r\n";
    t.gmail.add_raw(news(1, header), &["INBOX", "UNREAD"]);
    let kept = t.gmail.add_raw(news(2, header), &["INBOX", "STARRED"]);
    let receipt = t.gmail.add_raw(news(3, ""), &["INBOX"]);
    t.gmail.add_raw(news(4, header), &["SPAM"]);
    let mut s = t.syncer();
    settle(&mut s).await;

    let find = |s: &Store, text: &str| {
        s.list(
            &Query {
                search: text.into(),
                ..Default::default()
            },
            10,
            0,
        )
        .unwrap()
        .len()
    };
    assert_eq!(find(&s.store, "cafe"), 3);
    assert_eq!(find(&s.store, "from:news number1"), 1);
    assert_eq!(find(&s.store, "is:unread"), 1);
    assert_eq!(find(&s.store, "subject:hello"), 0);
    // Things that mean something to the search engine must not break it.
    for odd in ["\"", "AND OR", "a:b:c", "*", "(", "from:", "-x", "'; DROP"] {
        find(&s.store, odd);
    }

    let subs = s.store.subscriptions().unwrap();
    assert_eq!(
        (
            subs.len(),
            subs[0].total,
            subs[0].unread,
            subs[0].deletable()
        ),
        (1, 2, 1, 1)
    );
    mail_core::unsub::unsubscribe(&mut s.store, "news@list.example")
        .await
        .unwrap();
    s.store.delete_all_from("news@list.example").unwrap();
    settle(&mut s).await;
    let sent = t.gmail.0.lock().unwrap().sent[0].0.clone();
    let p = mail_core::parse::parse(&sent);
    assert_eq!(
        (p.to[0].addr.as_str(), p.subject.as_str()),
        ("leave@list.example", "bye")
    );
    let left = inbox(&s.store);
    assert!(left.contains(&kept) && left.contains(&receipt) && left.len() == 2);
    assert!(s.store.subscriptions().unwrap()[0].unsubscribed);
}

#[tokio::test]
async fn neighbours_follow_the_list() {
    let t = Setup::new(5).await;
    let mut s = t.syncer();
    settle(&mut s).await;
    for oldest_first in [false, true] {
        let q = Query {
            oldest_first,
            ..Default::default()
        };
        let ids: Vec<_> = s
            .store
            .list(&q, 9, 0)
            .unwrap()
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(
            s.store.neighbours(&q, &ids[2]).unwrap(),
            (Some(ids[1].clone()), Some(ids[3].clone()))
        );
        assert_eq!(s.store.neighbours(&q, &ids[0]).unwrap().0, None);
        assert_eq!(s.store.neighbours(&q, &ids[4]).unwrap().1, None);
    }
}

#[test]
fn people_are_separate() {
    let tmp = tempfile::tempdir().unwrap();
    let home = Home::at(tmp.path()).unwrap();
    let (a, b) = (
        home.add_person("alex").unwrap(),
        home.add_person("mina").unwrap(),
    );
    mail_core::demo::fill(&a).unwrap();
    assert!(Store::open(&a).unwrap().status().unwrap().stored > 100);
    assert_eq!(Store::open(&b).unwrap().status().unwrap().stored, 0);
    home.allow_login("alex", "Alex@Login.example").unwrap();
    assert!(home.allow_login("mina", "alex@login.example").is_err());
    assert_eq!(
        home.person_for_login("alex@login.example")
            .unwrap()
            .as_deref(),
        Some("alex")
    );
    assert_eq!(home.person_for_login("who@login.example").unwrap(), None);
    assert!(home.person("../x").is_err());
    // Only one holder at a time.
    let held = a.try_lock("sync").unwrap();
    assert!(
        held.is_some()
            && a.try_lock("sync").unwrap().is_none()
            && b.try_lock("sync").unwrap().is_some()
    );
}
