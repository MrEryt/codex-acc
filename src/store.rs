use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    env,
    fs::{self, File},
    io::Write,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

pub type Profiles = BTreeMap<String, Auth>;

#[derive(PartialEq)]
enum Identity {
    User(String, String),
    Key(String),
}

#[derive(PartialEq)]
pub struct Auth {
    raw: Vec<u8>,
    identity: Option<Identity>,
}

impl Auth {
    pub fn read(path: &Path) -> Result<Self> {
        let raw = fs::read(path).with_context(|| format!("Cannot read {}", path.display()))?;
        let data: Value = serde_json::from_slice(&raw)
            .map_err(|_| anyhow::anyhow!("Invalid JSON in {}", path.display()))?;
        let field = |key: &str| {
            data.pointer(key)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(String::from)
        };
        let identity = if field("/tokens/access_token").is_some() {
            // Different users may share a workspace.
            field("/tokens/account_id")
                .zip(field("/tokens/login_owner_id"))
                .map(|(account, owner)| Identity::User(account, owner))
        } else {
            Some(Identity::Key(field("/OPENAI_API_KEY").with_context(
                || format!("No credentials in {}", path.display()),
            )?))
        };
        Ok(Self { raw, identity })
    }

    pub fn matches(&self, other: &Self) -> bool {
        self.raw == other.raw || self.identity.is_some() && self.identity == other.identity
    }

    pub fn find<'a>(&self, saved: &'a Profiles) -> Option<&'a str> {
        if let Some((name, _)) = saved.iter().find(|(_, auth)| auth.raw == self.raw) {
            return Some(name);
        }
        let mut matches = saved.iter().filter(|(_, auth)| self.matches(auth));
        let (name, _) = matches.next()?;
        matches.next().is_none().then_some(name)
    }
}

pub fn validate(name: &str) -> Result<()> {
    ensure!(
        name.starts_with(|c: char| c.is_ascii_alphanumeric())
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
            && !name.ends_with("-backup"),
        "Use letters, digits, dots, _ or -. Start with a letter or digit. The suffix -backup is reserved."
    );
    Ok(())
}

pub struct Store {
    pub root: PathBuf,
    accounts: PathBuf,
    backups: PathBuf,
    live: PathBuf,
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
fn write(path: &Path, bytes: &[u8], replace: bool) -> Result<()> {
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

    pub fn profiles(&self) -> Result<Profiles> {
        let mut profiles = Profiles::new();
        for entry in fs::read_dir(&self.accounts)? {
            let entry = entry?;
            let filename = entry.file_name();
            if let Some(name) = filename.to_str().and_then(|s| s.strip_suffix(".auth.json"))
                && validate(name).is_ok()
            {
                profiles.insert(name.into(), Auth::read(&entry.path())?);
            }
        }
        Ok(profiles)
    }

    fn snapshot(&self, name: &str) -> PathBuf {
        self.accounts.join(format!("{name}.auth.json"))
    }

    pub fn available(&self, name: &str) -> Result<()> {
        validate(name)?;
        ensure!(
            !self.snapshot(name).try_exists()?,
            "That name is already taken."
        );
        Ok(())
    }

    pub fn recorded(&self) -> Option<String> {
        let name = fs::read_to_string(&self.state).ok()?.trim().to_owned();
        validate(&name).ok().map(|_| name)
    }

    fn record(&self, name: &str) -> Result<()> {
        write(&self.state, format!("{name}\n").as_bytes(), true)
    }

    pub fn save(&self, name: &str, auth: &Auth, replace: bool) -> Result<()> {
        validate(name)?;
        write(&self.snapshot(name), &auth.raw, replace)?;
        self.record(name)
    }

    pub fn switch(
        &self,
        name: &str,
        target: &Auth,
        old: Option<(&str, &Auth)>,
        new: bool,
    ) -> Result<()> {
        validate(name)?;
        if new {
            write(&self.snapshot(name), &target.raw, false)?;
        } else {
            ensure!(
                Auth::read(&self.snapshot(name))? == *target,
                "The selected profile changed. Retry."
            );
        }
        if let Some((previous, auth)) = old {
            validate(previous)?;
            write(
                &self.backups.join(format!("{previous}-backup.auth.json")),
                &auth.raw,
                true,
            )?;
        }
        write(&self.live, &target.raw, true)?;
        self.record(name)
    }
}
