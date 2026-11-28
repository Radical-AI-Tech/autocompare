//! Default-deny redaction: hashes and shapes only, never contents.

use sha2::{Digest, Sha256};

/// Shape-only summary of a byte buffer: truncated sha + size + line count.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ByteSummary {
    pub sha12: String,
    pub bytes: u64,
    pub lines: u64,
}

/// Summarize without ever retaining contents.
pub fn summarize_bytes(data: &[u8]) -> ByteSummary {
    let mut hasher = Sha256::new();
    hasher.update(data);
    let digest = hasher.finalize();
    let mut sha12 = String::with_capacity(12);
    for b in digest.iter().take(6) {
        sha12.push_str(&format!("{b:02x}"));
    }
    let lines = data.iter().filter(|b| **b == b'\n').count() as u64;
    let bytes = data.len() as u64;
    ByteSummary { sha12, bytes, lines }
}

/// Hash an absolute path with the per-session salt. Returns a stable
/// opaque token; the raw path never leaves the process.
pub fn hash_path(path: &str, salt: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(salt.as_bytes());
    hasher.update([0u8]);
    hasher.update(path.as_bytes());
    let digest = hasher.finalize();
    let mut out = String::from("p_");
    for b in digest.iter().take(8) {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

const TOKEN_PREFIXES: &[&str] = &[
    "-----begin ",
    "bearer ",
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "xoxb-",
    "xoxp-",
    "xoxa-",
    "xoxs-",
    "sk-live-",
    "sk-test-",
];

const SECRET_ASSIGN_KEYS: &[&str] = &[
    "api_key",
    "apikey",
    "private_key",
    "client_secret",
    "access_token",
    "refresh_token",
    "id_token",
    "auth_token",
    "token",
    "secret",
    "password",
    "passwd",
    "pwd",
    "authorization",
    "key",
];

fn has_aws_access_key(text: &str) -> bool {
    let bytes = text.as_bytes();
    for (idx, win) in bytes.windows(20).enumerate() {
        if win.starts_with(b"AKIA")
            && win.iter().skip(4).all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
            && (idx == 0 || !bytes.get(idx - 1).is_some_and(u8::is_ascii_alphanumeric))
        {
            return true;
        }
    }
    false
}

fn has_secret_assignment(lower: &str) -> bool {
    let bytes = lower.as_bytes();
    for key in SECRET_ASSIGN_KEYS {
        let mut search_from = 0;
        while let Some(rel) = lower.get(search_from..).and_then(|s| s.find(key)) {
            let start = search_from + rel;
            let end = start + key.len();
            let boundary_before = start == 0
                || !bytes
                    .get(start - 1)
                    .is_some_and(|b| b.is_ascii_alphanumeric());
            if boundary_before
                && let Some(rest) = lower.get(end..)
            {
                let trimmed = rest.trim_start();
                if let Some(after_sep) = trimmed.strip_prefix('=').or_else(|| trimmed.strip_prefix(':'))
                {
                    let val = after_sep.trim_start();
                    if !val.is_empty() && !val.starts_with(',') && !val.starts_with(';') {
                        return true;
                    }
                }
            }
            search_from = end;
        }
    }
    false
}

/// True when an attribute/object key name denotes a credential (aligned with
/// TS `SENSITIVE_KEY_RE` in `redact.ts`).
pub fn is_sensitive_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    const SENSITIVE_KEYS: &[&str] = &[
        "token",
        "secret",
        "passwd",
        "password",
        "pwd",
        "bearer",
        "api_key",
        "apikey",
        "api-key",
        "authorization",
        "cookie",
        "private_key",
        "private-key",
    ];
    SENSITIVE_KEYS.iter().any(|marker| lower.contains(marker))
}

/// True when free-form text looks like it carries a secret (aligned with TS `redact.ts`).
///
/// Detects well-known credential formats (PEM private keys, Bearer tokens,
/// GitHub/Slack/Stripe/AWS keys) and `key=value` / `key: value` secret
/// assignments without false-positiving on ordinary error phrases like
/// `"primary key"`, `"unexpected token"`, `"author"`, or `"keyboard"`.
pub fn looks_like_secret(text: &str) -> bool {
    if has_aws_access_key(text) {
        return true;
    }
    let lower = text.to_ascii_lowercase();
    if TOKEN_PREFIXES.iter().any(|prefix| lower.contains(prefix)) {
        return true;
    }
    has_secret_assignment(&lower)
}

/// Truncate stderr-style output and refuse secret-looking content.
pub fn scrub_external_output(text: &str) -> Option<String> {
    if looks_like_secret(text) {
        return None;
    }
    let truncated: String = text.chars().take(500).collect();
    Some(truncated)
}
