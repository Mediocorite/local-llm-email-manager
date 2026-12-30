//! Runs the fake Gmail with some invented email, to try sign-in and sync without Google.
//! Start the apps with MAIL_FAKE_GMAIL_PORT set to the same port.

#[path = "../tests/fake/mod.rs"]
mod fake;

#[tokio::main]
async fn main() {
    let port: u16 = std::env::args()
        .nth(1)
        .and_then(|p| p.parse().ok())
        .unwrap_or(8499);
    let gmail = fake::Fake::new();
    for i in 0..60 {
        gmail.add(
            &format!("Invented email {i}"),
            if i % 4 == 0 {
                &["INBOX", "UNREAD"]
            } else {
                &["INBOX"]
            },
        );
    }
    println!("fake Gmail on port {}", gmail.serve(port).await);
    let mut n = 0;
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(20)).await;
        n += 1;
        gmail.add(&format!("New invented email {n}"), &["INBOX", "UNREAD"]);
    }
}
