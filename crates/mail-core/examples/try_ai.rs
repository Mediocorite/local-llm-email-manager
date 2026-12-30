//! Tags the demo mailbox with a real Ollama model and compares with the expected tags.

use mail_core::{Home, Query, Store, ai, demo};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let model = std::env::args()
        .nth(1)
        .unwrap_or_else(|| mail_core::Settings::default().ai_model);
    let tmp = tempfile::tempdir()?;
    let dir = Home::at(tmp.path())?.add_person("demo")?;
    demo::fill(&dir)?;
    let store = Store::open(&dir)?;
    let http = reqwest::Client::new();
    let (mut right, mut all) = (0, 0);
    for row in store.list(&Query::default(), 14, 0)? {
        let mail = store.mail(&row.id)?.expect("listed");
        let started = std::time::Instant::now();
        let got = ai::tag(
            &http,
            &ai::ollama(),
            &model,
            &row.from.full(),
            &row.subject,
            &mail.body,
        )
        .await?;
        let want = row.category.unwrap_or_default();
        all += 1;
        right += (got == want) as u32;
        println!(
            "{:>5.1}s  {got:<9} expected {want:<9} {}",
            started.elapsed().as_secs_f32(),
            row.subject
        );
    }
    println!("{right} of {all} as expected with {model}");
    Ok(())
}
