pub use crate::auth::Auth;
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    fs::{self, File},
    io::Write,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

pub type Profiles = BTreeMap<String, Auth>;

pub fn validate(name: &str) -> Result<()> {
    ensure!(
        name.starts_with(|c: char| c.is_ascii_alphanumeric())
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
            && !name.to_ascii_lowercase().ends_with("-backup")
            && name.len() <= 220,
        "Use letters, digits, dots, _ or -. Start with a letter or digit. The suffix -backup is reserved."
    );
    Ok(())
}

#[derive(Clone)]
pub struct Store {
    pub home: PathBuf,
    pub root: PathBuf,
    accounts: PathBuf,
    backups: PathBuf,
    pub live: PathBuf,
    state: PathBuf,
}

fn path(key: &str, fallback: PathBuf) -> PathBuf {
    env::var_os(key)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or(fallback)
}

fn mkdir(dir: &Path) -> Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .with_context(|| format!("Cannot create {}", dir.display()))
}

// Write private files in the destination directory so replacement is atomic.
pub fn write(path: &Path, bytes: &[u8], replace: bool) -> Result<()> {
    let dir = path.parent().context("Missing parent directory")?;
    mkdir(dir)?;
    let mut tmp = NamedTempFile::new_in(dir)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    if replace {
        tmp.persist(path)?;
    } else {
        tmp.persist_noclobber(path)?;
    }
    Ok(())
}

impl Store {
    pub fn open() -> Result<Self> {
        let home = path(
            "CODEX_HOME",
            env::home_dir()
                .context("Missing home directory")?
                .join(".codex"),
        );
        let config = home.join("config.toml");
        if config.try_exists()? {
            #[derive(Deserialize)]
            struct Config {
                cli_auth_credentials_store: Option<String>,
            }
            let cfg: Config = toml::from_str(&fs::read_to_string(config)?)
                .ok()
                .context("Cannot parse Codex config.toml")?;
            ensure!(
                cfg.cli_auth_credentials_store.as_deref().unwrap_or("file") == "file",
                "codex-acc requires cli_auth_credentials_store = \"file\" in config.toml. No profiles changed."
            );
        }
        let root = path("CODEX_ACCOUNT_DIR", home.join(".codex-account"));
        let accounts = path("CODEX_ACCOUNTS_HOME", root.join("accounts"));
        mkdir(&root)?;
        mkdir(&accounts)?;
        Ok(Self {
            state: path("CODEX_CURRENT_ACCOUNT_FILE", root.join(".current-account")),
            live: path("AUTH_FILE", home.join("auth.json")),
            backups: path("CODEX_BACKUPS_HOME", accounts.clone()),
            accounts,
            root,
            home,
        })
    }

    pub fn lock(&self) -> Result<File> {
        let file = File::open(&self.root)?;
        file.try_lock()
            .context("Another account operation is in progress.")?;
        Ok(file)
    }

    pub fn live(&self) -> Result<Option<Auth>> {
        self.live
            .try_exists()?
            .then(|| Auth::read(&self.live))
            .transpose()
    }

    pub fn check(&self, before: Option<&Auth>) -> Result<()> {
        ensure!(
            self.live()?.as_ref() == before,
            "Your session changed. Run codex-acc again."
        );
        Ok(())
    }

    pub fn names(&self) -> Result<BTreeSet<String>> {
        let mut names = BTreeSet::new();
        for entry in fs::read_dir(&self.accounts)? {
            let entry = entry?;
            let filename = entry.file_name();
            if let Some(name) = filename.to_str().and_then(|s| s.strip_suffix(".auth.json"))
                && validate(name).is_ok()
            {
                names.insert(name.into());
            }
        }
        Ok(names)
    }

    pub fn scan(&self) -> Result<(Profiles, BTreeSet<String>)> {
        let mut profiles = Profiles::new();
        let mut invalid = BTreeSet::new();
        for name in self.names()? {
            let path = self.snapshot(&name);
            match Auth::read(&path) {
                Ok(auth) => {
                    profiles.insert(name, auth);
                }
                Err(_) => {
                    invalid.insert(name);
                }
            }
        }
        Ok((profiles, invalid))
    }

    pub fn profiles(&self) -> Result<Profiles> {
        Ok(self.scan()?.0)
    }

    pub fn snapshot(&self, name: &str) -> PathBuf {
        self.accounts.join(format!("{name}.auth.json"))
    }

    pub fn available(&self, name: &str) -> Result<()> {
        validate(name)?;
        ensure!(
            !self.snapshot(name).try_exists()?
                && !self.names()?.iter().any(|n| n.eq_ignore_ascii_case(name)),
            "That name is already taken."
        );
        Ok(())
    }

    pub fn recorded(&self) -> Option<String> {
        let name = fs::read_to_string(&self.state).ok()?.trim().to_owned();
        validate(&name).ok().map(|_| name)
    }

    pub fn save(&self, name: &str, auth: &Auth, replace: bool) -> Result<()> {
        validate(name)?;
        if replace {
            let saved = self.profiles()?;
            if let Some(old) = saved.get(name) {
                ensure!(old.matches(auth), "That name belongs to another account.");
                ensure!(
                    auth.find(&saved) == Some(name),
                    "Different or ambiguous login session. Saved profile unchanged."
                );
                ensure!(
                    !self.pending(name, old),
                    "An imported session is waiting. Switch to it first."
                );
                ensure!(
                    old.refreshed <= auth.refreshed,
                    "The saved session is newer. Refusing to overwrite it."
                );
            } else {
                self.available(name)?;
                ensure!(
                    !saved.values().any(|a| a.matches(auth)),
                    "This account already has a profile."
                );
            }
        }
        let mut changes = Changes::default();
        changes.set(self.snapshot(name), Some(auth.raw.clone()))?;
        changes.set(self.state.clone(), Some(format!("{name}\n").into_bytes()))?;
        if !replace {
            self.available(name)?;
        }
        self.check(Some(auth))?;
        changes.commit()
    }

    pub fn switch(
        &self,
        name: &str,
        target: &Auth,
        old: Option<(&str, &Auth, &Auth)>,
        new: bool,
    ) -> Result<()> {
        validate(name)?;
        let mut changes = Changes::default();
        if new {
            changes.set(self.snapshot(name), Some(target.raw.clone()))?;
            self.available(name)?;
        } else {
            ensure!(
                Auth::read(&self.snapshot(name))? == *target,
                "The selected profile changed. Retry."
            );
        }
        if let Some((previous, auth, saved)) = old {
            validate(previous)?;
            if previous != name && auth != saved && self.prefer_live(previous, saved, auth) {
                let snapshot = self.snapshot(previous);
                changes.set(snapshot.clone(), Some(auth.raw.clone()))?;
                ensure!(
                    Auth::read(&snapshot)? == *saved,
                    "Previous profile changed."
                );
            }
            changes.set(self.backup(previous), Some(auth.raw.clone()))?;
        }
        changes.set(self.live.clone(), Some(target.raw.clone()))?;
        changes.set(self.state.clone(), Some(format!("{name}\n").into_bytes()))?;
        if self.pending(name, target) {
            changes.set(self.marker(name), None)?;
        }
        self.check(old.map(|(_, auth, _)| auth))?;
        changes.commit()
    }

    pub fn cache(&self, name: &str) -> PathBuf {
        self.root.join("usage").join(format!("{name}.json"))
    }
    pub fn backup(&self, name: &str) -> PathBuf {
        self.backups.join(format!("{name}-backup.auth.json"))
    }
    pub fn marker(&self, name: &str) -> PathBuf {
        self.root.join("pending").join(name)
    }
    // Call only after linking the live session to a unique profile.
    pub fn prefer_live(&self, name: &str, saved: &Auth, live: &Auth) -> bool {
        live.refreshed >= saved.refreshed && !self.pending(name, saved)
    }
    pub fn pending(&self, name: &str, auth: &Auth) -> bool {
        fs::read_to_string(self.marker(name)).is_ok_and(|v| v == auth.fingerprint())
    }
    pub fn hidden(&self) -> bool {
        self.root.join(".hide-email").exists()
    }
    pub fn toggle(&self) -> Result<()> {
        let path = self.root.join(".hide-email");
        if self.hidden() {
            fs::remove_file(path)?;
        } else {
            write(&path, b"1", false)?;
        }
        Ok(())
    }
    pub fn check_profiles(&self, profiles: &Profiles) -> Result<()> {
        ensure!(
            self.profiles()? == *profiles,
            "Profiles changed. Try again."
        );
        Ok(())
    }
    // A backup may be the only readable copy. Keep it for manual recovery.
    pub fn prepare_invalid_removal(&self, name: &str) -> Result<Changes> {
        validate(name)?;
        let mut changes = Changes::default();
        let path = self.snapshot(name);
        changes.set(path.clone(), None)?;
        ensure!(
            Auth::parse(fs::read(path)?).is_err(),
            "Profile changed. Retry."
        );
        changes.set(self.cache(name), None)?;
        changes.set(self.marker(name), None)?;
        if self.recorded().as_deref() == Some(name) {
            changes.set(self.state.clone(), None)?;
        }
        Ok(changes)
    }

    pub fn manage(&self, name: &str, to: Option<&str>, active: bool) -> Result<()> {
        validate(name)?;
        ensure!(self.snapshot(name).is_file(), "Unknown profile.");
        ensure!(
            !active || to.is_some(),
            "Switch accounts before removing the active profile."
        );
        if let Some(dest) = to {
            self.available(dest)?;
        }
        let mut changes = Changes::default();
        for path in [Self::snapshot, Self::cache, Self::backup, Self::marker] {
            let old = path(self, name);
            if old.try_exists()? {
                if let Some(dest) = to {
                    let new = path(self, dest);
                    ensure!(!new.try_exists()?, "Destination already has profile data.");
                    changes.set(new, Some(fs::read(&old)?))?;
                }
                changes.set(old, None)?;
            }
        }
        if active || self.recorded().as_deref() == Some(name) {
            changes.set(
                self.state.clone(),
                to.map(|n| format!("{n}\n").into_bytes()),
            )?;
        }
        changes.commit()
    }
}

// Capture all originals before the first write. Undo only files changed by this operation.
#[derive(Default)]
pub struct Changes(Vec<Change>);
struct Change {
    path: PathBuf,
    before: Option<Vec<u8>>,
    after: Option<Vec<u8>>,
}
impl Change {
    fn apply(&self, reverse: bool) -> Result<()> {
        let (before, after) = if reverse {
            (&self.after, &self.before)
        } else {
            (&self.before, &self.after)
        };
        ensure!(
            read_optional(&self.path)? == *before,
            "A file changed during the operation."
        );
        match after {
            Some(bytes) => write(&self.path, bytes, before.is_some()),
            None if before.is_some() => Ok(fs::remove_file(&self.path)?),
            None => Ok(()),
        }
    }
}
fn read_optional(path: &Path) -> Result<Option<Vec<u8>>> {
    ensure!(!path.is_symlink(), "Refusing to modify a symlink.");
    Ok(path.try_exists()?.then(|| fs::read(path)).transpose()?)
}
impl Changes {
    pub fn set(&mut self, path: PathBuf, after: Option<Vec<u8>>) -> Result<()> {
        ensure!(
            !self.0.iter().any(|change| change.path == path),
            "Conflicting storage paths."
        );
        let before = read_optional(&path)?;
        self.0.push(Change {
            path,
            before,
            after,
        });
        Ok(())
    }
    pub fn commit(self) -> Result<()> {
        for (i, c) in self.0.iter().enumerate() {
            if let Err(err) = c.apply(false) {
                let mut failed = false;
                for prior in self.0[..i].iter().rev() {
                    failed |= prior.apply(true).is_err();
                }
                ensure!(
                    !failed,
                    "Rollback incomplete. Inspect the profiles before retrying."
                );
                return Err(err);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn partial_transaction_rolls_back_without_overwriting_external_change() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("original");
        let b = dir.path().join("new");
        let c = dir.path().join("external");
        fs::write(&a, "before").unwrap();
        let mut changes = Changes::default();
        for path in [&a, &b, &c] {
            changes.set(path.clone(), Some(b"after".to_vec())).unwrap();
        }
        fs::write(&c, "external").unwrap();
        assert!(changes.commit().is_err());
        assert_eq!(fs::read(a).unwrap(), b"before");
        assert!(!b.exists());
        assert_eq!(fs::read(c).unwrap(), b"external");
    }
}
