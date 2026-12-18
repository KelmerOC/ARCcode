use regex::Regex;
use std::collections::BTreeSet;
use std::sync::{LazyLock, RwLock};

static BEARER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(Bearer\s+)[^\s,;'\x22]+").expect("bearer regex"));
static KEY_PREFIX_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(?:AIza[0-9A-Za-z\-_]{12,}|sk-or-v1-[0-9A-Za-z]{16,}|sk-[0-9A-Za-z\-_]{16,}|gsk_[0-9A-Za-z]{16,}|csk-[0-9A-Za-z]{16,}|nvapi-[0-9A-Za-z\-_]{16,})\b")
        .expect("prefix regex")
});
static KEY_QUERY_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)([?&](?:key|api_key|token)=)[^&\s]+").expect("query regex"));
static EXTRA_SECRET_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?:\b(?:ghp_[0-9A-Za-z]{20,}|github_pat_[0-9A-Za-z_]{20,}|xox[baprs]-[0-9A-Za-z\-]{10,}|hf_[0-9A-Za-z]{16,}|AKIA[0-9A-Z]{16}|arc_[0-9a-fA-F]{32,})\b|-----BEGIN [A-Z ]*PRIVATE KEY-----)",
    )
    .expect("extra secret regex")
});

#[derive(Debug, Default)]
pub struct SecretRedactor {
    secrets: RwLock<BTreeSet<String>>,
}

impl SecretRedactor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&self, secret: &str) {
        let trimmed = secret.trim();
        if trimmed.len() >= 6
            && let Ok(mut guard) = self.secrets.write()
        {
            guard.insert(trimmed.to_owned());
        }
    }

    #[allow(dead_code)]
    pub fn register_many<'a>(&self, items: impl IntoIterator<Item = &'a str>) {
        if let Ok(mut guard) = self.secrets.write() {
            for item in items {
                let trimmed = item.trim();
                if trimmed.len() >= 6 {
                    guard.insert(trimmed.to_owned());
                }
            }
        }
    }

    pub fn redact(&self, input: &str) -> String {
        let mut out = input.to_owned();
        if let Ok(guard) = self.secrets.read() {
            // Longest secrets first so shorter substrings never split a match.
            let mut ordered: Vec<&String> = guard.iter().collect();
            ordered.sort_by_key(|s| std::cmp::Reverse(s.len()));
            for secret in ordered {
                if out.contains(secret.as_str()) {
                    out = out.replace(secret.as_str(), "[REDACTED]");
                }
            }
        }
        out = BEARER_RE.replace_all(&out, "${1}[REDACTED]").into_owned();
        out = KEY_PREFIX_RE.replace_all(&out, "[REDACTED]").into_owned();
        out = KEY_QUERY_RE.replace_all(&out, "${1}[REDACTED]").into_owned();
        out = EXTRA_SECRET_RE.replace_all(&out, "[REDACTED]").into_owned();
        out
    }

    pub fn contains_secret(&self, input: &str) -> bool {
        self.redact(input) != input
    }
}

pub fn mask_key(raw: &str) -> String {
    let trimmed = raw.trim();
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() < 10 {
        return "****".to_owned();
    }
    let prefix: String = chars.iter().take(4).collect();
    let suffix: String = chars.iter().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect();
    format!("{prefix}...{suffix}")
}
