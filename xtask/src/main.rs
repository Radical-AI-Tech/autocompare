//! Workspace build and verification task runner (`xtask`).
//!
//! Subcommands:
//! - `layers`: verifies strict layering rules (lower crates never depend on higher crates)
//! - `secrets`: scans the repository tree for accidentally committed tokens and private keys
//! - `wasm [--bindgen] [--out-dir <dir>]`: verifies `wasm32-unknown-unknown` compilation + clippy,
//!   and optionally runs the `wasm-bindgen` Dedicated Worker artifact build
//! - `wasm-bindgen [--out-dir <dir>]`: builds `autocompare-store-redb` for `wasm32-unknown-unknown`
//!   and emits ES module JS + `.wasm` bindings via `wasm-bindgen`
//! - `check-parity`: runs the deterministic parity harness round
//! - `ci`: runs all verification checks

#![forbid(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

/// Workspace crates verified against `wasm32-unknown-unknown` on every CI run.
const WASM_CHECK_CRATES: &[&str] = &[
    "autocompare-evidence",
    "autocompare-store-api",
    "autocompare-comparator-api",
    "autocompare-grammar-api",
    "autocompare-vfs-api",
    "autocompare-format-api",
    "autocompare-store-redb",
];

/// Default output directory where Vite serves prebuilt Wasm worker assets at `/wasm/*`.
const DEFAULT_WASM_OUT_DIR: &str = "apps/desktop/public/wasm";

/// Release `.wasm` artifact path produced by `cargo build --target wasm32-unknown-unknown --release -p autocompare-store-redb`.
const STORE_REDB_RELEASE_WASM: &str =
    "target/wasm32-unknown-unknown/release/autocompare_store_redb.wasm";

#[derive(Debug, Clone, PartialEq, Eq)]
struct WasmOptions {
    run_bindgen: bool,
    optimize: bool,
    out_dir: PathBuf,
}

impl Default for WasmOptions {
    fn default() -> Self {
        Self {
            run_bindgen: false,
            optimize: false,
            out_dir: PathBuf::from(DEFAULT_WASM_OUT_DIR),
        }
    }
}

fn parse_wasm_args<I, S>(args: I, default_bindgen: bool) -> Result<WasmOptions, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut opts = WasmOptions {
        run_bindgen: default_bindgen,
        ..WasmOptions::default()
    };
    let mut iter = args.into_iter();
    while let Some(raw) = iter.next() {
        let arg = raw.as_ref();
        match arg {
            "--bindgen" => opts.run_bindgen = true,
            "--optimize" | "--release-opt" => opts.optimize = true,
            "--out-dir" => {
                let next = iter
                    .next()
                    .ok_or_else(|| "missing path argument after '--out-dir'".to_string())?;
                let val = next.as_ref().trim();
                if val.is_empty() {
                    return Err("'--out-dir' path must not be empty".to_string());
                }
                opts.out_dir = PathBuf::from(val);
            }
            other if other.starts_with("--out-dir=") => {
                let val = other.trim_start_matches("--out-dir=").trim();
                if val.is_empty() {
                    return Err("'--out-dir' path must not be empty".to_string());
                }
                opts.out_dir = PathBuf::from(val);
            }
            other => {
                return Err(format!(
                    "unknown wasm flag '{other}' (supported: --bindgen, --out-dir <dir>, --optimize)"
                ));
            }
        }
    }
    Ok(opts)
}

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let cmd = match args.next() {
        Some(c) => c,
        None => {
            eprintln!(
                "usage: cargo run -p xtask -- <layers|secrets|wasm|wasm-bindgen|check-parity|ci>"
            );
            return ExitCode::from(1);
        }
    };

    let rest: Vec<String> = args.collect();

    match cmd.as_str() {
        "layers" => cmd_layers(),
        "secrets" => cmd_secrets(),
        "wasm" => match parse_wasm_args(&rest, false) {
            Ok(opts) => cmd_wasm(&opts),
            Err(msg) => {
                eprintln!("error: {msg}");
                ExitCode::from(1)
            }
        },
        "wasm-bindgen" => match parse_wasm_args(&rest, true) {
            Ok(opts) => cmd_wasm_bindgen(&opts),
            Err(msg) => {
                eprintln!("error: {msg}");
                ExitCode::from(1)
            }
        },
        "check-parity" => cmd_check_parity(),
        "ci" => cmd_ci(),
        other => {
            eprintln!("unknown subcommand: {other}");
            eprintln!(
                "available subcommands: layers, secrets, wasm, wasm-bindgen, check-parity, ci"
            );
            ExitCode::from(1)
        }
    }
}

/// Identifies the layer of a crate according to PLAN.md section 3.1 + plugin architecture:
/// - L0: autocompare-evidence, autocompare-diff, autocompare-store-api, autocompare-comparator-api
/// - L1: autocompare-vfs, autocompare-sessions, autocompare-reports
/// - L2: autocompare-compare, autocompare-store-redb (concrete backend plugins)
/// - L3: autocompare-cli, autocompare-server, autocompare-desktop (host entrypoints)
fn crate_layer(name: &str) -> Option<u8> {
    match name {
        "autocompare-evidence"
        | "autocompare-diff"
        | "autocompare-store-api"
        | "autocompare-comparator-api"
        | "autocompare-grammar-api"
        | "autocompare-vfs-api"
        | "autocompare-format-api" => Some(0),
        "autocompare-vfs" | "autocompare-sessions" | "autocompare-reports" => Some(1),
        "autocompare-compare" | "autocompare-store-redb" => Some(2),
        "autocompare-cli" | "autocompare-server" | "autocompare-desktop" => Some(3),
        _ => None,
    }
}

fn cmd_layers() -> ExitCode {
    let crates_dir = Path::new("crates");
    if !crates_dir.exists() {
        eprintln!("error: crates/ directory not found from current working directory");
        return ExitCode::from(1);
    }

    let entries = match fs::read_dir(crates_dir) {
        Ok(e) => e,
        Err(err) => {
            eprintln!("error reading crates/ directory: {err}");
            return ExitCode::from(1);
        }
    };

    let mut violations = Vec::new();

    for entry_res in entries {
        let entry = match entry_res {
            Ok(e) => e,
            Err(_) => continue,
        };
        let cargo_toml_path = entry.path().join("Cargo.toml");
        if !cargo_toml_path.exists() {
            continue;
        }

        let content = match fs::read_to_string(&cargo_toml_path) {
            Ok(c) => c,
            Err(err) => {
                eprintln!("error reading {}: {err}", cargo_toml_path.display());
                return ExitCode::from(1);
            }
        };

        let this_crate = match extract_package_name(&content) {
            Some(name) => name,
            None => continue,
        };

        let this_layer = match crate_layer(&this_crate) {
            Some(l) => l,
            None => continue, // third-party or utility crate
        };

        let deps = extract_dependencies(&content);
        for dep in deps {
            // Check UI library restriction: legacy egui/eframe/rfd crates are retired (Tauri desktop only)
            if dep == "egui" || dep == "eframe" || dep == "rfd" {
                violations.push(format!(
                    "legacy UI dependency '{dep}' forbidden in crate '{this_crate}' (layer {this_layer})"
                ));
            }

            // Concrete storage plugins may only be wired at L3 host entrypoints
            if dep == "autocompare-store-redb" && this_layer < 3 {
                violations.push(format!(
                    "plugin boundary violation: non-host crate '{this_crate}' (L{this_layer}) depends directly on concrete plugin '{dep}'; depend on 'autocompare-store-api' instead"
                ));
            }

            if let Some(dep_layer) = crate_layer(&dep)
                && this_layer < dep_layer
            {
                violations.push(format!(
                    "layer violation: '{this_crate}' (L{this_layer}) depends on higher crate '{dep}' (L{dep_layer})"
                ));
            }
        }
    }

    if !violations.is_empty() {
        eprintln!("layers check failed with {} violations:", violations.len());
        for v in violations {
            eprintln!("  - {v}");
        }
        ExitCode::from(1)
    } else {
        println!("layers: ok");
        ExitCode::SUCCESS
    }
}

fn extract_package_name(cargo_toml: &str) -> Option<String> {
    let mut in_package = false;
    for line in cargo_toml.lines() {
        let trimmed = line.trim();
        if trimmed == "[package]" {
            in_package = true;
            continue;
        }
        if in_package && trimmed.starts_with('[') {
            break;
        }
        if in_package
            && trimmed.starts_with("name")
            && let Some((_, val)) = trimmed.split_once('=')
        {
            let clean = val.trim().trim_matches('"');
            return Some(clean.to_string());
        }
    }
    None
}

fn extract_dependencies(cargo_toml: &str) -> Vec<String> {
    let mut deps = Vec::new();
    let mut in_deps = false;

    for line in cargo_toml.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_deps = trimmed == "[dependencies]"
                || trimmed.starts_with("[dependencies.")
                || trimmed == "[dev-dependencies]"
                || trimmed.starts_with("[dev-dependencies.");
            continue;
        }

        if in_deps && !trimmed.is_empty() && !trimmed.starts_with('#') {
            if let Some((name, _)) = trimmed.split_once('=') {
                deps.push(name.trim().to_string());
            } else if !trimmed.contains('=') && !trimmed.starts_with('[') {
                deps.push(trimmed.to_string());
            }
        }
    }

    deps
}

/// Reads the locked version of `pkg_name` from `Cargo.lock` content.
fn extract_locked_package_version(cargo_lock: &str, pkg_name: &str) -> Option<String> {
    let target_line = format!("name = \"{pkg_name}\"");
    let mut matched_pkg = false;
    for line in cargo_lock.lines() {
        let trimmed = line.trim();
        if trimmed == "[[package]]" {
            matched_pkg = false;
            continue;
        }
        if trimmed == target_line {
            matched_pkg = true;
            continue;
        }
        if matched_pkg && let Some(rest) = trimmed.strip_prefix("version = ") {
            return Some(rest.trim().trim_matches('"').to_string());
        }
    }
    None
}

fn cmd_secrets() -> ExitCode {
    let mut findings = Vec::new();
    let root = Path::new(".");
    scan_dir_for_secrets(root, &mut findings);

    if !findings.is_empty() {
        eprintln!("secrets check failed with {} findings:", findings.len());
        for (file, line_num, reason) in findings {
            eprintln!("  - {}:{}: {}", file.display(), line_num, reason);
        }
        ExitCode::from(1)
    } else {
        println!("secrets: ok");
        ExitCode::SUCCESS
    }
}

fn scan_dir_for_secrets(dir: &Path, findings: &mut Vec<(PathBuf, usize, String)>) {
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return,
    };

    for entry_res in entries {
        let entry = match entry_res {
            Ok(e) => e,
            Err(_) => continue,
        };
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();

        if name_str.starts_with('.')
            || name_str == "target"
            || name_str == "node_modules"
            || name_str == "wasm"
            || name_str.ends_with(".bak")
            || name_str.ends_with(".png")
            || name_str.ends_with(".wav")
            || name_str.ends_with(".bin")
            || name_str.ends_with(".wasm")
        {
            continue;
        }

        if path.is_dir() {
            scan_dir_for_secrets(&path, findings);
        } else if path.is_file() {
            scan_file_for_secrets(&path, findings);
        }
    }
}

fn scan_file_for_secrets(path: &Path, findings: &mut Vec<(PathBuf, usize, String)>) {
    if path.ends_with("xtask/src/main.rs") || path.ends_with("xtask/src/main.rs.bak") {
        return;
    }

    let content = match fs::read_to_string(path) {
        Ok(c) => c,
        Err(_) => return, // binary file or non-utf8
    };

    for (idx, line) in content.lines().enumerate() {
        let line_num = idx + 1;
        if let Some(reason) = classify_secret_line(line) {
            findings.push((path.to_path_buf(), line_num, reason.to_string()));
        }
    }
}

/// Classifies a single line; shape-based so docs mentioning bare
/// pattern names (e.g. backticked `ghp_`) are not flagged, while real
/// long token shapes still are.
fn classify_secret_line(line: &str) -> Option<&'static str> {
    let priv_needle = concat!("BEGIN ", "PRIVATE ", "KEY");
    let ghp_needle = concat!("gh", "p_");
    let pat_needle = concat!("github_", "pat_");
    let akia_needle = concat!("AK", "IA");

    if line.contains(priv_needle) {
        Some("private key banner detected")
    } else if has_long_prefixed_token(line, ghp_needle) || has_long_prefixed_token(line, pat_needle)
    {
        Some("GitHub personal access token detected")
    } else if line.len() >= 20
        && let Some(pos) = line.find(akia_needle)
        && let Some(sub) = line.get(pos..pos + 20)
        && sub.chars().all(|c| c.is_ascii_alphanumeric())
    {
        Some("AWS Access Key ID detected")
    } else {
        None
    }
}

/// True when `prefix` occurs with a trailing run of >= 20 token chars,
/// so bare pattern names in docs do not match but real tokens do.
fn has_long_prefixed_token(line: &str, prefix: &str) -> bool {
    const MIN_TAIL: usize = 20;
    let mut search = line;
    while let Some(pos) = search.find(prefix) {
        let tail = &search[pos + prefix.len()..];
        let run = tail
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
            .count();
        if run >= MIN_TAIL {
            return true;
        }
        search = &search[pos + 1..];
    }
    false
}

fn with_cargo_bin_path(cmd: &mut Command) {
    let mut prefixes = Vec::new();
    if let Ok(home) = std::env::var("HOME") {
        prefixes.push(format!("{home}/.cargo/bin"));
    }
    let brew_rustup = Path::new("/opt/homebrew/opt/rustup/bin");
    if brew_rustup.join("rustup").is_file()
        && Command::new(brew_rustup.join("rustup"))
            .args(["which", "rustc"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    {
        prefixes.push(brew_rustup.to_string_lossy().to_string());
    }
    if !prefixes.is_empty()
        && let Ok(path) = std::env::var("PATH")
    {
        cmd.env("PATH", format!("{}:{path}", prefixes.join(":")));
    }
}

fn wasm_check_cargo_args(subcmd: &str) -> Vec<String> {
    let mut args = vec![
        subcmd.to_string(),
        "--target".to_string(),
        "wasm32-unknown-unknown".to_string(),
    ];
    for pkg in WASM_CHECK_CRATES {
        args.push("-p".to_string());
        args.push((*pkg).to_string());
    }
    if subcmd == "clippy" {
        args.push("--".to_string());
        args.push("-D".to_string());
        args.push("warnings".to_string());
    }
    args
}

fn wasm_bindgen_cli_args(wasm_input: &Path, out_dir: &Path) -> Vec<String> {
    vec![
        "--target".to_string(),
        "web".to_string(),
        "--out-dir".to_string(),
        out_dir.to_string_lossy().to_string(),
        "--out-name".to_string(),
        "autocompare_store_redb".to_string(),
        wasm_input.to_string_lossy().to_string(),
    ]
}

fn cmd_wasm(opts: &WasmOptions) -> ExitCode {
    println!(
        "checking wasm32-unknown-unknown target + clippy for {} crates...",
        WASM_CHECK_CRATES.len()
    );

    let check_args = wasm_check_cargo_args("check");
    let mut check_cmd = Command::new("cargo");
    check_cmd.args(&check_args);
    with_cargo_bin_path(&mut check_cmd);

    match check_cmd.status() {
        Ok(s) if s.success() => {}
        Ok(s) => {
            eprintln!(
                "wasm cargo check failed with exit code: {s}\n\
                 hint: install target via `rustup target add wasm32-unknown-unknown`"
            );
            return ExitCode::from(1);
        }
        Err(err) => {
            eprintln!("failed to execute cargo check: {err}");
            return ExitCode::from(1);
        }
    }

    let clippy_args = wasm_check_cargo_args("clippy");
    let mut clippy_cmd = Command::new("cargo");
    clippy_cmd.args(&clippy_args);
    with_cargo_bin_path(&mut clippy_cmd);

    match clippy_cmd.status() {
        Ok(s) if s.success() => {}
        Ok(s) => {
            eprintln!("wasm cargo clippy failed with exit code: {s}");
            return ExitCode::from(1);
        }
        Err(err) => {
            eprintln!("failed to execute cargo clippy: {err}");
            return ExitCode::from(1);
        }
    }

    if opts.run_bindgen {
        return cmd_wasm_bindgen(opts);
    }

    println!("wasm: ok");
    ExitCode::SUCCESS
}

fn locked_wasm_bindgen_version_hint() -> String {
    fs::read_to_string("Cargo.lock")
        .ok()
        .and_then(|s| extract_locked_package_version(&s, "wasm-bindgen"))
        .unwrap_or_else(|| "0.2.130".to_string())
}

fn cmd_wasm_bindgen(opts: &WasmOptions) -> ExitCode {
    let locked_ver = locked_wasm_bindgen_version_hint();
    println!(
        "building autocompare-store-redb (wasm32-unknown-unknown release) + wasm-bindgen (locked {locked_ver})..."
    );

    let mut build_cmd = Command::new("cargo");
    build_cmd.args([
        "build",
        "--target",
        "wasm32-unknown-unknown",
        "--release",
        "-p",
        "autocompare-store-redb",
    ]);
    with_cargo_bin_path(&mut build_cmd);

    match build_cmd.status() {
        Ok(s) if s.success() => {}
        Ok(s) => {
            eprintln!(
                "cargo build --target wasm32-unknown-unknown failed with exit code: {s}\n\
                 hint: install target via `rustup target add wasm32-unknown-unknown`"
            );
            return ExitCode::from(1);
        }
        Err(err) => {
            eprintln!("failed to execute cargo build: {err}");
            return ExitCode::from(1);
        }
    }

    let wasm_path = Path::new(STORE_REDB_RELEASE_WASM);
    let wasm_meta = match fs::metadata(wasm_path) {
        Ok(m) if m.len() > 0 => m,
        Ok(_) => {
            eprintln!("error: {} is empty (0 bytes)", wasm_path.display());
            return ExitCode::from(1);
        }
        Err(err) => {
            eprintln!(
                "error: expected cdylib artifact '{}' not found: {err}",
                wasm_path.display()
            );
            return ExitCode::from(1);
        }
    };
    println!(
        "compiled {} ({} bytes)",
        wasm_path.display(),
        wasm_meta.len()
    );

    if let Err(err) = fs::create_dir_all(&opts.out_dir) {
        eprintln!(
            "error: failed to create output directory '{}': {err}",
            opts.out_dir.display()
        );
        return ExitCode::from(1);
    }

    let bindgen_args = wasm_bindgen_cli_args(wasm_path, &opts.out_dir);
    let mut bindgen_cmd = Command::new("wasm-bindgen");
    bindgen_cmd.args(&bindgen_args);
    with_cargo_bin_path(&mut bindgen_cmd);

    match bindgen_cmd.status() {
        Ok(s) if s.success() => {}
        Ok(s) => {
            eprintln!(
                "wasm-bindgen failed with exit code: {s}\n\
                 hint: install matching CLI via `cargo install wasm-bindgen-cli --version {locked_ver} --locked`"
            );
            return ExitCode::from(1);
        }
        Err(err) => {
            eprintln!(
                "failed to execute `wasm-bindgen`: {err}\n\
                 hint: install matching CLI via `cargo install wasm-bindgen-cli --version {locked_ver} --locked`"
            );
            return ExitCode::from(1);
        }
    }

    let out_js = opts.out_dir.join("autocompare_store_redb.js");
    let out_wasm = opts.out_dir.join("autocompare_store_redb_bg.wasm");

    if opts.optimize {
        let mut opt_cmd = Command::new("wasm-opt");
        opt_cmd.args([
            "-Oz",
            "-o",
            &out_wasm.to_string_lossy(),
            &out_wasm.to_string_lossy(),
        ]);
        with_cargo_bin_path(&mut opt_cmd);
        match opt_cmd.status() {
            Ok(s) if s.success() => println!("wasm-opt -Oz applied to {}", out_wasm.display()),
            Ok(s) => eprintln!("warning: wasm-opt exited with {s}; keeping unoptimized .wasm"),
            Err(_) => eprintln!("note: wasm-opt not found on PATH; skipping size pass"),
        }
    }

    let js_len = match fs::metadata(&out_js) {
        Ok(m) if m.len() > 0 => m.len(),
        _ => {
            eprintln!(
                "error: wasm-bindgen did not emit non-empty '{}'",
                out_js.display()
            );
            return ExitCode::from(1);
        }
    };
    let bg_wasm_len = match fs::metadata(&out_wasm) {
        Ok(m) if m.len() > 0 => m.len(),
        _ => {
            eprintln!(
                "error: wasm-bindgen did not emit non-empty '{}'",
                out_wasm.display()
            );
            return ExitCode::from(1);
        }
    };

    println!(
        "wasm-bindgen: ok ({} = {} B, {} = {} B)",
        out_js.display(),
        js_len,
        out_wasm.display(),
        bg_wasm_len
    );
    ExitCode::SUCCESS
}

fn cmd_check_parity() -> ExitCode {
    let round_dir = ".unlazy/v1/evidence/wave-0/round-0";
    let status = Command::new("tools/parity-harness/run-round.sh")
        .arg(round_dir)
        .status();

    match status {
        Ok(s) if s.success() => ExitCode::SUCCESS,
        Ok(s) => ExitCode::from(s.code().and_then(|c| u8::try_from(c).ok()).unwrap_or(1)),
        Err(err) => {
            eprintln!("failed to run parity harness: {err}");
            ExitCode::from(1)
        }
    }
}

fn cmd_ci() -> ExitCode {
    println!("running xtask ci pipeline...");
    if cmd_layers() != ExitCode::SUCCESS {
        return ExitCode::from(1);
    }
    if cmd_secrets() != ExitCode::SUCCESS {
        return ExitCode::from(1);
    }
    if cmd_wasm(&WasmOptions::default()) != ExitCode::SUCCESS {
        return ExitCode::from(1);
    }
    println!("ci: ok");
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_crate_layer_mapping() {
        assert_eq!(crate_layer("autocompare-evidence"), Some(0));
        assert_eq!(crate_layer("autocompare-diff"), Some(0));
        assert_eq!(crate_layer("autocompare-store-api"), Some(0));
        assert_eq!(crate_layer("autocompare-comparator-api"), Some(0));
        assert_eq!(crate_layer("autocompare-grammar-api"), Some(0));
        assert_eq!(crate_layer("autocompare-vfs-api"), Some(0));
        assert_eq!(crate_layer("autocompare-format-api"), Some(0));
        assert_eq!(crate_layer("autocompare-vfs"), Some(1));
        assert_eq!(crate_layer("autocompare-compare"), Some(2));
        assert_eq!(crate_layer("autocompare-store-redb"), Some(2));
        assert_eq!(crate_layer("autocompare-cli"), Some(3));
        assert_eq!(crate_layer("autocompare-server"), Some(3));
        assert_eq!(crate_layer("autocompare-desktop"), Some(3));
        assert_eq!(crate_layer("autocompare-gui"), None);
        assert_eq!(crate_layer("unknown-crate"), None);
    }

    #[test]
    fn test_extract_package_name() {
        let manifest = r#"
[package]
name = "autocompare-test"
version = "0.1.0"
"#;
        assert_eq!(
            extract_package_name(manifest),
            Some("autocompare-test".to_string())
        );
    }

    #[test]
    fn test_extract_locked_package_version() {
        let lock_sample = r#"
[[package]]
name = "wasm-bindgen-shared"
version = "0.2.130"

[[package]]
name = "wasm-bindgen"
version = "0.2.130"
source = "registry+https://github.com/rust-lang/crates.io-index"
"#;
        assert_eq!(
            extract_locked_package_version(lock_sample, "wasm-bindgen"),
            Some("0.2.130".to_string())
        );
        assert_eq!(
            extract_locked_package_version(lock_sample, "missing-pkg"),
            None
        );
    }

    #[test]
    fn test_parse_wasm_args_and_command_builders() {
        let opts = parse_wasm_args(["--bindgen", "--out-dir", "dist/wasm", "--optimize"], false)
            .unwrap_or_default();
        assert!(opts.run_bindgen);
        assert!(opts.optimize);
        assert_eq!(opts.out_dir, PathBuf::from("dist/wasm"));

        let eq_opts = parse_wasm_args(["--out-dir=custom/out"], true).unwrap_or_default();
        assert!(eq_opts.run_bindgen);
        assert_eq!(eq_opts.out_dir, PathBuf::from("custom/out"));

        assert!(parse_wasm_args(["--unknown"], false).is_err());
        assert!(parse_wasm_args(["--out-dir"], false).is_err());

        let clippy_args = wasm_check_cargo_args("clippy");
        assert!(clippy_args.contains(&"wasm32-unknown-unknown".to_string()));
        assert!(clippy_args.contains(&"autocompare-store-redb".to_string()));
        assert!(clippy_args.contains(&"-D".to_string()));

        let bg_args = wasm_bindgen_cli_args(
            Path::new("target/wasm32-unknown-unknown/release/autocompare_store_redb.wasm"),
            Path::new("apps/desktop/public/wasm"),
        );
        assert_eq!(
            bg_args,
            vec![
                "--target",
                "web",
                "--out-dir",
                "apps/desktop/public/wasm",
                "--out-name",
                "autocompare_store_redb",
                "target/wasm32-unknown-unknown/release/autocompare_store_redb.wasm",
            ]
        );
    }

    #[test]
    fn secrets_shape_fp_bare_names_ignored() {
        // docs mention bare pattern names (e.g. checks/release-w1/REPORT.md:7)
        let doc =
            "secrets (private-key/`ghp_`/`github_pat_`/`AKIA` scan, `.png` skip, khud ko skip)";
        assert_eq!(classify_secret_line(doc), None);
        assert_eq!(classify_secret_line("use `ghp_` prefix here"), None);
        assert_eq!(classify_secret_line("see `github_pat_` docs"), None);
        assert_eq!(classify_secret_line("short ghp_abc still fine"), None);
    }

    #[test]
    fn secrets_shape_boundary_lengths() {
        let tail19: String = "a".repeat(19);
        let tail20: String = "a".repeat(20);
        assert_eq!(classify_secret_line(&format!("x ghp_{tail19} y")), None);
        assert_eq!(
            classify_secret_line(&format!("x ghp_{tail20} y")),
            Some("GitHub personal access token detected")
        );
    }

    #[test]
    fn secrets_shape_real_tokens_detected() {
        let classic = "ghp_".to_string() + &"a".repeat(36);
        assert_eq!(
            classify_secret_line(&format!("token = \"{classic}\"")),
            Some("GitHub personal access token detected")
        );
        let fine = "github_pat_".to_string() + &"B".repeat(30);
        assert_eq!(
            classify_secret_line(&format!("token = \"{fine}\"")),
            Some("GitHub personal access token detected")
        );
        // canonical shapes built via concat so this file holds no literal secret
        let akia_test = concat!("AK", "IA").to_string() + &"B".repeat(16);
        assert_eq!(
            classify_secret_line(&format!("key = \"{akia_test}\"")),
            Some("AWS Access Key ID detected")
        );
        let banner = format!("-----{}-----", concat!("BEGIN ", "PRIVATE ", "KEY"));
        assert_eq!(
            classify_secret_line(&banner),
            Some("private key banner detected")
        );
    }

    #[test]
    fn test_extract_dependencies() {
        let manifest = r#"
[dependencies]
autocompare-diff = { path = "../diff" }
clap = "4"
"#;
        let deps = extract_dependencies(manifest);
        assert!(deps.contains(&"autocompare-diff".to_string()));
        assert!(deps.contains(&"clap".to_string()));
    }
}
