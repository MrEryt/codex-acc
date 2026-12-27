use crate::{
    store::{self, Auth, Changes, Profiles, Store},
    ui::{confirm, prompt},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::HashSet, fs, path::Path};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Archive {
    version: u32,
    profiles: Vec<Entry>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    name: String,
    auth: Value,
}

pub fn export(store: &Store, saved: &Profiles, live: Option<&Auth>, args: &[String]) -> Result<()> {
    let Some(which) = args.first() else {
        bail!("Specify a profile or --all.")
    };
    let default = if which == "--all" {
        "accounts.json".into()
    } else {
        store::validate(which)?;
        format!("{which}.codex-account.json")
    };
    let path = Path::new(match args {
        [_] => &default,
        [_, flag, path] if flag == "-o" => path,
        _ => bail!("Usage: codex-acc export NAME|--all [-o FILE]"),
    });
    let parent = path.parent().context("Invalid output path")?;
    let dir = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    }
    .canonicalize()?;
    ensure!(
        !dir.starts_with(store.home.canonicalize()?)
            && !dir.starts_with(store.root.canonicalize()?)
            && !path.is_symlink()
            && path != Path::new("-"),
        "Choose a regular file outside CODEX_HOME."
    );
    let current = live.and_then(|a| a.find(saved));
    let mut profiles = vec![];
    for (name, auth) in saved {
        if which == "--all" || which == name {
            let selected = live
                .filter(|a| current == Some(name) && store.prefer_live(name, auth, a))
                .unwrap_or(auth);
            profiles.push(Entry {
                name: name.clone(),
                auth: selected.data.clone(),
            });
        }
    }
    ensure!(!profiles.is_empty(), "No matching profiles.");
    println!(
        "⚠ Security warning\nThis file contains unencrypted account credentials. Anyone with access may be able to access your accounts.\nKeep it private and delete it after importing."
    );
    let replace = path.try_exists()?;
    if !confirm("Continue?")? || (replace && !confirm("Overwrite existing file?")?) {
        return Ok(());
    }
    let bytes = serde_json::to_vec_pretty(&Archive {
        version: 1,
        profiles,
    })?;
    ensure!(bytes.len() <= MAX_BYTES, "Archive exceeds 16 MiB.");
    store::write(path, &bytes, replace)?;
    println!("Export complete.");
    Ok(())
}

const MAX_BYTES: usize = 16 * 1024 * 1024;
fn read(path: &Path) -> Result<Vec<(String, Auth)>> {
    use std::io::Read;
    let file = fs::File::open(path)?;
    ensure!(file.metadata()?.is_file(), "Expected a regular file.");
    let mut bytes = Vec::new();
    file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= MAX_BYTES, "Archive exceeds 16 MiB.");
    let archive: Archive = serde_json::from_slice(&bytes)
        .ok()
        .context("Invalid archive.")?;
    ensure!(
        archive.version == 1 && !archive.profiles.is_empty(),
        "Unsupported version or empty archive."
    );
    archive
        .profiles
        .into_iter()
        .map(|entry| {
            store::validate(&entry.name)?;
            let auth = Auth::parse(serde_json::to_vec(&entry.auth)?)?;
            Ok((entry.name, auth))
        })
        .collect()
}

fn free_name(base: &str, occupied: &HashSet<String>, reserved: &HashSet<String>) -> String {
    let used = |name: &str| occupied.contains(&name.to_ascii_lowercase());
    if !used(base) {
        return base.into();
    }
    for i in 2u64.. {
        let suffix = format!("-{i}");
        let name = format!("{}{suffix}", &base[..base.len().min(220 - suffix.len())]);
        if !used(&name) && !reserved.contains(&name.to_ascii_lowercase()) {
            return name;
        }
    }
    unreachable!()
}

fn date(a: &Auth) -> String {
    a.refreshed
        .map(|d| d.to_string())
        .unwrap_or("unknown".into())
}

pub fn import(store: &Store, saved: &Profiles, live: Option<&Auth>, file: &str) -> Result<()> {
    let incoming = read(Path::new(file))?;
    let reserved = incoming
        .iter()
        .map(|(n, _)| n.to_ascii_lowercase())
        .collect();
    let mut occupied: HashSet<_> = store
        .names()?
        .iter()
        .map(|n| n.to_ascii_lowercase())
        .collect();
    let mut plan = saved.clone();
    let mut current = live.and_then(|a| a.find(saved)).map(String::from);
    if let Some(auth) = live
        && current.is_none()
    {
        let name = if occupied.is_empty() {
            "default".to_owned()
        } else {
            let name = prompt("Name for the unsaved current session (Enter to cancel)")?;
            if name.is_empty() {
                return Ok(());
            }
            store::validate(&name)?;
            ensure!(
                !occupied.contains(&name.to_ascii_lowercase()),
                "That name is already taken."
            );
            name
        };
        occupied.insert(name.to_ascii_lowercase());
        plan.insert(name.clone(), auth.clone());
        current = Some(name);
    }
    let mut skipped = 0;
    for (name, auth) in incoming {
        if let Some((existing, _)) = plan.iter().find(|(_, a)| a.data == auth.data) {
            println!("= {name} already saved as {existing}");
            skipped += 1;
            continue;
        }
        if live.is_some_and(|a| a.data == auth.data) {
            println!("= {name} matches the current session");
            skipped += 1;
            continue;
        }
        let same: Vec<_> = plan
            .iter()
            .filter(|(_, a)| auth.matches(a))
            .map(|(n, _)| n.clone())
            .collect();
        if !same.is_empty() {
            let existing = if same.contains(&name) {
                name.clone()
            } else if same.len() == 1 {
                same[0].clone()
            } else {
                println!("Matching profiles: {}", same.join(", "));
                let n = prompt("Profile to compare (Enter to cancel)")?;
                if n.is_empty() {
                    return Ok(());
                }
                ensure!(same.contains(&n), "Unknown selection.");
                n
            };
            let old = &plan[&existing];
            println!(
                "Account conflict\n  Local     {existing} · refreshed {}\n  Imported  {name} · refreshed {}",
                date(old),
                date(&auth)
            );
            if let (Some(a), Some(b)) = (old.refreshed, auth.refreshed)
                && a != b
            {
                println!(
                    "{} credentials are newer.",
                    if a > b { "Local" } else { "Imported" }
                );
            }
            if current.as_ref() == Some(&existing) {
                println!("Replacing the saved copy leaves your active session unchanged.")
            }
            match prompt("1 Keep local [default]  2 Use imported  3 Keep both  4 Cancel")?.as_str()
            {
                "1" | "" => {
                    skipped += 1;
                    continue;
                }
                "2" => {
                    plan.insert(existing, auth);
                    continue;
                }
                "3" => {
                    // A second login makes identity alone ambiguous after token rotation.
                    if let (Some(n), Some(active)) = (&current, live)
                        && auth.matches(active)
                        && let Some(original) = saved.get(n)
                        && plan[n] == *original
                        && store.prefer_live(n, original, active)
                    {
                        plan.insert(n.clone(), active.clone());
                    }
                }
                _ => return Ok(()),
            }
        } else if !auth.known()
            && !confirm(&format!("Unknown identity for {name}. Save separately?"))?
        {
            skipped += 1;
            continue;
        }
        let dest = free_name(&name, &occupied, &reserved);
        occupied.insert(dest.to_ascii_lowercase());
        if dest != name {
            println!("  {name} → {dest} (name in use)")
        }
        plan.insert(dest, auth);
    }
    if let (Some(active), Some(n)) = (live, &current) {
        ensure!(
            active.find(&plan) == Some(n.as_str()),
            "Import would make the active session ambiguous. Switch to another account before importing."
        );
    }
    let mut changes = Changes::default();
    let (mut added, mut updated) = (0, 0);
    println!("Import accounts");
    for (name, auth) in &plan {
        if saved.get(name) == Some(auth) {
            continue;
        }
        if saved.contains_key(name) {
            updated += 1;
            println!("↻ {name}  Update credentials");
        } else {
            added += 1;
            println!("+ {name}  New profile");
            ensure!(
                !store.snapshot(name).try_exists()?,
                "Profile appeared during import."
            );
        }
        changes.set(store.snapshot(name), Some(auth.raw.clone()))?;
        changes.set(store.cache(name), None)?;
        let pending = current.as_ref() == Some(name) && live.is_some_and(|a| a.data != auth.data);
        changes.set(
            store.marker(name),
            pending.then(|| auth.fingerprint().into_bytes()),
        )?;
    }
    println!(
        "{added} new · {updated} updated · {skipped} skipped\nCurrent account will remain unchanged."
    );
    if added + updated == 0 || !confirm("Confirm import?")? {
        return Ok(());
    }
    store.check(live)?;
    store.check_profiles(saved)?;
    changes.commit()?;
    println!("Import complete.");
    if live.is_none() {
        println!("Run codex-acc to choose an account.")
    }
    Ok(())
}
