mod install;
mod store;
mod ui;

use anyhow::{Context, Result, bail, ensure};
use std::{env, process::Command};
use store::{Auth, Store};
use ui::Action;

fn login(store: &Store) -> Result<Auth> {
    let dir = tempfile::Builder::new()
        .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .tempdir_in(&store.root)?;
    let status = Command::new("codex")
        .args(["login", "-c", "cli_auth_credentials_store=\"file\""])
        .env("CODEX_HOME", dir.path())
        .status()
        .context("Cannot start codex login")?;
    ensure!(
        status.success(),
        "Login failed. Your current session is unchanged."
    );
    Auth::read(&dir.path().join("auth.json"))
}

fn restart(store: &Store, name: &str, expected: &Auth) -> Result<()> {
    println!("Switched to {name}. Restarting Codex…");
    let status = Command::new("codex")
        .args(["app-server", "daemon", "restart"])
        .status();
    ensure!(
        status.is_ok_and(|s| s.success()),
        "Restart failed. Run 'codex app-server daemon restart' to retry."
    );
    ensure!(
        store.live()?.is_some_and(|auth| auth.matches(expected)),
        "Could not verify the active account after the restart."
    );
    println!("Current account: {name}");
    Ok(())
}

fn menu(store: &Store) -> Result<()> {
    loop {
        let live = store.live()?;
        let saved = store.profiles()?;
        let current = live.as_ref().and_then(|a| a.find(&saved));
        if let Some(auth) = &live
            && current.is_none()
        {
            let name = if saved.is_empty() {
                "default".to_owned()
            } else {
                if ui::choose("Codex · Unsaved session", &[], "Save current session")?
                    == Action::Quit
                {
                    return Ok(());
                }
                let Some(name) = ui::name(store)? else {
                    continue;
                };
                name
            };
            store.check(Some(auth))?;
            store.save(&name, auth, false)?;
            continue;
        }

        let rows: Vec<_> = saved
            .keys()
            .map(|name| (name.as_str(), Some(name.as_str()) == current))
            .collect();
        let add = if saved.is_empty() {
            "Sign in to your first account"
        } else {
            "Add account"
        };
        let added;
        let (name, target, new) = match ui::choose("Codex accounts", &rows, add)? {
            Action::Quit => return Ok(()),
            Action::Switch(name) => (name.to_owned(), &saved[name], false),
            Action::Add => {
                let Some(name) = ui::name(store)? else {
                    continue;
                };
                added = login(store)?;
                if let Some((existing, _)) = saved.iter().find(|(_, other)| added.matches(other)) {
                    bail!(
                        "This account is already saved as {existing}. Your current session is unchanged."
                    );
                }
                (name, &added, true)
            }
        };
        store.check(live.as_ref())?;
        let old = current.zip(live.as_ref());
        if let Some((previous, auth)) = old {
            store.save(previous, auth, true)?;
        }
        store.switch(&name, target, old, new)?;
        return restart(store, &name, target);
    }
}

fn run() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    let command = args.first().map(String::as_str).unwrap_or("");
    match command {
        "-v" | "-V" | "--version" => {
            println!("codex-acc {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        "-h" | "--help" | "help" => {
            println!(
                "codex-acc [list | current | save NAME | switch NAME | NAME]
Run without arguments for the interactive menu. Only the menu restarts Codex.

  -v, -V, --version  Show the installed version
  update             Install the latest release in ~/.local/bin
  uninstall          Remove the installed executable and keep all profiles"
            );
            return Ok(());
        }
        "update" | "uninstall" => {
            ensure!(args.len() == 1, "Usage: codex-acc {command}");
            return if command == "update" {
                install::update()
            } else {
                install::uninstall()
            };
        }
        _ => {}
    }
    let store = Store::open()?;
    let _lock = if matches!(command, "list" | "current") {
        None
    } else {
        Some(store.lock()?)
    };
    if args.is_empty() {
        return menu(&store);
    }
    let live = store.live()?;
    if command == "save" {
        ensure!(args.len() == 2, "Usage: codex-acc save NAME");
        store.save(
            &args[1],
            live.as_ref().context("Run 'codex login' first.")?,
            true,
        )?;
        println!("Saved current auth as '{}'.", args[1]);
        return Ok(());
    }
    let saved = store.profiles()?;
    let current = live.as_ref().and_then(|a| a.find(&saved));
    let recorded = store.recorded();
    match command {
        "list" => {
            if saved.is_empty() {
                println!("No saved Codex accounts.");
            }
            for name in saved.keys() {
                let mark = if current == Some(name) {
                    '*'
                } else if current.is_none() && recorded.as_ref() == Some(name) {
                    '~'
                } else {
                    ' '
                };
                println!("{mark} {name}");
            }
            if current.is_none() && recorded.is_some() {
                println!("~ recorded current account (live auth differs from saved snapshot)");
            }
        }
        "current" => match (live, current, recorded) {
            (None, _, _) => println!("No active Codex auth file."),
            (_, Some(name), _) => println!("{name}"),
            (_, _, Some(name)) => {
                println!("{name} (recorded, live auth differs from saved snapshot)")
            }
            _ => println!("Current auth is not linked to a saved account."),
        },
        _ => {
            let name = match (command, args.len()) {
                ("switch", 2) => &args[1],
                ("switch", _) => bail!("Usage: codex-acc switch NAME"),
                (_, 1) => &args[0],
                _ => bail!("See codex-acc help."),
            };
            let target = saved
                .get(name)
                .context("Unknown account. Run 'codex-acc list'.")?;
            if current == Some(name) {
                println!("Account '{name}' is already active.");
            } else {
                store.check(live.as_ref())?;
                store.switch(
                    name,
                    target,
                    current.or(recorded.as_deref()).zip(live.as_ref()),
                    false,
                )?;
                println!("Switched to '{name}'.\nRestart Codex if it is already running.");
            }
        }
    }
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("Error: {error:#}");
        std::process::exit(1);
    }
}
