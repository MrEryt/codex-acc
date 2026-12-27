use crate::{
    rpc,
    store::{self, Auth, Profiles, Store},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    fs,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Window {
    pub left: u8,
    pub reset: Option<u64>,
}
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Usage {
    #[serde(default)]
    fingerprint: String,
    pub updated: Option<u64>,
    pub windows: [Option<Window>; 2],
    pub failed: bool,
    pub login: bool,
}
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
pub fn interval(secs: u64) -> String {
    let m = secs / 60;
    if m >= 1440 {
        format!("{}d {}h", m / 1440, m % 1440 / 60)
    } else if m >= 60 {
        format!("{}h {}m", m / 60, m % 60)
    } else if m > 0 {
        format!("{m}m")
    } else {
        "<1m".into()
    }
}
impl Usage {
    pub fn window_text(&self, i: usize) -> String {
        match &self.windows[i] {
            None => "—".into(),
            Some(w) if w.reset.is_some_and(|t| t <= now()) => "Reset passed".into(),
            Some(w) => format!(
                "{}% left  {}",
                w.left,
                w.reset
                    .map(|t| format!("resets in {}", interval(t.saturating_sub(now()))))
                    .unwrap_or_default()
            ),
        }
    }

    pub fn load(store: &Store, name: &str, auth: &Auth) -> Self {
        fs::read(store.cache(name))
            .ok()
            .and_then(|b| serde_json::from_slice::<Self>(&b).ok())
            .filter(|u| {
                u.fingerprint == auth.fingerprint()
                    && u.windows.iter().flatten().all(|w| w.left <= 100)
            })
            .unwrap_or_default()
    }
    pub fn public(&self) -> Value {
        json!({"updated":self.updated,"five_hour":self.windows[0],"weekly":self.windows[1],"failed":self.failed,"login_required":self.login})
    }
    fn parse(data: &Value) -> Result<Self> {
        let limits = data
            .pointer("/rateLimitsByLimitId/codex")
            .filter(|v| v.is_object())
            .unwrap_or(&data["rateLimits"]);
        ensure!(
            limits.is_object() && limits["limitId"].as_str().is_none_or(|s| s == "codex"),
            "Missing limits"
        );
        let mut result = Self {
            updated: Some(now()),
            ..Self::default()
        };
        for key in ["primary", "secondary"] {
            let w = &limits[key];
            let idx = match w["windowDurationMins"].as_i64() {
                Some(300) => 0,
                Some(10080) => 1,
                _ => continue,
            };
            let Some(used) = w["usedPercent"].as_u64() else {
                continue;
            };
            result.windows[idx] = Some(Window {
                left: 100 - used.min(100) as u8,
                reset: w["resetsAt"].as_u64(),
            });
        }
        ensure!(
            result.windows.iter().any(Option::is_some),
            "No supported limit windows"
        );
        Ok(result)
    }
    pub fn status(&self, action: &str) -> String {
        if self.login {
            return "Login required".into();
        }
        if self.failed {
            return if self.updated.is_some() {
                format!("Refresh failed · Showing cached data · {action} to retry")
            } else {
                format!("Refresh failed · {action} to retry")
            };
        }
        let Some(updated) = self.updated else {
            return format!("{action} to load");
        };
        if self
            .windows
            .iter()
            .flatten()
            .any(|w| w.reset.is_some_and(|t| t <= now()))
        {
            return format!("Reset passed · {action} to refresh");
        }
        let age = now().saturating_sub(updated);
        if age < 60 {
            "Updated just now".into()
        } else if age < 900 {
            format!("Updated {} ago", interval(age))
        } else {
            format!("⚠ Updated {} ago · {action} to refresh", interval(age))
        }
    }
}

fn fetch(
    store: &Store,
    name: &str,
    original: &Auth,
    active: Option<&Auth>,
    cancel: &AtomicBool,
) -> Result<Usage> {
    let mut cmd = rpc::codex();
    let dir = tempfile::Builder::new()
        .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .tempdir_in(&store.root)?;
    let temp = dir.path().join("auth.json");
    let preferred = active.filter(|a| store.prefer_live(name, original, a));
    let use_live = preferred.is_some() && store.live == store.home.join("auth.json");
    let home = if let Some(current) = preferred.filter(|_| use_live) {
        store.check(Some(current))?;
        store.home.as_path()
    } else {
        let source = preferred.unwrap_or(original);
        store::write(&temp, &source.raw, false)?;
        dir.path()
    };
    cmd.env("CODEX_HOME", home).current_dir(home).args([
        "app-server",
        "-c",
        "cli_auth_credentials_store=\"file\"",
    ]);
    let response = rpc::request(
        &mut cmd,
        "account/rateLimits/read",
        json!({"excludeResetCreditDetails":true}),
        Duration::from_secs(25),
        cancel,
    );
    // The CLI may rotate credentials even when the subsequent request fails.
    let after = if use_live {
        store.live()?.context("Session ended")?
    } else {
        Auth::read(&temp)?
    };
    ensure!(original.matches(&after), "Session changed");
    ensure!(
        Auth::read(&store.snapshot(name))? == *original,
        "Profile changed"
    );
    // A temp home may be the only copy of a rotated token. Equal timestamps
    // (including two missing timestamps) do not rule out a rotation.
    let rotated = ["access_token", "refresh_token"]
        .iter()
        .any(|key| after.data["tokens"][key] != original.data["tokens"][key]);
    if after.refreshed > original.refreshed || (after.refreshed == original.refreshed && rotated) {
        store::write(&store.snapshot(name), &after.raw, true)?;
    }
    Usage::parse(&response?)
}

fn refresh(
    store: &Store,
    name: &str,
    auth: &Auth,
    live: Option<&Auth>,
    cancel: &AtomicBool,
) -> Result<Usage> {
    let mut usage = match fetch(store, name, auth, live, cancel) {
        Ok(value) => value,
        Err(err) => {
            ensure!(!cancel.load(Ordering::Relaxed), "Cancelled");
            let mut cached = Usage::load(store, name, auth);
            cached.failed = true;
            cached.login = err.to_string() == "Login required";
            cached
        }
    };
    usage.fingerprint = auth.fingerprint();
    ensure!(
        Auth::read(&store.snapshot(name))?.matches(auth),
        "Profile changed"
    );
    store::write(&store.cache(name), &serde_json::to_vec(&usage)?, true)?;
    Ok(usage)
}

#[derive(Default)]
pub struct Batch {
    waiting: VecDeque<(String, Auth, Option<Auth>)>,
    running: Vec<(String, JoinHandle<Result<Usage>>)>,
    cancel: Arc<AtomicBool>,
    total: usize,
}
impl Batch {
    pub fn start(
        profiles: &Profiles,
        current: Option<&str>,
        live: Option<&Auth>,
        only: Option<&str>,
    ) -> Self {
        let mut batch = Self::default();
        for (name, auth) in profiles {
            if !auth.api && only.is_none_or(|s| s == name) {
                let active = live.filter(|_| current == Some(name));
                batch
                    .waiting
                    .push_back((name.clone(), auth.clone(), active.cloned()));
            }
        }
        batch.total = batch.waiting.len();
        batch
    }
    pub fn pending(&self, name: &str) -> bool {
        self.running.iter().any(|(n, _)| n == name)
            || self.waiting.iter().any(|(n, _, _)| n == name)
    }
    pub fn progress(&self) -> Option<String> {
        let left = self.running.len() + self.waiting.len();
        (left > 0).then(|| format!("Refreshing usage… {}/{}", self.total - left, self.total))
    }
    pub fn poll(&mut self, store: &Store, results: &mut BTreeMap<String, Usage>) -> Result<()> {
        while let Some(i) = self.running.iter().position(|(_, t)| t.is_finished()) {
            let (n, t) = self.running.swap_remove(i);
            let u = t
                .join()
                .map_err(|_| anyhow::anyhow!("Usage worker stopped"))??;
            results.insert(n, u);
        }
        while self.running.len() < 3 {
            let Some((name, auth, live)) = self.waiting.pop_front() else {
                break;
            };
            let cancel = self.cancel.clone();
            let store = store.clone();
            self.running.push((
                name.clone(),
                thread::spawn(move || refresh(&store, &name, &auth, live.as_ref(), &cancel)),
            ));
        }
        Ok(())
    }
}
impl Drop for Batch {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        for (_, worker) in self.running.drain(..) {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_windows_and_reset() {
        let mut u=Usage::parse(&json!({"rateLimits":{"primary":{"usedPercent":90,"windowDurationMins":300,"resetsAt":1},"secondary":null}})).unwrap();
        assert_eq!(u.windows[0].as_ref().unwrap().left, 10);
        assert!(u.windows[1].is_none());
        assert_eq!(u.window_text(0), "Reset passed");
        assert_eq!(
            u.status("Press Ctrl+R"),
            "Reset passed · Press Ctrl+R to refresh"
        );
        u.windows[0] = None;
        u.updated = Some(now() - 901);
        assert!(
            u.status("Press Ctrl+R")
                .ends_with("Press Ctrl+R to refresh")
        );
        assert!(
            Usage::parse(
                &json!({"rateLimits":{"primary":{"usedPercent":1,"windowDurationMins":15}}})
            )
            .is_err()
        );
    }
}
