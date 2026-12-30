//! Web mail app for phone and desktop. Also keeps everyone's mail in sync.

mod pages;
mod web;

use anyhow::{Context, Result, bail};
use mail_core::{Home, demo, sync::Worker};
use std::{collections::HashMap, time::Duration};

const USAGE: &str = "\
Usage: mail-web [OPTIONS]

  --port N         port on this computer (default 8484)
  --local NAME     also let a browser on this computer open NAME's mail without Tailscale
  --demo           show an invented mailbox; nothing touches Google
  install-service  start automatically when you log in (Linux with systemd)

It only listens on this computer. To use it on your phone:
  tailscale serve --bg 8484
  mail-tui allow YOUR-TAILSCALE-LOGIN";

fn main() -> Result<()> {
    let mut port = 8484u16;
    let mut local = None;
    let mut is_demo = false;
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--port" => {
                port = it
                    .next()
                    .and_then(|p| p.parse().ok())
                    .context("--port needs a number")?
            }
            "--local" => local = Some(it.next().context("--local needs a person's name")?),
            "--demo" => is_demo = true,
            "install-service" => return install_service(),
            "-h" | "--help" | "help" => {
                println!("{USAGE}");
                return Ok(());
            }
            other => bail!("unknown option {other}\n\n{USAGE}"),
        }
    }
    let folder; // keeps the demo's temporary folder alive until the end
    let home = if is_demo {
        folder = tempfile::tempdir()?;
        let home = Home::at(folder.path())?;
        demo::fill(&home.add_person("demo")?)?;
        local = Some("demo".into());
        home
    } else {
        Home::open()?
    };
    if let Some(name) = &local
        && !home.people()?.iter().any(|p| p.id == *name)
    {
        bail!("there is no person called {name}; run mail-tui signin first");
    }
    if !is_demo {
        let home = home.clone();
        std::thread::spawn(move || sync_everyone(&home));
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
            .await
            .with_context(|| format!("port {port} is not free"))?;
        println!("Listening on http://localhost:{port} (this computer only)");
        axum::serve(listener, web::app(home, local, is_demo))
            .with_graceful_shutdown(async {
                tokio::signal::ctrl_c().await.ok();
            })
            .await?;
        Ok(())
    })
}

/// Starts a syncer for each person, including people who sign in later.
fn sync_everyone(home: &Home) {
    let mut workers: HashMap<String, Worker> = HashMap::new();
    loop {
        for person in home.people().unwrap_or_default() {
            if let Ok(dir) = home.person(&person.id)
                && dir.signed_in()
            {
                workers
                    .entry(person.id)
                    .or_insert_with(|| Worker::start(home, &dir));
            }
        }
        std::thread::sleep(Duration::from_secs(10));
    }
}

/// Writes a systemd user service for this program and starts it.
fn install_service() -> Result<()> {
    use std::process::Command;
    let program = std::env::current_exe()?;
    let program = program
        .to_str()
        .context("the program's path is not plain text")?;
    if program.contains("/target/") {
        bail!("install the program first with: cargo install --path crates/mail-web");
    }
    let quoted = program
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%");
    let unit = format!(
        "[Unit]\nDescription=Mail web app\n\n\
         [Service]\nExecStart=\"{quoted}\"\nRestart=on-failure\nRestartSec=5\nNoNewPrivileges=yes\nUMask=0077\n\n\
         [Install]\nWantedBy=default.target\n"
    );
    let folder = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::home_dir().map(|h| h.join(".config")))
        .context("no config folder")?
        .join("systemd/user");
    std::fs::create_dir_all(&folder)?;
    let file = folder.join("mail-web.service");
    std::fs::write(&file, unit)?;
    println!("Wrote {}", file.display());
    for args in [
        &["daemon-reload"][..],
        &["enable", "mail-web.service"],
        &["restart", "mail-web.service"],
    ] {
        let ok = Command::new("systemctl")
            .arg("--user")
            .args(args)
            .status()?
            .success();
        if !ok {
            bail!("systemctl --user {} failed", args.join(" "));
        }
    }
    println!("mail-web is running and starts when you log in.");
    Ok(())
}
