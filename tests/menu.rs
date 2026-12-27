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
if [ "$1" = app-server ] && [ "$2" = proxy ]; then
    echo proxy >> "$HOME/log"
    exit 1
fi
if [ "$1" = app-server ] && [ "$2" != daemon ]; then
    read -r line
    echo '{"id":1,"result":{}}'
    read -r line
    read -r line
    case "$line" in
      *account/rateLimits/read*)
        echo usage >> "$HOME/log"
        if [ -f "$HOME/rotate" ]; then
            read -r rotated < "$HOME/rotate"
            printf %s "$rotated" > "$CODEX_HOME/auth.json"
        fi
        if [ -f "$HOME/hang" ]; then
            read -r line
        elif [ -f "$HOME/refuse" ]; then
            echo '{"id":2,"error":{"code":401,"message":"super-secret"}}'
        else
            echo '{"id":2,"result":{"rateLimitsByLimitId":{"codex":{"secondary":{"usedPercent":18,"windowDurationMins":300,"resetsAt":4102444800},"primary":{"usedPercent":88,"windowDurationMins":10080}}}}}'
        fi ;;
    esac
    exit 0
fi
test "$*" = "app-server daemon restart"
echo restart >> "$HOME/log"
if [ -n "${RESTART_AUTH:-}" ]; then
    printf %s "$RESTART_AUTH" > "$CODEX_HOME/auth.json"
fi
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

#[test]
fn explicit_refresh_only_preserves_last_good_values() {
    let f = Fixture::new();
    f.first();
    fs::write(f.saved("second"), auth("second", "other")).unwrap();
    let before = fs::read(&f.live).unwrap();
    assert!(
        f.invoke(&["show", "work"], "", None)
            .contains("Run codex-acc usage work to load")
    );
    assert!(!f.log.exists());
    let out = f.invoke(&["usage", "--all"], "", None);
    assert_eq!(out.matches("82% left").count(), 2);
    assert_eq!(out.matches("12% left").count(), 2);
    assert_eq!(fs::read(&f.live).unwrap(), before);
    fs::write(f.root.path().join("refuse"), "").unwrap();
    let err = f.invoke(&["usage", "work"], "", Some(("TEST", "1")));
    assert!(err.contains("Login required") && !err.contains("super-secret"));
    f.invoke(&["rename", "work", "personal"], "", None);
    assert!(
        f.invoke(&["show", "personal"], "", None)
            .contains("82% left")
    );
    assert_eq!(fs::read_to_string(&f.log).unwrap().lines().count(), 3);
}

#[test]
fn rename_current_and_delete_only_inactive() {
    let f = Fixture::new();
    f.first();
    fs::copy(&f.live, f.saved("work-backup")).unwrap();
    f.invoke(&["rename", "work", "office"], "", None);
    assert!(f.saved("office-backup").exists() && !f.saved("work-backup").exists());
    assert_eq!(f.invoke(&["current"], "", None), "office\n");
    assert!(
        f.invoke(&["remove", "office"], "", Some(("TEST", "1")))
            .contains("Switch accounts")
    );
    assert!(f.saved("office").exists());
    fs::write(f.saved("other"), auth("other", "token")).unwrap();
    f.invoke(&["remove", "other"], "n\n", None);
    assert!(f.saved("other").exists());
    f.invoke(&["remove", "other"], "y\n", None);
    assert!(!f.saved("other").exists() && !f.log.exists());
}

#[test]
fn relogin_validates_identity_and_switch_skips_proxy() {
    let f = Fixture::new();
    f.first();
    f.invoke(
        &["login", "work"],
        "",
        Some(("LOGIN", &auth("other", "wrong"))),
    );
    assert_eq!(
        fs::read_to_string(&f.live).unwrap(),
        auth("first", "initial")
    );
    fs::write(f.saved("other"), auth("second", "old")).unwrap();
    f.invoke(&["login", "other", "--device-auth"], "", None);
    assert_eq!(
        fs::read_to_string(f.saved("other")).unwrap(),
        auth("second", "initial")
    );
    let output = f.menu("1\n");
    assert!(output.contains("✓ Codex daemon restarted"));
    assert!(output.contains("try restarting the application"));
    assert!(!output.contains("Warning:"));
    assert_eq!(
        fs::read_to_string(&f.log).unwrap(),
        "login\nlogin\nrestart\n"
    );
}

#[test]
fn profile_data_does_not_leak_in_json() {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    let f = Fixture::new();
    let payload=URL_SAFE_NO_PAD.encode(br#"{"email":"alex@example.com","https://api.openai.com/auth":{"chatgpt_plan_type":"plus"}}"#);
    let jwt = format!("header.{payload}.signature");
    let data = serde_json::json!({"tokens":{"access_token":"TOP_SECRET","id_token":jwt}});
    fs::write(&f.live, data.to_string()).unwrap();
    f.menu("\n");
    let out = f.invoke(&["list", "--json"], "", None);
    assert!(out.contains("alex@example.com") && out.contains("plus"));
    assert!(!out.contains("TOP_SECRET") && !out.contains(&payload));
    fs::write(f.home.join(".codex-account/.hide-email"), "1").unwrap();
    for args in [["list", "--json"], ["show", "default"]] {
        let out = f.invoke(&args, "", None);
        assert!(out.contains("a***@***.***"));
        assert!(!out.contains("alex") && !out.contains("example.com"));
    }
    assert!(!f.log.exists());
}

#[test]
fn protect_existing_credentials() {
    let f = Fixture::new();
    f.first();
    f.invoke(&["save", "duplicate"], "", Some(("TEST", "1")));
    fs::write(&f.live, auth("other", "wrong")).unwrap();
    f.invoke(&["save", "work"], "", Some(("TEST", "1")));
    assert_eq!(
        fs::read_to_string(f.saved("work")).unwrap(),
        auth("first", "initial")
    );
    fs::write(
        f.home.join("config.toml"),
        "cli_auth_credentials_store = 'keyring'",
    )
    .unwrap();
    assert!(f.invoke(&[], "", Some(("TEST", "1"))).contains("requires"));
}

fn archive(f: &Fixture, entries: &[(&str, &str, &str)]) -> String {
    let path = f.root.path().join("import.json");
    let mut profiles = vec![];
    for (n, user, token) in entries {
        let a: serde_json::Value = serde_json::from_str(&auth(user, token)).unwrap();
        profiles.push(serde_json::json!({"name":n,"auth":a}));
    }
    fs::write(
        &path,
        serde_json::json!({"version":1,"profiles":profiles}).to_string(),
    )
    .unwrap();
    path.display().to_string()
}

#[test]
fn import_avoids_name_collisions_and_preserves_sessions() {
    let f = Fixture::new();
    f.first();
    let file = archive(
        &f,
        &[
            ("work", "other", "new"),
            ("work-2", "third", "another"),
            ("alias", "first", "initial"),
            ("home", "first", "separate"),
        ],
    );
    let out = f.invoke(&["import", &file], "3\ny\n", None);
    assert!(out.contains("3 new · 0 updated · 1 skipped"));
    assert!(f.saved("work-3").exists() && f.saved("work-2").exists() && f.saved("home").exists());
    assert!(!f.saved("alias").exists());
    assert_eq!(f.invoke(&["current"], "", None), "work\n");
    f.invoke(&["switch", "home"], "", None);
    assert_eq!(f.invoke(&["current"], "", None), "home\n");
    assert!(!f.log.exists());
}

#[test]
fn imported_replacement_survives_switch() {
    let f = Fixture::new();
    f.first();
    let file = archive(
        &f,
        &[("home", "first", "new"), ("office", "second", "other")],
    );
    f.invoke(&["import", &file], "2\ny\n", None);
    assert_eq!(
        fs::read_to_string(&f.live).unwrap(),
        auth("first", "initial")
    );
    assert!(!f.log.exists());
    f.menu("1\n");
    assert_eq!(
        fs::read_to_string(f.saved("work")).unwrap(),
        auth("first", "new")
    );
    f.menu("1\n");
    assert_eq!(fs::read_to_string(&f.live).unwrap(), auth("first", "new"));
}

#[test]
fn import_cancel_and_invalid_archive_leave_no_profiles() {
    let f = Fixture::new();
    fs::write(&f.live, auth("first", "initial")).unwrap();
    let file = archive(&f, &[("personal", "second", "other")]);
    f.invoke(&["import", &file], "n\n", None);
    assert!(!f.saved("default").exists() && !f.saved("personal").exists());
    let bad = archive(
        &f,
        &[("personal", "second", "other"), ("../bad", "bad", "bad")],
    );
    f.invoke(&["import", &bad], "y\n", Some(("TEST", "1")));
    assert!(!f.saved("default").exists() && !f.saved("personal").exists());
}

#[test]
fn exported_file_is_private_and_requires_confirmation() {
    let f = Fixture::new();
    f.first();
    let file = f.root.path().join("accounts.json");
    let path = file.to_str().unwrap();
    let args = ["export", "--all", "-o", path];
    f.invoke(&args, "\n", None);
    assert!(!file.exists());
    let output = f.invoke(&args, "y\n", None);
    assert!(!output.contains("initial") && output.contains("unencrypted"));
    assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    let other = Fixture::new();
    other.invoke(&["import", path], "y\n", None);
    assert!(other.saved("work").exists() && !other.live.exists());
    fs::write(&file, "keep").unwrap();
    f.invoke(&args, "y\nn\n", None);
    assert_eq!(fs::read_to_string(file).unwrap(), "keep");
}

#[test]
fn last_refresh_has_priority_over_an_older_live_copy() {
    let f = Fixture::new();
    f.first();
    let mut data: serde_json::Value = serde_json::from_str(&auth("first", "old")).unwrap();
    data["last_refresh"] = "2025-01-01T10:00:00+06:00".into();
    fs::write(&f.live, data.to_string()).unwrap();
    data["last_refresh"] = "2025-01-01T05:00:00Z".into();
    data["tokens"]["access_token"] = "new".into();
    fs::write(f.saved("work"), data.to_string()).unwrap();
    fs::write(f.saved("other"), auth("second", "second")).unwrap();
    f.menu("1\n");
    assert_eq!(
        fs::read_to_string(f.saved("work")).unwrap(),
        data.to_string()
    );
}

#[test]
fn refresh_is_manual_and_cancellable() {
    let f = Fixture::new();
    f.first();
    let pty = openpty(None, None).unwrap();
    let mut tty = File::from(pty.master);
    let slave = File::from(pty.slave);
    let mut child = f
        .command()
        .stdin(slave.try_clone().unwrap())
        .stdout(slave.try_clone().unwrap())
        .stderr(slave.try_clone().unwrap())
        .spawn()
        .unwrap();
    wait_for(&mut tty, "Press Ctrl+R to load");
    assert!(!f.log.exists());
    tty.write_all(b"R").unwrap();
    wait_for(&mut tty, "Updated just now");
    tty.write_all(b"H").unwrap();
    wait_for(&mut tty, "H Show");
    assert!(f.home.join(".codex-account/.hide-email").exists());
    fs::write(f.root.path().join("hang"), "").unwrap();
    tty.write_all(b"rr").unwrap();
    wait_for(&mut tty, "Loading");
    for _ in 0..100 {
        if fs::read_to_string(&f.log).unwrap().lines().count() > 1 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    tty.write_all(b"q").unwrap();
    for _ in 0..50 {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success());
            assert_eq!(fs::read_to_string(&f.log).unwrap(), "usage\nusage\n");
            assert!(f.invoke(&["show", "work"], "", None).contains("82% left"));
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    child.kill().unwrap();
    child.wait().unwrap();
    panic!("Refresh did not stop");
}

#[test]
fn switching_detects_local_session_change_during_restart() {
    let f = Fixture::new();
    f.first();
    fs::write(f.saved("personal"), auth("second", "other")).unwrap();
    let output = f.invoke(
        &[],
        "1\n",
        Some(("RESTART_AUTH", &auth("third", "unexpected"))),
    );
    assert!(output.contains("The local session changed during restart."));
    assert_eq!(fs::read_to_string(&f.log).unwrap(), "restart\n");
}

#[test]
fn ctrl_r_refreshes_only_the_highlighted_profile() {
    let f = Fixture::new();
    f.first();
    fs::write(f.saved("personal"), auth("second", "other")).unwrap();
    let pty = openpty(None, None).unwrap();
    let mut tty = File::from(pty.master);
    let slave = File::from(pty.slave);
    let mut child = f
        .command()
        .stdin(slave.try_clone().unwrap())
        .stdout(slave.try_clone().unwrap())
        .stderr(slave)
        .spawn()
        .unwrap();
    wait_for(&mut tty, "› personal");
    tty.write_all(b"\x12").unwrap();
    wait_for(&mut tty, "Updated just now");
    let cache = f.home.join(".codex-account/usage");
    assert!(cache.join("personal.json").exists());
    assert!(!cache.join("work.json").exists());
    assert_eq!(fs::read_to_string(&f.log).unwrap(), "usage\n");
    tty.write_all(b"jj").unwrap();
    wait_for(&mut tty, "› Add account");
    tty.write_all(b"\x12k").unwrap();
    wait_for(&mut tty, "Press Ctrl+R to load");
    for key in [b"r", b"R"] {
        tty.write_all(key).unwrap();
        wait_for(&mut tty, "Updated just now");
        assert!(cache.join("work.json").exists());
    }
    tty.write_all(b"q").unwrap();
    assert!(child.wait().unwrap().success());
    assert_eq!(fs::read_to_string(&f.log).unwrap().lines().count(), 5);
    assert_eq!(f.invoke(&["current"], "", None), "work\n");
}

fn dated(token: &str, day: u8) -> String {
    let mut data: serde_json::Value = serde_json::from_str(&auth("first", token)).unwrap();
    data["last_refresh"] = format!("2026-01-{day:02}T00:00:00Z").into();
    data["tokens"]["refresh_token"] = format!("refresh-{token}").into();
    data.to_string()
}

#[test]
fn cli_switch_preserves_rotated_credentials() {
    let f = Fixture::new();
    f.first();
    fs::write(f.saved("work"), dated("old", 1)).unwrap();
    fs::write(&f.live, dated("fresh", 2)).unwrap();
    fs::write(f.saved("home"), auth("other", "home")).unwrap();
    f.invoke(&["switch", "home"], "", None);
    assert_eq!(
        fs::read_to_string(f.saved("work")).unwrap(),
        dated("fresh", 2)
    );
    f.invoke(&["work"], "", None);
    assert_eq!(fs::read_to_string(&f.live).unwrap(), dated("fresh", 2));
    f.invoke(&["home"], "", None);
    assert_eq!(
        fs::read_to_string(f.saved("work-backup")).unwrap(),
        dated("fresh", 2)
    );
    assert!(!f.log.exists());
}

#[test]
fn switch_activates_newer_saved_credentials() {
    let f = Fixture::new();
    f.first();
    fs::write(f.saved("work"), dated("new", 2)).unwrap();
    fs::write(&f.live, dated("old", 1)).unwrap();
    f.invoke(&["switch", "work"], "", None);
    assert_eq!(fs::read_to_string(&f.live).unwrap(), dated("new", 2));
    assert_eq!(
        fs::read_to_string(f.saved("work-backup")).unwrap(),
        dated("old", 1)
    );
    fs::write(&f.live, dated("latest", 3)).unwrap();
    f.invoke(&["switch", "work"], "", None);
    assert_eq!(fs::read_to_string(&f.live).unwrap(), dated("latest", 3));
}

#[test]
fn import_keep_both_preserves_refreshed_active_session() {
    let f = Fixture::new();
    f.first();
    fs::write(&f.live, dated("fresh", 3)).unwrap();
    let file = archive(&f, &[("home", "first", "other")]);
    f.invoke(&["import", &file], "3\nn\n", None);
    assert_eq!(
        fs::read_to_string(f.saved("work")).unwrap(),
        auth("first", "initial")
    );
    assert!(!f.saved("home").exists());
    f.invoke(&["import", &file], "3\ny\n", None);
    assert_eq!(f.invoke(&["current"], "", None), "work\n");
    f.invoke(&["switch", "home"], "", None);
    assert_eq!(fs::read_to_string(&f.live).unwrap(), auth("first", "other"));
    f.invoke(&["work"], "", None);
    assert_eq!(fs::read_to_string(&f.live).unwrap(), dated("fresh", 3));
}

#[test]
fn import_keep_both_cannot_overwrite_pending_session() {
    let f = Fixture::new();
    f.first();
    let file = archive(&f, &[("work", "first", "pending")]);
    f.invoke(&["import", &file], "2\ny\n", None);
    let file = archive(&f, &[("home", "first", "other")]);
    assert!(
        f.invoke(&["import", &file], "3\n", Some(("TEST", "1")))
            .contains("ambiguous")
    );
    assert!(!f.saved("home").exists());
    f.invoke(&["switch", "work"], "", None);
    assert_eq!(
        fs::read_to_string(&f.live).unwrap(),
        auth("first", "pending")
    );
}

#[test]
fn usage_all_skips_api_keys() {
    let f = Fixture::new();
    f.first();
    fs::write(f.saved("api"), r#"{"OPENAI_API_KEY":"fake"}"#).unwrap();
    let out = f.invoke(&["usage", "--all"], "", None);
    assert!(out.contains("N/A") && out.contains("82% left"));
    assert_eq!(fs::read_to_string(&f.log).unwrap(), "usage\n");
    f.invoke(&["usage", "api"], "", Some(("TEST", "1")));
}

#[test]
fn refresh_preserves_rotated_tokens_even_on_rpc_failure() {
    let f = Fixture::new();
    f.first();
    let rotate = f.root.path().join("rotate");
    fs::write(f.saved("home"), auth("other", "old")).unwrap();
    fs::write(&rotate, format!("{}\n", auth("other", "new"))).unwrap();
    f.invoke(&["usage", "home"], "", None);
    assert_eq!(
        fs::read_to_string(f.saved("home")).unwrap(),
        auth("other", "new")
    );
    fs::write(f.root.path().join("refuse"), "").unwrap();
    fs::write(&rotate, format!("{}\n", auth("other", "latest"))).unwrap();
    f.invoke(&["usage", "home"], "", Some(("TEST", "1")));
    assert_eq!(
        fs::read_to_string(f.saved("home")).unwrap(),
        auth("other", "latest")
    );
    fs::write(&rotate, format!("{}\n", auth("wrong", "foreign"))).unwrap();
    f.invoke(&["usage", "home"], "", Some(("TEST", "1")));
    assert_eq!(
        fs::read_to_string(f.saved("home")).unwrap(),
        auth("other", "latest")
    );
    assert_eq!(
        fs::read_to_string(&f.live).unwrap(),
        auth("first", "initial")
    );
}

#[test]
fn corrupted_profile_does_not_block_healthy_profiles() {
    let f = Fixture::new();
    f.first();
    fs::write(f.saved("bad"), "{").unwrap();
    let root = f.home.join(".codex-account");
    let metadata = [root.join("usage/bad.json"), root.join("pending/bad")];
    for path in &metadata {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "old").unwrap();
    }
    fs::write(f.saved("bad-backup"), auth("other", "recover")).unwrap();
    fs::write(f.saved("home"), auth("second", "home")).unwrap();
    let out = f.invoke(&["list"], "", None);
    assert!(out.contains("cannot load profile 'bad'") && out.contains("* work"));
    assert!(f.menu("\n").contains("unreadable"));
    f.invoke(&["switch", "home"], "", None);
    f.invoke(&["rename", "work", "BAD"], "", Some(("TEST", "1")));
    let file = archive(&f, &[("bad", "third", "imported")]);
    f.invoke(&["import", &file], "y\n", None);
    assert!(f.saved("bad-2").exists());
    f.invoke(&["remove", "bad"], "n\n", None);
    assert_eq!(fs::read_to_string(f.saved("bad")).unwrap(), "{");
    f.invoke(&["remove", "bad"], "y\n", None);
    assert!(!f.saved("bad").exists());
    assert!(metadata.iter().all(|path| !path.exists()));
    f.invoke(&["save", "bad"], "", Some(("TEST", "1")));
    fs::write(&f.live, auth("new", "session")).unwrap();
    f.invoke(&["save", "bad"], "", None);
    assert_eq!(
        fs::read_to_string(f.saved("bad")).unwrap(),
        auth("new", "session")
    );
    assert_eq!(
        fs::read_to_string(f.saved("bad-backup")).unwrap(),
        auth("other", "recover")
    );
}

#[test]
fn delete_key_requires_confirmation_and_protects_active_profile() {
    let f = Fixture::new();
    f.first();
    fs::write(f.saved("home"), auth("other", "token")).unwrap();
    let pty = openpty(None, None).unwrap();
    let mut tty = File::from(pty.master);
    let slave = File::from(pty.slave);
    let mut child = f
        .command()
        .stdin(slave.try_clone().unwrap())
        .stdout(slave.try_clone().unwrap())
        .stderr(slave)
        .spawn()
        .unwrap();

    wait_for(&mut tty, "› home");
    tty.write_all(b"dDj").unwrap();
    wait_for(&mut tty, "› work (current)");
    tty.write_all(b"\x1b[3~").unwrap();
    wait_for(
        &mut tty,
        "Switch accounts before removing the active profile",
    );
    tty.write_all(b"k\x1b[3~").unwrap();
    wait_for(&mut tty, "Delete local profile 'home'");
    tty.write_all(b"n\r").unwrap();
    wait_for(&mut tty, "› home");
    assert!(f.saved("home").exists());
    tty.write_all(b"\x1b[3~").unwrap();
    wait_for(&mut tty, "Delete local profile 'home'");
    tty.write_all(b"y\r").unwrap();
    wait_for(&mut tty, "› work (current)");
    tty.write_all(b"q").unwrap();
    assert!(child.wait().unwrap().success());
    assert!(f.saved("work").exists() && !f.saved("home").exists());
}
