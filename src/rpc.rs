use crate::store::Auth;
use anyhow::{Context, Result, bail, ensure};
use nix::poll::{PollFd, PollFlags, poll};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    os::fd::AsFd,
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

pub fn codex() -> Command {
    let mut cmd = Command::new("codex");
    for key in ["OPENAI_API_KEY", "CODEX_API_KEY", "CODEX_ACCESS_TOKEN"] {
        cmd.env_remove(key);
    }
    cmd
}

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub fn request(
    cmd: &mut Command,
    method: &str,
    params: Value,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<Value> {
    let deadline = Instant::now() + timeout;
    let mut server = Server(
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?,
    );
    let mut input = server.0.stdin.take().unwrap();
    let mut output = server.0.stdout.take().unwrap();
    writeln!(
        input,
        "{}",
        json!({"id":1,"method":"initialize","params":{"clientInfo":{"name":"codex_acc","version":env!("CARGO_PKG_VERSION")}}})
    )?;
    let mut line = Vec::new();
    let mut expected = 1;
    let mut buf = [0; 8192];
    loop {
        ensure!(!cancel.load(Ordering::Relaxed), "Cancelled");
        ensure!(Instant::now() < deadline, "Codex request timed out.");
        if poll(&mut [PollFd::new(output.as_fd(), PollFlags::POLLIN)], 75u16)? == 0 {
            continue;
        }
        let n = output.read(&mut buf)?;
        ensure!(n > 0, "Codex disconnected.");
        for &byte in &buf[..n] {
            if byte != b'\n' {
                ensure!(line.len() < 2_000_000, "Response too large.");
                line.push(byte);
                continue;
            }
            let msg: Value = serde_json::from_slice(&line).unwrap_or_default();
            line.clear();
            if msg["id"] != expected || msg.get("method").is_some() {
                continue;
            }
            if let Some(err) = msg.get("error") {
                // Only surface known classifications, never the upstream text.
                let message = err["message"].as_str().unwrap_or("").to_ascii_lowercase();
                if err["code"] == 401
                    || err["data"]["statusCode"] == 401
                    || [
                        "not logged in",
                        "login required",
                        "unauthorized",
                        "refresh token expired",
                        "refresh token has expired",
                        "sign in again",
                    ]
                    .iter()
                    .any(|s| message.contains(s))
                {
                    bail!("Login required")
                }
                bail!("Codex request failed.")
            }
            let result = msg.get("result").context("Missing response")?;
            if expected == 2 {
                return Ok(result.clone());
            }
            writeln!(input, "{}", json!({"method":"initialized","params":{}}))?;
            writeln!(input, "{}", json!({"id":2,"method":method,"params":params}))?;
            expected = 2;
        }
    }
}

pub fn verify(auth: &Auth) -> Result<bool> {
    let start = Instant::now();
    loop {
        let mut cmd = codex();
        cmd.args(["app-server", "proxy"]);
        match request(
            &mut cmd,
            "account/read",
            json!({"refreshToken":false}),
            Duration::from_secs(2),
            &AtomicBool::new(false),
        ) {
            Ok(data) => {
                let account = &data["account"];
                if auth.api {
                    ensure!(
                        account["type"] == "apiKey",
                        "Daemon authentication mode differs."
                    );
                    return Ok(false);
                }
                ensure!(
                    account["type"] == "chatgpt",
                    "Daemon did not report a ChatGPT session."
                );
                let mail = account["email"].as_str().zip(auth.email.as_deref());
                if let Some((a, b)) = mail {
                    ensure!(
                        a.eq_ignore_ascii_case(b),
                        "Daemon email differs from the selected profile."
                    )
                }
                let user = data["userId"].as_str().zip(auth.owner.as_deref());
                let workspace = account["accountId"]
                    .as_str()
                    .or(data["accountId"].as_str())
                    .zip(auth.workspace.as_deref());
                for (a, b) in [user, workspace].into_iter().flatten() {
                    ensure!(a == b, "Daemon identity differs from the selected profile.")
                }
                return Ok(workspace.is_some() && (user.is_some() || mail.is_some()));
            }
            Err(_) if start.elapsed() < Duration::from_secs(2) => {
                std::thread::sleep(Duration::from_millis(250))
            }
            Err(_) => bail!("Could not verify the daemon account through codex app-server proxy."),
        }
    }
}
