use nix::{
    poll::{PollFd, PollFlags, poll},
    pty::openpty,
    sys::termios::tcgetattr,
};
use std::{
    fs::{self, File, Permissions},
    io::{Read, Write},
    os::{fd::AsFd, unix::fs::PermissionsExt},
    path::PathBuf,
    process::{Command, Stdio},
};
use tempfile::TempDir;

fn auth(owner: &str, token: &str) -> String {
    serde_json::json!({"tokens":{"access_token":token,"account_id":"shared","login_owner_id":owner}}).to_string()
}

struct Fixture {
    root: TempDir,
    home: PathBuf,
    live: PathBuf,
    log: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join(".codex");
        fs::create_dir(&home).unwrap();
        let live = home.join("auth.json");
        let log = root.path().join("log");
        let fake = root.path().join("codex");
        fs::write(
            &fake,
            r#"#!/bin/sh
set -eu
if [ "$1" = login ]; then
    test "$CODEX_HOME" != "$HOME/.codex"
    echo login >> "$HOME/log"
    printf %s "$LOGIN" > "$CODEX_HOME/auth.json"
    exit "${FAIL_LOGIN:-0}"
fi
test "$*" = "app-server daemon restart"
echo restart >> "$HOME/log"
exit "${FAIL_RESTART:-0}"
"#,
        )
        .unwrap();
        fs::set_permissions(fake, Permissions::from_mode(0o700)).unwrap();
        Self {
            root,
            home,
            live,
            log,
        }
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_codex-acc"));
        cmd.env_clear()
            .env("HOME", self.root.path())
            .env("CODEX_HOME", &self.home)
            .env("TERM", "xterm")
            .env("PATH", self.root.path())
            .env("LOGIN", auth("second", "initial"));
        cmd
    }

    fn invoke(&self, args: &[&str], keys: &str, failure: Option<(&str, &str)>) -> String {
        let mut cmd = self.command();
        if let Some((key, value)) = failure {
            cmd.env(key, value);
        }
        let mut child = cmd
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(keys.as_bytes())
            .unwrap();
        let result = child.wait_with_output().unwrap();
        let text = String::from_utf8([result.stdout, result.stderr].concat()).unwrap();
        assert_eq!(result.status.success(), failure.is_none(), "{text}");
        text
    }

    fn menu(&self, keys: &str) -> String {
        self.invoke(&[], keys, None)
    }
    fn saved(&self, name: &str) -> PathBuf {
        self.home
            .join(format!(".codex-account/accounts/{name}.auth.json"))
    }
    fn first(&self) {
        fs::write(&self.live, auth("first", "initial")).unwrap();
        self.invoke(&["save", "work"], "", None);
        assert!(!self.log.exists());
    }
}

#[test]
fn import_existing_session() {
    let f = Fixture::new();
    fs::write(&f.live, auth("first", "initial")).unwrap();
    let out = f.menu("\n");
    assert!(out.contains("default (current)") && out.contains("Add account"));
    assert_eq!(
        fs::read(f.saved("default")).unwrap(),
        fs::read(&f.live).unwrap()
    );
    assert_eq!(f.invoke(&["current"], "", None), "default\n");
    f.menu("1\npersonal\n");
    assert_eq!(fs::read_to_string(&f.log).unwrap(), "login\nrestart\n");
    f.menu("1\n");
    assert_eq!(
        fs::read_to_string(&f.live).unwrap(),
        auth("first", "initial")
    );
}

#[test]
fn existing_profile_keeps_name() {
    let f = Fixture::new();
    f.first();
    assert!(f.menu("\n").contains("work (current)"));
    assert!(!f.saved("default").exists() && !f.log.exists());
}

#[test]
fn grouped_menu() {
    let f = Fixture::new();
    f.first();
    fs::write(f.saved("personal"), auth("second", "initial")).unwrap();
    assert!(f.menu("\n").contains(
        "Codex accounts\n\n  1. personal\n     work (current)\n\n  2. Add account\n\n  3. Quit\n"
    ));
}

#[test]
fn first_login() {
    let f = Fixture::new();
    f.menu("1\nwork\n");
    assert_eq!(
        fs::read_to_string(&f.live).unwrap(),
        auth("second", "initial")
    );
    for file in [&f.live, &f.saved("work")] {
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    }
    assert_eq!(fs::read_to_string(&f.log).unwrap(), "login\nrestart\n");
}

#[test]
fn roundtrip_after_refresh() {
    let f = Fixture::new();
    f.first();
    let updated = auth("first", "updated");
    fs::write(&f.live, &updated).unwrap();
    let out = f.menu("1\n../bad\nx-backup\nwork\npersonal\n");
    assert!(out.contains("already taken"));
    for name in ["work", "work-backup"] {
        assert_eq!(fs::read_to_string(f.saved(name)).unwrap(), updated);
    }
    assert!(!f.menu("\n").contains("backup"));
    f.menu("1\n");
    assert_eq!(fs::read_to_string(&f.live).unwrap(), updated);
    assert_eq!(f.invoke(&["current"], "", None), "work\n");
    assert_eq!(
        fs::read_to_string(&f.log).unwrap(),
        "login\nrestart\nrestart\n"
    );
}

#[test]
fn cancel_and_duplicate() {
    let f = Fixture::new();
    f.first();
    f.invoke(&[], "1\nother\n", Some(("FAIL_LOGIN", "1")));
    f.invoke(&[], "1\nother\n", Some(("LOGIN", &auth("first", "new"))));
    f.menu("1\n\n");
    assert!(!f.saved("other").exists());
    assert_eq!(
        fs::read_to_string(&f.live).unwrap(),
        auth("first", "initial")
    );
    assert_eq!(fs::read_to_string(&f.log).unwrap(), "login\nlogin\n");
}

#[test]
fn unknown_session_is_not_overwritten() {
    let f = Fixture::new();
    f.first();
    fs::write(&f.live, auth("third", "initial")).unwrap();
    assert!(f.menu("\n").contains("Save current session"));
    assert_eq!(
        fs::read_to_string(f.saved("work")).unwrap(),
        auth("first", "initial")
    );
    assert_eq!(
        fs::read_to_string(&f.live).unwrap(),
        auth("third", "initial")
    );
}

#[test]
fn restore_without_live_and_failed_restart() {
    let f = Fixture::new();
    f.first();
    fs::remove_file(&f.live).unwrap();
    assert!(
        f.invoke(&[], "1\n", Some(("FAIL_RESTART", "1")))
            .contains("Restart failed")
    );
    assert_eq!(
        fs::read_to_string(&f.live).unwrap(),
        auth("first", "initial")
    );
}

#[test]
fn cli_switch_and_shorthand_skip_restart() {
    let f = Fixture::new();
    f.first();
    fs::write(f.saved("personal"), auth("second", "initial")).unwrap();
    f.invoke(&["switch", "personal"], "", None);
    assert!(f.invoke(&["list"], "", None).contains("* personal"));
    f.invoke(&["work"], "", None);
    assert_eq!(f.invoke(&["current"], "", None), "work\n");
    assert!(!f.log.exists());
}

fn wait_for(tty: &mut File, label: &str) {
    let mut output = Vec::new();
    while !String::from_utf8_lossy(&output).contains(label) {
        let mut fds = [PollFd::new(tty.as_fd(), PollFlags::POLLIN)];
        assert_eq!(poll(&mut fds, 2000u16).unwrap(), 1, "Waiting for {label}");
        let mut buf = [0; 4096];
        let n = tty.read(&mut buf).unwrap();
        assert!(n > 0);
        output.extend_from_slice(&buf[..n]);
    }
}

#[test]
fn current_is_focusable_and_escape_cancels_name() {
    let f = Fixture::new();
    f.first();
    let pty = openpty(None, None).unwrap();
    let mut tty = File::from(pty.master);
    let slave = File::from(pty.slave);
    let settings = tcgetattr(&slave).unwrap();
    let mut child = f
        .command()
        .stdin(slave.try_clone().unwrap())
        .stdout(slave.try_clone().unwrap())
        .stderr(slave.try_clone().unwrap())
        .spawn()
        .unwrap();
    wait_for(&mut tty, "› work (current)");
    let second = f.command().stdin(Stdio::null()).output().unwrap();
    assert!(!second.status.success());
    assert!(String::from_utf8_lossy(&second.stderr).contains("Another account operation"));
    tty.write_all(b"\r").unwrap();
    wait_for(&mut tty, "› work (current)");
    tty.write_all(b"\x1b[B\r").unwrap();
    wait_for(&mut tty, "Esc Cancel");
    tty.write_all(b"partial\x1b").unwrap();
    wait_for(&mut tty, "› work (current)");
    tty.write_all(b"q").unwrap();
    assert!(child.wait().unwrap().success());
    assert_eq!(tcgetattr(&slave).unwrap(), settings);
    assert!(!f.log.exists() && !f.saved("partial").exists());
}

#[test]
fn version_flags_work_without_a_profile() {
    let f = Fixture::new();
    for flag in ["-v", "-V", "--version"] {
        assert_eq!(
            f.invoke(&[flag], "", None),
            concat!("codex-acc ", env!("CARGO_PKG_VERSION"), "\n")
        );
    }
    assert!(!f.home.join(".codex-account").exists());
}
