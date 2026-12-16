//! Secret Redactor (`ADR-007` / Phase 1) ensuring zero secrets hit logs or LLM payloads.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use arccode_storage::AppPaths;

const REDACTED_MARKER: &str = "[REDACTED]";
const KNOWN_TOKEN_PREFIXES: &[&str] = &["sk-or-v1-", "sk-", "AIza", "csk-", "gsk_", "ghp_"];

/// Thread-safe secret redactor masking known secrets and common API key prefixes.
#[derive(Debug, Clone, Default)]
pub struct SecretRedactor {
    known_secrets: Arc<Mutex<Vec<String>>>,
}

impl SecretRedactor {
    /// Creates an empty [`SecretRedactor`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a concrete secret value so it is always masked in logs/outputs.
    pub fn register_secret(&self, secret: &str) {
        let trimmed = secret.trim();
        if trimmed.len() < 4 {
            return;
        }
        if let Ok(mut guard) = self.known_secrets.lock()
            && !guard.iter().any(|s| s == trimmed)
        {
            guard.push(trimmed.to_string());
        }
    }

    /// Masks any registered secrets and well-known API key prefixes in `input`.
    pub fn redact(&self, input: &str) -> String {
        let mut out = input.to_string();

        if let Ok(guard) = self.known_secrets.lock() {
            for secret in guard.iter() {
                if !secret.is_empty() && out.contains(secret.as_str()) {
                    out = out.replace(secret.as_str(), REDACTED_MARKER);
                }
            }
        }

        for prefix in KNOWN_TOKEN_PREFIXES {
            out = mask_prefixed_tokens(&out, prefix);
        }
        out = mask_header_tokens(&out, "Bearer ");
        out = mask_header_tokens(&out, "x-goog-api-key:");
        out
    }

    /// Recursively masks string fields inside a JSON value.
    pub fn redact_json(&self, value: &serde_json::Value) -> serde_json::Value {
        match value {
            serde_json::Value::String(s) => serde_json::Value::String(self.redact(s)),
            serde_json::Value::Array(items) => {
                serde_json::Value::Array(items.iter().map(|v| self.redact_json(v)).collect())
            }
            serde_json::Value::Object(map) => {
                let mut out = serde_json::Map::new();
                for (k, v) in map {
                    out.insert(k.clone(), self.redact_json(v));
                }
                serde_json::Value::Object(out)
            }
            other => other.clone(),
        }
    }
}

fn mask_prefixed_tokens(input: &str, prefix: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;

    while let Some(idx) = rest.find(prefix) {
        out.push_str(&rest[..idx]);
        let token_start = &rest[idx..];
        let token_len = token_start
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .unwrap_or(token_start.len());

        if token_len > prefix.len() + 4 {
            out.push_str(REDACTED_MARKER);
        } else {
            out.push_str(&token_start[..token_len]);
        }
        rest = &token_start[token_len..];
    }
    out.push_str(rest);
    out
}

fn mask_header_tokens(input: &str, header_marker: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;

    while let Some(idx) = rest.find(header_marker) {
        let after_marker_idx = idx + header_marker.len();
        out.push_str(&rest[..after_marker_idx]);
        let after = &rest[after_marker_idx..];
        let leading_ws = after
            .find(|c: char| c != ' ' && c != '\t')
            .unwrap_or(after.len());
        out.push_str(&after[..leading_ws]);
        let val_start = &after[leading_ws..];
        let val_len = val_start
            .find(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == ',' || c == '}')
            .unwrap_or(val_start.len());
        if val_len > 0 {
            out.push_str(REDACTED_MARKER);
        }
        rest = &val_start[val_len..];
    }
    out.push_str(rest);
    out
}

/// Append-only log writer targeting `cache_dir/logs/arccode.log` with mandatory redaction.
#[derive(Debug, Clone)]
pub struct RedactedFileLogger {
    log_path: PathBuf,
    redactor: SecretRedactor,
}

impl RedactedFileLogger {
    /// Creates a logger writing exclusively inside `paths.logs_dir()`.
    pub fn new(paths: &AppPaths, redactor: SecretRedactor) -> Result<Self, std::io::Error> {
        let dir = paths.logs_dir();
        fs::create_dir_all(&dir)?;
        Ok(Self {
            log_path: dir.join("arccode.log"),
            redactor,
        })
    }

    /// Returns the log file path inside `cache_dir/logs/`.
    pub fn log_path(&self) -> &PathBuf {
        &self.log_path
    }

    /// Redacts `message` and appends one line to `arccode.log`.
    pub fn log_line(&self, level: &str, message: &str) -> Result<(), std::io::Error> {
        let sanitized = self.redactor.redact(message);
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log_path)?;
        writeln!(file, "[{level}] {sanitized}")
    }
}
