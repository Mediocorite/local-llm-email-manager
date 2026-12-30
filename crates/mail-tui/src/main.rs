//! Terminal mail app, plus the commands for signing in and checking on sync.

mod app;
mod ui;

use anyhow::{Context, Result, bail};
use mail_core::{Home, Store, auth, demo, gmail::Endpoints, sync};
use std::{path::PathBuf, time::Duration};

const USAGE: &str = "\
Usage: mail-tui [COMMAND] [--person NAME]

  (no command)         open the mail app
  signin               sign in to Google (add --client FILE the first time)
  allow LOGIN          let a Tailscale login open this person's mail in the web app
  status               show the account, sync progress and problems
  sync                 sync without opening the app, until Ctrl-C
  --demo               open an invented mailbox; nothing touches Google

--person is only needed when more than one person uses this computer.";

#[derive(Default)]
struct Args {
    words: Vec<String>,
    person: Option<String>,
    client: Option<PathBuf>,
    demo: bool,
}

fn read_args() -> Result<Args> {
    let mut args = Args::default();
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--person" => args.person = Some(it.next().context("--person needs a name")?),
            "--client" => args.client = Some(it.next().context("--client needs a file")?.into()),
            "--demo" => args.demo = true,
            "-h" | "--help" | "help" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            a if a.starts_with('-') => bail!("unknown option {a}\n\n{USAGE}"),
            _ => args.words.push(a),
        }
    }
    Ok(args)
}

fn main() -> Result<()> {
    let args = read_args()?;
    if args.demo {
        let folder = tempfile::tempdir()?;
        let home = Home::at(folder.path())?;
        let dir = home.add_person("demo")?;
        demo::fill(&dir)?;
        return app::run(home, dir, true);
    }
    let home = Home::open()?;
    let person = home.choose(args.person.as_deref())?;
    let words: Vec<&str> = args.words.iter().map(String::as_str).collect();
    match words.as_slice() {
        [] => {
            let dir = home.person(&person)?;
            if !dir.signed_in() {
                bail!(
                    "{person} is not signed in yet. Run: mail-tui signin --client FILE\nTo look around first: mail-tui --demo"
                );
            }
            app::run(home, dir, false)
        }
        ["signin"] => sign_in(&home, &person, args.client),
        ["allow", login] => {
            home.allow_login(&person, login)?;
            println!("{login} can now open {person}'s mail in the web app.");
            Ok(())
        }
        ["status"] => {
            let store = Store::open(&home.person(&person)?)?;
            for (name, value) in sync::summary(&store)? {
                println!("{name:>18}  {value}");
            }
            Ok(())
        }
        ["sync"] => {
            let dir = home.person(&person)?;
            let store = Store::open(&dir)?;
            let _worker = sync::Worker::start(&home, &dir);
            loop {
                let s = store.status()?;
                println!(
                    "{} emails here, {} to download {}",
                    s.stored, s.waiting, s.error
                );
                std::thread::sleep(Duration::from_secs(10));
            }
        }
        _ => bail!("{USAGE}"),
    }
}

fn sign_in(home: &Home, person: &str, client: Option<PathBuf>) -> Result<()> {
    if let Some(file) = client {
        auth::Client::read(&file)?;
        home.save_client(&file)?;
    }
    let client = auth::Client::load(home)?;
    let dir = home.add_person(person)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let email = runtime.block_on(auth::sign_in(&dir, client, Endpoints::from_env(), |url| {
        println!("Opening Google's sign-in page. If nothing opens, visit:\n\n{url}\n");
        app::open_in_browser(url).ok();
    }))?;
    println!("Signed in as {email}. Run mail-tui to start.");
    Ok(())
}
