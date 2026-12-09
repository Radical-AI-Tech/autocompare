#![forbid(unsafe_code)]

//! Pure-Rust Tauri v2 OTA updater manifest evaluator & SHA-256 bundle verifier.
//!
//! Evaluates either Tauri v2 `latest.json` manifests or GitHub Releases API payloads
//! against the running desktop semantic version (`semver::Version`) and OS/CPU platform,
//! and provides streaming `sha2::Sha256` verification for downloaded `.dmg` / installer bundles.

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const GH_HOST: &str = "github.com";
const REPO_SLUG: &str = "Radical-AI-Tech/autocompare";

/// Per-platform entry inside Tauri v2 `latest.json`.
#[derive(Debug, Clone, Deserialize)]
pub struct UpdaterPlatformEntry {
    pub url: String,
    #[serde(default)]
    pub signature: String,
    #[serde(default)]
    pub sha256: String,
    #[serde(default)]
    pub installer_url: Option<String>,
    #[serde(default)]
    pub installer_sha256: Option<String>,
}

/// Tauri v2 static `latest.json` updater manifest.
#[derive(Debug, Clone, Deserialize)]
pub struct UpdaterManifest {
    pub version: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub pub_date: String,
    #[serde(default)]
    pub release_url: Option<String>,
    #[serde(default)]
    pub platforms: HashMap<String, UpdaterPlatformEntry>,
}

/// Structured OTA update status returned by `updater_check`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheckReport {
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub pub_date: String,
    pub notes: String,
    pub platform: String,
    pub download_url: String,
    pub sha256: String,
    pub signed: bool,
    pub release_url: String,
    pub endpoint_url: String,
}

/// Structured SHA-256 verification report returned by `updater_verify_sha256`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Sha256VerifyReport {
    pub path: String,
    pub expected_sha256: String,
    pub actual_sha256: String,
    pub verified: bool,
}

/// Canonical `latest.json` static endpoint URL on GitHub Releases.
#[must_use]
pub fn default_updater_endpoint() -> String {
    format!("https://{GH_HOST}/{REPO_SLUG}/releases/latest/download/latest.json")
}

/// Ordered candidate platform keys for the running OS and CPU architecture.
#[must_use]
pub fn current_platform_candidates() -> &'static [&'static str] {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        &["darwin-aarch64", "darwin-universal"]
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        &["darwin-x86_64", "darwin-universal"]
    }
    #[cfg(all(
        target_os = "macos",
        not(any(target_arch = "aarch64", target_arch = "x86_64"))
    ))]
    {
        &["darwin-universal"]
    }
    #[cfg(target_os = "windows")]
    {
        &["windows-x86_64"]
    }
    #[cfg(target_os = "linux")]
    {
        &["linux-x86_64"]
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        &[]
    }
}

fn parse_clean_semver(raw: &str) -> Result<Version, String> {
    let cleaned = raw.trim().trim_start_matches('v');
    Version::parse(cleaned).map_err(|e| format!("invalid semantic version '{raw}': {e}"))
}

/// Validates a 64-character hexadecimal SHA-256 digest and normalizes to lowercase.
pub fn normalize_sha256_hex(raw: &str) -> Result<String, String> {
    let trimmed = raw
        .trim()
        .strip_prefix("sha256:")
        .unwrap_or(raw.trim())
        .to_ascii_lowercase();
    if trimmed.len() != 64 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!(
            "expected a 64-character hex SHA-256 digest (got '{raw}')"
        ));
    }
    Ok(trimmed)
}

/// Evaluates a parsed Tauri v2 `latest.json` payload against `current_version` and `platform_candidates`.
pub fn evaluate_manifest_json(
    raw_json: &str,
    current_version: &str,
    platform_candidates: &[&str],
) -> Result<UpdateCheckReport, String> {
    let manifest: UpdaterManifest = serde_json::from_str(raw_json)
        .map_err(|e| format!("failed to parse latest.json updater manifest: {e}"))?;

    let cur_sem = parse_clean_semver(current_version)?;
    let latest_sem = parse_clean_semver(&manifest.version)?;
    let update_available = latest_sem > cur_sem;

    let mut matched: Option<(String, &UpdaterPlatformEntry)> = None;
    for &key in platform_candidates {
        if let Some(entry) = manifest.platforms.get(key) {
            matched = Some((key.to_string(), entry));
            break;
        }
    }

    let (platform, download_url, sha256, signed) = if let Some((plat_key, entry)) = matched {
        let dl_url = entry
            .installer_url
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(entry.url.as_str())
            .trim()
            .to_string();
        let digest = entry
            .installer_sha256
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(entry.sha256.as_str())
            .trim()
            .to_ascii_lowercase();
        (plat_key, dl_url, digest, !entry.signature.trim().is_empty())
    } else {
        (
            platform_candidates
                .first()
                .copied()
                .unwrap_or("unknown")
                .to_string(),
            String::new(),
            String::new(),
            false,
        )
    };

    let release_url = manifest
        .release_url
        .unwrap_or_else(|| format!("https://{GH_HOST}/{REPO_SLUG}/releases/tag/v{}", latest_sem));

    Ok(UpdateCheckReport {
        current_version: cur_sem.to_string(),
        latest_version: latest_sem.to_string(),
        update_available,
        pub_date: manifest.pub_date,
        notes: manifest.notes,
        platform,
        download_url,
        sha256,
        signed,
        release_url,
        endpoint_url: default_updater_endpoint(),
    })
}

/// Computes the lowercase 64-char SHA-256 hex digest of a file on disk.
pub fn compute_file_sha256_hex(path: &Path) -> Result<String, String> {
    let mut file =
        File::open(path).map_err(|e| format!("failed to open '{}': {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0_u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("failed reading '{}': {e}", path.display()))?;
        if n == 0 {
            break;
        }
        if let Some(chunk) = buf.get(..n) {
            hasher.update(chunk);
        }
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    Ok(out)
}

/// Evaluates a `latest.json` manifest (when `manifest_json` is supplied by the WebView)
/// or returns the current desktop version + platform metadata when offline.
#[tauri::command]
pub fn updater_check(manifest_json: Option<String>) -> Result<UpdateCheckReport, String> {
    let current = env!("CARGO_PKG_VERSION");
    let candidates = current_platform_candidates();
    if let Some(raw) = manifest_json.as_deref().filter(|s| !s.trim().is_empty()) {
        return evaluate_manifest_json(raw, current, candidates);
    }
    Ok(UpdateCheckReport {
        current_version: current.to_string(),
        latest_version: current.to_string(),
        update_available: false,
        pub_date: String::new(),
        notes: String::new(),
        platform: candidates.first().copied().unwrap_or("unknown").to_string(),
        download_url: String::new(),
        sha256: String::new(),
        signed: false,
        release_url: format!("https://{GH_HOST}/{REPO_SLUG}/releases/latest"),
        endpoint_url: default_updater_endpoint(),
    })
}

/// Cryptographically verifies a local downloaded DMG / installer bundle against an expected SHA-256 digest.
#[tauri::command]
pub fn updater_verify_sha256(
    file_path: String,
    expected_sha256: String,
) -> Result<Sha256VerifyReport, String> {
    let expected = normalize_sha256_hex(&expected_sha256)?;
    let path = Path::new(file_path.trim());
    let actual = compute_file_sha256_hex(path)?;
    Ok(Sha256VerifyReport {
        path: path.display().to_string(),
        verified: actual == expected,
        expected_sha256: expected,
        actual_sha256: actual,
    })
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    #[test]
    fn evaluate_manifest_detects_newer_universal_dmg_and_up_to_date() {
        let sha = "a".repeat(64);
        let dl = format!(
            "https://{}/{}/releases/download/v1.2.0/AutoCompare-1.2.0-macos-universal.dmg",
            GH_HOST, REPO_SLUG
        );
        let json = serde_json::json!({
            "version": "1.2.0",
            "notes": "Universal DMG OTA release",
            "pub_date": "2026-12-09T10:00:00Z",
            "platforms": {
                "darwin-universal": {
                    "url": dl,
                    "signature": "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZw==",
                    "sha256": sha,
                }
            }
        })
        .to_string();

        let report =
            evaluate_manifest_json(&json, "1.1.1", &["darwin-aarch64", "darwin-universal"])
                .unwrap();
        assert!(report.update_available);
        assert_eq!(report.current_version, "1.1.1");
        assert_eq!(report.latest_version, "1.2.0");
        assert_eq!(report.platform, "darwin-universal");
        assert_eq!(report.sha256.len(), 64);
        assert!(report.signed);

        let same = evaluate_manifest_json(&json, "1.2.0", &["darwin-universal"]).unwrap();
        assert!(!same.update_available);
    }

    #[test]
    fn sha256_verifier_accepts_sha256_prefix_and_matches_file_bytes() {
        let tmp = std::env::temp_dir().join(format!("autocompare_sha_test_{}", std::process::id()));
        std::fs::write(&tmp, b"autocompare-ota-bundle").unwrap();
        let hex = compute_file_sha256_hex(&tmp).unwrap();
        let rep =
            updater_verify_sha256(tmp.display().to_string(), format!("sha256:{hex}")).unwrap();
        let _ = std::fs::remove_file(&tmp);
        assert!(rep.verified);
        assert_eq!(rep.actual_sha256.len(), 64);
    }
}
