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

const SECRET_MARKERS: &[&str] = &["key", "token", "secret", "password", "bearer", "auth"];

/// True when free-form text looks like it carries a secret.
pub fn looks_like_secret(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    SECRET_MARKERS.iter().any(|m| lower.contains(m))
}

/// Deny-list gate for any value about to be emitted: returns `false` when
/// the text carries secret markers, raw file contents risk (long
/// multi-line blobs), or embedded tokens. Emit paths must drop the value
/// when this returns `false`.
pub fn allowed_to_emit(text: &str) -> bool {
    if looks_like_secret(text) {
        return false;
    }
    // Heuristic content tripwire: long multi-line blobs are file contents
    // until proven otherwise — emit a summary instead.
    if text.lines().count() > 3 && text.len() > 300 {
        return false;
    }
    true
}

/// Truncate stderr-style output and refuse secret-looking content.
pub fn scrub_external_output(text: &str) -> Option<String> {
    if looks_like_secret(text) {
        return None;
    }
    let truncated: String = text.chars().take(500).collect();
    Some(truncated)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn summary_is_shape_only_never_contents() {
        let data = b"hello secret world\nsecond line\n";
        let sum = summarize_bytes(data);
        assert_eq!(sum.bytes, data.len() as u64);
        assert_eq!(sum.lines, 2);
        assert_eq!(sum.sha12.len(), 12);
        assert!(sum.sha12.bytes().all(|b| b.is_ascii_hexdigit()));
        // No content bytes survive in the debug rendering either.
        let rendered = format!("{sum:?}");
        assert!(!rendered.contains("secret"));
        assert!(!rendered.contains("hello"));
        // Empty input still hashes deterministically.
        assert_eq!(summarize_bytes(b""), summarize_bytes(b""));
    }

    #[test]
    fn path_hash_is_stable_opaque_and_salted() {
        let a = hash_path("/Users/ekta/Documents/File 1.txt", "salt-1");
        assert_eq!(a, hash_path("/Users/ekta/Documents/File 1.txt", "salt-1"));
        assert_ne!(a, hash_path("/Users/ekta/Documents/File 1.txt", "salt-2"));
        assert_ne!(a, hash_path("/Users/ekta/Documents/Other.txt", "salt-1"));
        assert!(a.starts_with("p_"));
        assert!(!a.contains("ekta"));
        assert!(!a.contains("File"));
    }

    #[test]
    fn secret_markers_deny_and_adversarial_cases() {
        for marker in [
            "api_token=abc",
            "BEARER xyz",
            "aws_secret_key here",
            "db PASSWORD=1",
            "auth header",
            "private KEY block",
        ] {
            assert!(looks_like_secret(marker), "missed {marker}");
            assert!(!allowed_to_emit(marker), "allowed {marker}");
            assert!(scrub_external_output(marker).is_none());
        }
        assert!(allowed_to_emit("plain failure"));
        assert!(!allowed_to_emit("line1\nline2\nline3\nline4\n".repeat(100).as_str()));
        assert_eq!(
            scrub_external_output("plain failure").as_deref(),
            Some("plain failure")
        );
        // Truncation cap: 10k chars collapse to 500.
        let long = "x".repeat(10_000);
        assert_eq!(scrub_external_output(&long).map(|s| s.len()), Some(500));
    }
}
