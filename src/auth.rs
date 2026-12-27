use crate::store::Profiles;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{fs, path::Path};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

#[derive(Clone, PartialEq)]
pub struct Auth {
    pub raw: Vec<u8>,
    pub data: Value,
    pub email: Option<String>,
    pub plan: Option<String>,
    pub refreshed: Option<OffsetDateTime>,
    pub workspace: Option<String>,
    pub owner: Option<String>,
    pub api: bool,
}

fn field(value: &Value, key: &str) -> Option<String> {
    value
        .pointer(key)?
        .as_str()
        .filter(|v| !v.trim().is_empty())
        .map(str::to_owned)
}

pub fn clean(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(160).collect()
}

// Claims are display and local matching hints, never proof of authentication.
fn claims(data: &Value) -> Option<Value> {
    let token = data.pointer("/tokens/id_token")?.as_str()?;
    let payload = token.split('.').nth(1)?.trim_end_matches('=');
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).ok()?).ok()
}

impl Auth {
    pub fn read(path: &Path) -> Result<Self> {
        let raw = fs::read(path).with_context(|| format!("Cannot read {}", path.display()))?;
        Self::parse(raw).with_context(|| format!("Invalid credentials in {}", path.display()))
    }
    pub fn parse(raw: Vec<u8>) -> Result<Self> {
        let data: Value = serde_json::from_slice(&raw)
            .ok()
            .context("Invalid credential JSON")?;
        let api = field(&data, "/tokens/access_token").is_none();
        ensure!(
            !api || field(&data, "/OPENAI_API_KEY").is_some(),
            "Missing credentials"
        );
        ensure!(
            data.get("auth_mode").is_none_or(|v| v.is_null()
                || matches!(
                    (v.as_str(), api),
                    (Some("chatgpt"), false) | (Some("apikey"), true)
                )),
            "Unsupported or inconsistent authentication mode."
        );
        let jwt = claims(&data).unwrap_or_default();
        let info = &jwt["https://api.openai.com/auth"];
        let workspace =
            field(&data, "/tokens/account_id").or_else(|| field(info, "/chatgpt_account_id"));
        let owner = field(info, "/chatgpt_user_id")
            .or_else(|| field(&data, "/tokens/login_owner_id"))
            .or_else(|| field(&jwt, "/sub"));
        let refreshed =
            field(&data, "/last_refresh").and_then(|v| OffsetDateTime::parse(&v, &Rfc3339).ok());
        let email = field(&jwt, "/email").map(|v| clean(&v));
        let plan = field(info, "/chatgpt_plan_type").map(|v| clean(&v));
        Ok(Self {
            raw,
            data,
            api,
            email,
            workspace,
            owner,
            plan,
            refreshed,
        })
    }
    pub fn address(&self, hidden: bool) -> Option<String> {
        let mail = self.email.as_ref()?;
        if !hidden {
            return Some(mail.clone());
        }
        Some(match mail.split_once('@') {
            Some((local, _)) => format!("{}***@***.***", local.chars().next().unwrap_or('*')),
            None => "***".into(),
        })
    }
    pub fn known(&self) -> bool {
        self.api || self.owner.is_some() && self.workspace.is_some()
    }
    pub fn matches(&self, other: &Self) -> bool {
        if self.api || other.api {
            return self.api
                && other.api
                && self.data["OPENAI_API_KEY"] == other.data["OPENAI_API_KEY"];
        }
        self.data == other.data
            || self.known() && self.workspace == other.workspace && self.owner == other.owner
    }
    pub fn fingerprint(&self) -> String {
        let bytes = if !self.api && self.known() {
            serde_json::to_vec(&(&self.owner, &self.workspace)).unwrap()
        } else {
            self.raw.clone()
        };
        format!("{:x}", Sha256::digest(bytes))
    }
    pub fn find<'a>(&self, saved: &'a Profiles) -> Option<&'a str> {
        if let Some((name, _)) = saved.iter().find(|(_, a)| a.data == self.data) {
            return Some(name);
        }
        let mut candidates = saved.iter().filter(|(_, a)| self.matches(a));
        let (first, _) = candidates.next()?;
        if candidates.next().is_none() {
            return Some(first);
        }
        // A shared workspace and user do not identify a particular login session.
        for key in ["refresh_token", "access_token"] {
            if let Some(t) = self.data["tokens"][key].as_str().filter(|v| !v.is_empty()) {
                let mut same = saved
                    .iter()
                    .filter(|(_, a)| self.matches(a) && a.data["tokens"][key] == t);
                if let Some((name, _)) = same.next()
                    && same.next().is_none()
                {
                    return Some(name);
                }
            }
        }
        None
    }
}
