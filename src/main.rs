mod auth;
mod install;
mod rpc;
mod store;
mod transfer;
mod ui;
mod usage;

use anyhow::{Context, Result, bail, ensure};
use std::{collections::BTreeMap, env, process::Command};
use store::{Auth, Changes, Profiles, Store};
use ui::Action;
use usage::{Batch, Usage};

fn login(store: &Store, device: bool) -> Result<Auth> {
    let dir = tempfile::Builder::new()
        .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .tempdir_in(&store.root)?;
    let mut cmd = rpc::codex();
    cmd.arg("login");
    if device {
        cmd.arg("--device-auth");
    }
    let status = cmd
        .args(["-c", "cli_auth_credentials_store=\"file\""])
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
    println!("✓ Switched to {name}");
    let status = Command::new("codex")
        .args(["app-server", "daemon", "restart"])
        .status();
    ensure!(
        status.is_ok_and(|s| s.success()),
        "Restart failed. Selected profile: {name}. Run 'codex app-server daemon restart' to retry."
    );
    println!("✓ Codex daemon restarted");
    ensure!(
        store.live()?.is_some_and(|a| a.matches(expected)),
        "The local session changed during restart."
    );
    println!(
        "\nIf the account hasn't changed in your IDE or Codex app, try restarting the application."
    );
    Ok(())
}

fn relogin(
    store: &Store,
    saved: &Profiles,
    live: Option<&Auth>,
    name: &str,
    device: bool,
) -> Result<()> {
    let old = saved.get(name).context("Unknown profile.")?;
    let active = live.and_then(|a| a.find(saved)) == Some(name);
    let auth = login(store, device)?;
    ensure!(
        old.matches(&auth),
        "Cannot confirm the same user and workspace. Profile unchanged."
    );
    let mut changes = Changes::default();
    changes.set(store.snapshot(name), Some(auth.raw.clone()))?;
    changes.set(store.marker(name), None)?;
    changes.set(store.cache(name), None)?;
    if active {
        changes.set(store.backup(name), Some(live.unwrap().raw.clone()))?;
        changes.set(store.live.clone(), Some(auth.raw.clone()))?;
    }
    store.check(live)?;
    store.check_profiles(saved)?;
    changes.commit()?;
    println!("Updated {name}.");
    if active {
        restart(store, name, &auth)?;
    }
    Ok(())
}

fn activate(
    store: &Store,
    saved: &Profiles,
    live: Option<&Auth>,
    name: &str,
    added: Option<Auth>,
    interactive: bool,
) -> Result<()> {
    let current = live.and_then(|a| a.find(saved));
    let new = added.is_some();
    let target = added
        .as_ref()
        .or_else(|| saved.get(name))
        .context("Unknown account. Run 'codex-acc list'.")?;
    if new {
        store.available(name)?;
        if let Some((existing, _)) = saved.iter().find(|(_, a)| target.matches(a)) {
            bail!(
                "This account is already saved as {existing}. Your current session is unchanged."
            );
        }
    }
    if current == Some(name) && live.is_some_and(|a| store.prefer_live(name, target, a)) {
        println!("Account '{name}' is already active.");
        return Ok(());
    }
    ensure!(
        current.is_some() || live.is_none(),
        "Save the currently unrecognized session before switching."
    );
    let old = current.zip(live);
    store.check(live)?;
    store.check_profiles(saved)?;
    store.switch(name, target, old.map(|(n, a)| (n, a, &saved[n])), new)?;
    if interactive {
        if let Some((prev, auth)) = old {
            if store.prefer_live(prev, &saved[prev], auth) && prev != name {
                println!("✓ Current account saved");
            } else {
                println!(
                    "Kept the saved credentials for {prev}. The previous session was backed up."
                );
            }
        }
        restart(store, name, target)
    } else {
        println!("Switched to '{name}'.\nRestart Codex if it is already running.");
        Ok(())
    }
}

fn remove(store: &Store, saved: &Profiles, live: Option<&Auth>, name: &str) -> Result<()> {
    ensure!(saved.contains_key(name), "Unknown profile.");
    if live.is_some_and(|a| {
        a.find(saved)
            .map_or_else(|| a.matches(&saved[name]), |n| n == name)
    }) {
        bail!("Switch accounts before removing an active or ambiguous profile.");
    }
    if ui::confirm(&format!("Delete local profile '{name}' and its backup?"))? {
        store.check(live)?;
        store.check_profiles(saved)?;
        store.manage(name, None, false)?;
        println!("Removed {name}.");
    }
    Ok(())
}

fn remove_invalid(store: &Store, live: Option<&Auth>, name: &str) -> Result<()> {
    ensure!(
        live.is_none() || store.recorded().as_deref() != Some(name),
        "Switch accounts before removing the recorded profile."
    );
    let changes = store.prepare_invalid_removal(name)?;
    if ui::confirm(&format!(
        "Delete unreadable profile '{name}' and keep its backup?"
    ))? {
        store.check(live)?;
        changes.commit()?;
        println!("Removed {name}.");
    }
    Ok(())
}

fn menu(store: &Store) -> Result<()> {
    let mut focus = 0;
    loop {
        let live = store.live()?;
        let (saved, invalid) = store.scan()?;
        let current = live.as_ref().and_then(|a| a.find(&saved));
        if let Some(auth) = &live
            && saved.is_empty()
            && invalid.is_empty()
        {
            store.check(Some(auth))?;
            store.save("default", auth, false)?;
            continue;
        }
        let action = ui::choose(
            store,
            &saved,
            current,
            live.as_ref(),
            &mut focus,
            invalid.len(),
        )?;
        if action == Action::Quit {
            return Ok(());
        }
        // A refresh may have rotated tokens. Accept those only for the same profiles.
        let latest = store.profiles()?;
        let active = store.live()?;
        ensure!(
            saved.len() == latest.len()
                && saved
                    .iter()
                    .all(|(n, a)| latest.get(n).is_some_and(|b| a.matches(b)))
                && current == active.as_ref().and_then(|a| a.find(&latest)),
            "Session changed. Retry."
        );
        if live != active && current.is_none() {
            bail!("Current session changed. Retry.")
        }
        let live = active.as_ref();
        match action {
            Action::Quit => return Ok(()),
            Action::Rename(n) => {
                if let Some(dest) = ui::name(store)? {
                    store.check(live)?;
                    store.check_profiles(&latest)?;
                    store.manage(n, Some(&dest), current == Some(n))?;
                    focus = latest
                        .keys()
                        .filter(|other| other.as_str() != n && *other < &dest)
                        .count();
                }
            }
            Action::Remove(n) => remove(store, &latest, live, n)?,
            Action::Login(n) => {
                if ui::confirm(&format!("Sign in again for {n}?"))? {
                    return relogin(store, &latest, live, n, false);
                }
            }
            Action::Add => {
                focus = 0;
                let Some(name) = ui::name(store)? else {
                    continue;
                };
                if let Some(auth) = live
                    && current.is_none()
                {
                    store.check(live)?;
                    store.check_profiles(&latest)?;
                    store.save(&name, auth, false)?;
                    continue;
                }
                let auth = login(store, false)?;
                return activate(store, &latest, live, &name, Some(auth), true);
            }
            Action::Switch(n) => return activate(store, &latest, live, n, None, true),
        }
    }
}

fn describe(store: &Store, n: &str, a: &Auth, current: bool) -> serde_json::Value {
    serde_json::json!({"name":n,"current":current,"email":a.address(store.hidden()),"plan":ui::plan(a),"usage":Usage::load(store,n,a).public()})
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
                "codex-acc  Interactive Codex account switcher
  list [--json] | current | show [NAME]    Read local profiles and cached limits
  usage NAME|--all                        Refresh usage manually
  save NAME | switch NAME | NAME          Save or switch without restarting
  add NAME [--device-auth]                Sign in and activate a new profile
  login NAME [--device-auth]              Renew a profile
  rename NAME NEW | remove NAME           Manage saved profiles
  export NAME|--all [-o FILE]             Export plaintext credentials
  import FILE                             Preview and import profiles
  -v, -V, --version | update | uninstall"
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
    let _lock = if matches!(command, "list" | "current" | "show") {
        None
    } else {
        Some(store.lock()?)
    };
    if args.is_empty() {
        return menu(&store);
    }
    let live = store.live()?;
    let live = live.as_ref();
    let (saved, invalid) = store.scan()?;
    for name in &invalid {
        eprintln!("Warning: cannot load profile '{name}'. Check its credentials file.");
    }
    let current = live.and_then(|a| a.find(&saved));
    let recorded = store.recorded();
    let arg = || {
        args.get(1)
            .map(String::as_str)
            .context("Missing argument. See codex-acc help.")
    };
    match command {
        "export" => transfer::export(&store, &saved, live, &args[1..])?,
        "import" => {
            ensure!(args.len() == 2, "Usage: codex-acc import FILE");
            transfer::import(&store, &saved, live, arg()?)?;
        }
        "save" => {
            ensure!(args.len() == 2, "Usage: codex-acc save NAME");
            let name = arg()?;
            store.check(live)?;
            store.save(name, live.context("Run 'codex login' first.")?, true)?;
            println!("Saved current auth as '{name}'.");
        }
        "rename" => {
            ensure!(
                args.len() == 3 && saved.contains_key(arg()?),
                "Usage: codex-acc rename NAME NEW"
            );
            store.check(live)?;
            store.check_profiles(&saved)?;
            store.manage(arg()?, Some(&args[2]), current == Some(arg()?))?;
            println!("Renamed {} to {}.", arg()?, args[2]);
        }
        "remove" => {
            ensure!(args.len() == 2, "Usage: codex-acc remove NAME");
            if invalid.contains(arg()?) {
                remove_invalid(&store, live, arg()?)?;
            } else {
                remove(&store, &saved, live, arg()?)?;
            }
        }
        "add" | "login" => {
            let name = arg()?;
            let device = args.len() == 3 && args[2] == "--device-auth";
            ensure!(args.len() == 2 || device, "Expected NAME [--device-auth]");
            if command == "login" {
                return relogin(&store, &saved, live, name, device);
            }
            store.available(name)?;
            ensure!(
                current.is_some() || live.is_none(),
                "Save the active session before adding a profile."
            );
            let auth = login(&store, device)?;
            return activate(&store, &saved, live, name, Some(auth), true);
        }
        "list" if args.len() == 2 && arg()? == "--json" => {
            println!(
                "{}",
                serde_json::Value::Array(
                    saved
                        .iter()
                        .map(|(n, a)| describe(&store, n, a, current == Some(n)))
                        .collect()
                )
            );
        }
        "list" => {
            ensure!(args.len() == 1, "Usage: codex-acc list [--json]");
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
        "show" | "usage" => {
            ensure!(args.len() <= 2, "Too many arguments.");
            let refresh = command == "usage";
            let name = if refresh {
                arg()?
            } else {
                args.get(1)
                    .map(String::as_str)
                    .or(current)
                    .context("No active profile.")?
            };
            let only = (name != "--all").then_some(name);
            ensure!(
                !saved.is_empty() && only.is_none_or(|n| saved.contains_key(n)),
                "Unknown profile."
            );
            if refresh {
                let mut batch = Batch::start(&saved, current, live, only);
                let mut results = BTreeMap::new();
                while batch.progress().is_some() {
                    batch.poll(&store, &mut results)?;
                    std::thread::sleep(std::time::Duration::from_millis(40));
                }
            }
            let mut failed = false;
            for (n, a) in &saved {
                if only.is_some_and(|s| s != n) {
                    continue;
                }
                let u = Usage::load(&store, n, a);
                println!(
                    "{n}  {}  {}",
                    a.address(store.hidden()).unwrap_or_default(),
                    ui::plan(a)
                );
                if a.api {
                    println!("Usage limits · N/A for API keys");
                    failed |= only.is_some();
                    continue;
                }
                println!(
                    "Usage limits · {}",
                    u.status(&format!("Run codex-acc usage {n}"))
                );
                for (i, label) in ["5h", "Weekly"].iter().enumerate() {
                    println!("{label}: {}", u.window_text(i));
                }
                failed |= u.failed;
            }
            ensure!(!refresh || !failed, "Some limits are unavailable.");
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
                ("switch", 2) => arg()?,
                ("switch", _) => bail!("Usage: codex-acc switch NAME"),
                (_, 1) => command,
                _ => bail!("See codex-acc help."),
            };
            activate(&store, &saved, live, name, None, false)?;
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
