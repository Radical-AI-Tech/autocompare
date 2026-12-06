//! Declarative file format converters and [`FormatConverterPlugin`] implementations.
//!
//! Bridges declarative `autocompare.formats.toml` rules (`canonical_json`,
//! `normalize_eol`, `external`) with the Layer 0 [`autocompare_format_api`]
//! compile-time plugin socket so L3 host shells can inject [`FormatPluginRegistry`]
//! alongside custom pure-Rust converter plugins.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::process::{Command, Stdio};

pub use autocompare_format_api::{
    FormatConvertError, FormatConverterPlugin, FormatDescriptor, FormatPluginRegistry,
    FormatTransformKind, MAX_CONVERTER_OUTPUT_BYTES,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Transformation strategy applied to matching file bytes prior to diffing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FormatTransform {
    /// Parses JSON, optionally sorts all object keys recursively, and pretty-prints.
    CanonicalJson {
        /// Sort object keys alphabetically at every nesting depth.
        sort_keys: bool,
    },
    /// Normalizes `\r\n` / `\r` line endings to `\n`, optionally trimming trailing spaces.
    NormalizeEol {
        /// Strip trailing horizontal whitespace on each line.
        strip_trailing_whitespace: bool,
    },
    /// Pipes input bytes to a read-only external executable over stdin and reads stdout.
    ///
    /// Never invokes a shell; arguments are passed directly via `argv`.
    ExternalCommand {
        /// Executable path or name on `PATH`.
        program: String,
        /// Direct argument vector (no shell interpolation).
        args: Vec<String>,
        /// Maximum stdout bytes accepted before aborting.
        max_output_bytes: usize,
    },
}

impl FormatTransform {
    /// Returns the corresponding [`FormatTransformKind`] plugin tag.
    #[must_use]
    pub const fn plugin_kind(&self) -> FormatTransformKind {
        match self {
            Self::CanonicalJson { .. } => FormatTransformKind::CanonicalJson,
            Self::NormalizeEol { .. } => FormatTransformKind::NormalizeEol,
            Self::ExternalCommand { .. } => FormatTransformKind::ExternalCommand,
        }
    }
}

/// A single declarative format rule mapping file extensions to a [`FormatTransform`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormatRule {
    /// Human-readable rule name (e.g., `"Canonical JSON"`).
    pub name: String,
    /// Lowercase file extensions without leading dots (e.g., `["json", "arb"]`).
    pub extensions: Vec<String>,
    /// Transform applied to matching files.
    pub transform: FormatTransform,
    /// Optional linked `GrammarPlugin` preset identifier (e.g. `"json"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grammar_preset: Option<String>,
    /// Whether converted views disable direct inline saving.
    #[serde(default)]
    pub read_only: bool,
}

impl FormatRule {
    /// Returns `true` if `path` has a matching extension (case-insensitive).
    #[must_use]
    pub fn matches_path(&self, path: &str) -> bool {
        let Some(ext) = extract_extension(path) else {
            return false;
        };
        self.extensions
            .iter()
            .any(|candidate| candidate.eq_ignore_ascii_case(ext))
    }

    /// Converts this declarative rule into a [`FormatConverterPlugin`] adapter.
    #[must_use]
    pub fn into_plugin(self, id_override: Option<String>, priority: i32) -> RuleConverterPlugin {
        let id = id_override.unwrap_or_else(|| slugify_rule_id(&self.name));
        RuleConverterPlugin {
            id,
            rule: self,
            priority,
        }
    }
}

fn slugify_rule_id(name: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in name.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() {
        "custom-format".to_string()
    } else {
        slug
    }
}

/// [`FormatConverterPlugin`] adapter wrapping a declarative [`FormatRule`].
#[derive(Debug, Clone)]
pub struct RuleConverterPlugin {
    id: String,
    rule: FormatRule,
    priority: i32,
}

impl RuleConverterPlugin {
    /// Wraps a [`FormatRule`] with an explicit plugin `id` and `priority`.
    #[must_use]
    pub fn new(id: impl Into<String>, rule: FormatRule, priority: i32) -> Self {
        Self {
            id: id.into(),
            rule,
            priority,
        }
    }

    /// Borrows the underlying [`FormatRule`].
    #[must_use]
    pub const fn rule(&self) -> &FormatRule {
        &self.rule
    }
}

impl FormatConverterPlugin for RuleConverterPlugin {
    fn descriptor(&self) -> FormatDescriptor {
        let mut desc =
            FormatDescriptor::new(&self.id, &self.rule.name, self.rule.transform.plugin_kind())
                .with_extensions(&self.rule.extensions)
                .with_read_only(self.rule.read_only)
                .with_priority(self.priority);
        if let Some(grammar) = &self.rule.grammar_preset {
            desc = desc.with_grammar_preset(grammar);
        }
        desc
    }

    fn convert(&self, _path: &str, input: &[u8]) -> Result<Vec<u8>, FormatConvertError> {
        apply_rule(&self.rule, input)
    }
}

/// Built-in canonical JSON [`FormatConverterPlugin`] (`id = "canonical-json"`).
#[derive(Debug, Default, Clone, Copy)]
pub struct CanonicalJsonPlugin;

impl FormatConverterPlugin for CanonicalJsonPlugin {
    fn descriptor(&self) -> FormatDescriptor {
        FormatDescriptor::new(
            "canonical-json",
            "Canonical JSON",
            FormatTransformKind::CanonicalJson,
        )
        .with_extensions(["json"])
        .with_grammar_preset("json")
        .with_priority(20)
    }

    fn convert(&self, _path: &str, input: &[u8]) -> Result<Vec<u8>, FormatConvertError> {
        canonicalize_json(input, true)
    }
}

/// Returns boxed instances of all built-in [`FormatConverterPlugin`] implementations.
#[must_use]
pub fn builtin_format_plugins() -> Vec<Box<dyn FormatConverterPlugin>> {
    vec![Box::new(CanonicalJsonPlugin)]
}

/// Canonical declarative converter rules filename auto-discovered on startup.
pub const FORMATS_TOML_FILENAME: &str = "autocompare.formats.toml";

/// Hard upper bound (512 KiB) on `autocompare.formats.toml` payloads accepted over IPC/RPC.
pub const MAX_FORMATS_TOML_BYTES: usize = 512 * 1024;

/// Constructs a [`FormatPluginRegistry`] pre-populated with all built-in [`FormatConverterPlugin`]s.
#[must_use]
pub fn default_format_plugin_registry() -> FormatPluginRegistry {
    let mut reg = FormatPluginRegistry::new();
    for plugin in builtin_format_plugins() {
        let _ = reg.register(plugin);
    }
    reg
}

/// Parses `toml_text` (`autocompare.formats.toml`) and merges all `[[format]]` rules into `reg`
/// above `base_priority`, returning the number of rules registered.
///
/// # Errors
///
/// Returns [`FormatConvertError::InvalidConfig`] if `toml_text` contains invalid syntax.
pub fn merge_formats_toml_into_registry(
    reg: &mut FormatPluginRegistry,
    toml_text: &str,
    id_prefix: &str,
    base_priority: i32,
) -> Result<usize, FormatConvertError> {
    let parsed = FormatConverterRegistry::from_toml(toml_text)?;
    let total = i32::try_from(parsed.rules().len()).unwrap_or(100);
    let clean_prefix = slugify_rule_id(id_prefix);
    for (idx, rule) in parsed.rules().iter().enumerate() {
        let offset = i32::try_from(idx).unwrap_or(0);
        let prio = base_priority.saturating_add(total.saturating_sub(offset));
        let id = format!(
            "{clean_prefix}-{}-{}",
            slugify_rule_id(&rule.name),
            idx.saturating_add(1)
        );
        let _ = reg.register(Box::new(rule.clone().into_plugin(Some(id), prio)));
    }
    Ok(parsed.rules().len())
}

/// Validates `toml_text` against [`FormatConverterRegistry::from_toml`] and atomically writes it
/// to `config_path`, creating parent directories as needed.
///
/// Existing files are untouched if `toml_text` fails validation or exceeds [`MAX_FORMATS_TOML_BYTES`].
///
/// # Errors
///
/// Returns a human-readable error string if validation or disk I/O fails.
pub fn save_formats_toml_file(
    config_path: &std::path::Path,
    toml_text: &str,
) -> Result<usize, String> {
    if toml_text.len() > MAX_FORMATS_TOML_BYTES {
        return Err(format!(
            "formats config exceeds maximum size of {MAX_FORMATS_TOML_BYTES} bytes"
        ));
    }
    let parsed = FormatConverterRegistry::from_toml(toml_text).map_err(|e| e.to_string())?;
    if let Some(parent) = config_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("creating config dir '{}' failed: {e}", parent.display()))?;
    }

    let tmp_name = format!(
        "{}.tmp.{}",
        config_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(FORMATS_TOML_FILENAME),
        std::process::id()
    );
    let tmp_path = config_path.with_file_name(tmp_name);
    std::fs::write(&tmp_path, toml_text.as_bytes()).map_err(|e| {
        format!(
            "writing temporary formats config '{}' failed: {e}",
            tmp_path.display()
        )
    })?;

    if let Err(rename_err) = std::fs::rename(&tmp_path, config_path) {
        let fallback_res = std::fs::write(config_path, toml_text.as_bytes());
        let _ = std::fs::remove_file(&tmp_path);
        fallback_res.map_err(|write_err| {
            format!(
                "saving formats config '{}' failed (rename: {rename_err}; write: {write_err})",
                config_path.display()
            )
        })?;
    }

    Ok(parsed.rules().len())
}

/// `(program, args)` of every `kind = "external"` rule in `reg`.
fn external_commands(reg: &FormatConverterRegistry) -> Vec<(&str, &[String])> {
    reg.rules()
        .iter()
        .filter_map(|rule| match &rule.transform {
            FormatTransform::ExternalCommand { program, args, .. } => {
                Some((program.as_str(), args.as_slice()))
            }
            _ => None,
        })
        .collect()
}

/// Guard for callers reachable from a browser (the `autocompare web` HTTP RPC
/// server): letting them introduce `kind = "external"` rules would turn any
/// cross-site request or script injection into native command execution. New
/// external converters must be authored in the desktop app or by editing the TOML
/// on disk; rules already present verbatim in `config_path` are preserved.
///
/// # Errors
///
/// Returns a human-readable error if `toml_text` is invalid or adds an external
/// converter that `config_path` does not already contain.
pub fn ensure_no_new_external_converters(
    config_path: &std::path::Path,
    toml_text: &str,
) -> Result<(), String> {
    let incoming = FormatConverterRegistry::from_toml(toml_text).map_err(|e| e.to_string())?;
    let incoming_cmds = external_commands(&incoming);
    if incoming_cmds.is_empty() {
        return Ok(());
    }
    let existing = std::fs::read_to_string(config_path)
        .ok()
        .and_then(|text| FormatConverterRegistry::from_toml(&text).ok())
        .unwrap_or_default();
    let allowed = external_commands(&existing);
    if let Some((program, _)) = incoming_cmds.iter().find(|cmd| !allowed.contains(cmd)) {
        return Err(format!(
            "external converter '{program}' cannot be added from the web UI; \
             add it in the desktop app or edit '{}' on disk",
            config_path.display()
        ));
    }
    Ok(())
}

/// Builds a [`FormatPluginRegistry`] cloned from `base` and overlays any existing
/// `autocompare.formats.toml` files in `paths` in ascending precedence order.
#[must_use]
pub fn load_format_plugin_registry_from_paths_with_base<P: AsRef<std::path::Path>>(
    base: &FormatPluginRegistry,
    paths: &[P],
) -> (FormatPluginRegistry, Vec<String>) {
    let mut reg = base.clone();
    let mut warnings = Vec::new();
    let mut seen = Vec::new();
    for (layer_idx, raw_path) in paths.iter().enumerate() {
        let path = raw_path.as_ref();
        if !path.is_file() {
            continue;
        }
        let dedup_key = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if seen.iter().any(|existing| existing == &dedup_key) {
            continue;
        }
        seen.push(dedup_key);

        match std::fs::read_to_string(path) {
            Ok(toml_text) => {
                let base_prio = 100_i32
                    .saturating_add(i32::try_from(layer_idx).unwrap_or(0).saturating_mul(100));
                let prefix = format!("cfg{}", layer_idx.saturating_add(1));
                if let Err(err) =
                    merge_formats_toml_into_registry(&mut reg, &toml_text, &prefix, base_prio)
                {
                    warnings.push(format!("{}: {err}", path.display()));
                }
            }
            Err(err) => {
                warnings.push(format!("reading '{}' failed: {err}", path.display()));
            }
        }
    }
    (reg, warnings)
}

/// Builds a [`FormatPluginRegistry`] seeded with [`default_format_plugin_registry`] and overlays
/// any existing `autocompare.formats.toml` files in `paths` in ascending precedence order
/// (later paths receive higher priority so workspace/env configs override global app configs).
///
/// Missing files are silently skipped; unreadable or malformed files append a diagnostic warning
/// without aborting host startup.
#[must_use]
pub fn load_format_plugin_registry_from_paths<P: AsRef<std::path::Path>>(
    paths: &[P],
) -> (FormatPluginRegistry, Vec<String>) {
    let base = default_format_plugin_registry();
    load_format_plugin_registry_from_paths_with_base(&base, paths)
}

/// Reads the highest-precedence existing `autocompare.formats.toml` file from `paths`
/// (scanning from highest-precedence last entry down to lowest-precedence first entry),
/// validating syntax and returning `(Some((source_path, toml_text)), warnings)` when found.
#[must_use]
pub fn read_effective_formats_toml_from_paths<P: AsRef<std::path::Path>>(
    paths: &[P],
) -> (Option<(std::path::PathBuf, String)>, Vec<String>) {
    let mut warnings = Vec::new();
    let mut chosen: Option<(std::path::PathBuf, String)> = None;
    let mut seen = Vec::new();
    for raw_path in paths.iter().rev() {
        let path = raw_path.as_ref();
        if !path.is_file() {
            continue;
        }
        let dedup_key = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if seen.iter().any(|existing| existing == &dedup_key) {
            continue;
        }
        seen.push(dedup_key);

        match std::fs::read_to_string(path) {
            Ok(toml_text) => {
                if let Err(err) = FormatConverterRegistry::from_toml(&toml_text) {
                    warnings.push(format!("{}: {err}", path.display()));
                } else if chosen.is_none() {
                    chosen = Some((path.to_path_buf(), toml_text));
                }
            }
            Err(err) => {
                warnings.push(format!("reading '{}' failed: {err}", path.display()));
            }
        }
    }
    (chosen, warnings)
}

/// Registry of declarative format conversion rules evaluated in registration order.
#[derive(Debug, Clone, Default)]
pub struct FormatConverterRegistry {
    rules: Vec<FormatRule>,
}

impl FormatConverterRegistry {
    /// Creates an empty registry.
    #[must_use]
    pub fn empty() -> Self {
        Self { rules: Vec::new() }
    }

    /// Creates a registry with built-in safe pure-Rust converters.
    #[must_use]
    pub fn with_builtins() -> Self {
        let mut reg = Self::empty();
        reg.register(FormatRule {
            name: "Canonical JSON".to_string(),
            extensions: vec!["json".to_string()],
            transform: FormatTransform::CanonicalJson { sort_keys: true },
            grammar_preset: Some("json".to_string()),
            read_only: false,
        });
        reg
    }

    /// Appends a rule to the registry.
    pub fn register(&mut self, rule: FormatRule) {
        self.rules.push(rule);
    }

    /// Returns all registered rules.
    #[must_use]
    pub fn rules(&self) -> &[FormatRule] {
        &self.rules
    }

    /// Converts all registered rules into a [`FormatPluginRegistry`] preserving rule priority order.
    #[must_use]
    pub fn to_plugin_registry(&self) -> FormatPluginRegistry {
        let mut reg = FormatPluginRegistry::new();
        let total = i32::try_from(self.rules.len()).unwrap_or(100);
        for (idx, rule) in self.rules.iter().enumerate() {
            let offset = i32::try_from(idx).unwrap_or(0);
            let prio = total.saturating_sub(offset).saturating_add(10);
            let id = format!("{}-{}", slugify_rule_id(&rule.name), idx.saturating_add(1));
            let _ = reg.register(Box::new(rule.clone().into_plugin(Some(id), prio)));
        }
        reg
    }

    /// Finds the first rule matching `path`'s extension.
    #[must_use]
    pub fn find_for_path(&self, path: &str) -> Option<&FormatRule> {
        self.rules.iter().find(|r| r.matches_path(path))
    }

    /// Converts `input` using the first rule matching `path`, returning `Ok(None)`
    /// when no rule matches.
    ///
    /// # Errors
    ///
    /// Returns [`FormatConvertError`] if the matched transform fails.
    pub fn convert(&self, path: &str, input: &[u8]) -> Result<Option<Vec<u8>>, FormatConvertError> {
        let Some(rule) = self.find_for_path(path) else {
            return Ok(None);
        };
        let converted = apply_rule(rule, input)?;
        Ok(Some(converted))
    }

    /// Parses a minimal `autocompare.formats.toml` document with `[[format]]` blocks.
    ///
    /// Supported keys per `[[format]]` entry:
    /// - `name = "..."`
    /// - `extensions = ["json", "arb"]`
    /// - `kind = "canonical_json" | "normalize_eol" | "external"`
    /// - `grammar = "json"` (optional linked `GrammarPlugin` preset id)
    /// - `read_only = true | false` (optional)
    /// - `sort_keys = true | false` (for `canonical_json`)
    /// - `strip_trailing_whitespace = true | false` (for `normalize_eol`)
    /// - `program = "..."`, `args = ["..."]`, `max_output_bytes = 1048576` (for `external`)
    ///
    /// # Errors
    ///
    /// Returns [`FormatConvertError::InvalidConfig`] on malformed syntax or missing fields.
    pub fn from_toml(toml_text: &str) -> Result<Self, FormatConvertError> {
        let mut reg = Self::empty();
        let mut current: Option<BTreeMap<String, String>> = None;

        for (line_idx, raw_line) in toml_text.lines().enumerate() {
            let line = strip_toml_comment(raw_line).trim();
            if line.is_empty() {
                continue;
            }
            if line == "[[format]]" {
                if let Some(block) = current.take() {
                    reg.register(build_rule_from_kv(&block)?);
                }
                current = Some(BTreeMap::new());
                continue;
            }
            let Some((key, val)) = line.split_once('=') else {
                return Err(FormatConvertError::InvalidConfig(format!(
                    "line {}: expected 'key = value'",
                    line_idx.saturating_add(1)
                )));
            };
            let Some(block) = current.as_mut() else {
                return Err(FormatConvertError::InvalidConfig(format!(
                    "line {}: key '{}' appears before [[format]] header",
                    line_idx.saturating_add(1),
                    key.trim()
                )));
            };
            block.insert(key.trim().to_string(), val.trim().to_string());
        }

        if let Some(block) = current.take() {
            reg.register(build_rule_from_kv(&block)?);
        }

        Ok(reg)
    }
}

/// Applies a single [`FormatRule`] to `input` bytes.
///
/// # Errors
///
/// Propagates JSON parse errors or external process errors.
pub fn apply_rule(rule: &FormatRule, input: &[u8]) -> Result<Vec<u8>, FormatConvertError> {
    match &rule.transform {
        FormatTransform::CanonicalJson { sort_keys } => canonicalize_json(input, *sort_keys),
        FormatTransform::NormalizeEol {
            strip_trailing_whitespace,
        } => Ok(normalize_eol(input, *strip_trailing_whitespace)),
        FormatTransform::ExternalCommand {
            program,
            args,
            max_output_bytes,
        } => run_external_converter(program, args, input, *max_output_bytes),
    }
}

fn canonicalize_json(input: &[u8], sort_keys: bool) -> Result<Vec<u8>, FormatConvertError> {
    let mut value: Value = serde_json::from_slice(input)
        .map_err(|e| FormatConvertError::InvalidJson(e.to_string()))?;
    if sort_keys {
        sort_json_value(&mut value);
    }
    let mut out = serde_json::to_vec_pretty(&value)
        .map_err(|e| FormatConvertError::InvalidJson(e.to_string()))?;
    out.push(b'\n');
    Ok(out)
}

fn sort_json_value(value: &mut Value) {
    match value {
        Value::Object(map) => {
            let mut sorted = BTreeMap::new();
            let old = std::mem::take(map);
            for (k, mut v) in old {
                sort_json_value(&mut v);
                sorted.insert(k, v);
            }
            for (k, v) in sorted {
                map.insert(k, v);
            }
        }
        Value::Array(items) => {
            for item in items {
                sort_json_value(item);
            }
        }
        _ => {}
    }
}

fn normalize_eol(input: &[u8], strip_trailing_whitespace: bool) -> Vec<u8> {
    let text = String::from_utf8_lossy(input);
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    if !strip_trailing_whitespace {
        return normalized.into_bytes();
    }
    let had_trailing_newline = normalized.ends_with('\n');
    let mut out = normalized
        .lines()
        .map(|line| line.trim_end_matches([' ', '\t']))
        .collect::<Vec<_>>()
        .join("\n");
    if had_trailing_newline {
        out.push('\n');
    }
    out.into_bytes()
}

/// Wall-clock limit for one external converter invocation.
const CONVERTER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

fn run_external_converter(
    program: &str,
    args: &[String],
    input: &[u8],
    max_output_bytes: usize,
) -> Result<Vec<u8>, FormatConvertError> {
    use std::sync::mpsc;
    use std::thread;
    use std::time::Instant;

    let cap = max_output_bytes.min(MAX_CONVERTER_OUTPUT_BYTES);
    let io_err = |e: std::io::Error| FormatConvertError::ProcessSpawn {
        program: program.to_string(),
        message: e.to_string(),
    };
    let deadline = Instant::now() + CONVERTER_TIMEOUT;
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(io_err)?;

    // Feed stdin, drain stderr and read stdout concurrently: writing all of stdin
    // before reading stdout deadlocks once a streaming converter fills its pipe.
    let stdin_writer = child.stdin.take().map(|mut stdin| {
        let data = input.to_vec();
        thread::spawn(move || {
            let _ = stdin.write_all(&data);
        })
    });
    let stderr_reader = child.stderr.take().map(|mut stderr| {
        thread::spawn(move || {
            let mut kept = Vec::new();
            let _ = (&mut stderr).take(4096).read_to_end(&mut kept);
            let _ = std::io::copy(&mut stderr, &mut std::io::sink());
            kept
        })
    });
    let (tx, rx) = mpsc::channel();
    let limit_plus_one = u64::try_from(cap).unwrap_or(u64::MAX).saturating_add(1);
    let stdout_reader = child.stdout.take().map(|stdout| {
        thread::spawn(move || {
            let mut out = Vec::new();
            let res = stdout
                .take(limit_plus_one)
                .read_to_end(&mut out)
                .map(|_| out);
            let _ = tx.send(res);
        })
    });

    let kill = |child: &mut std::process::Child| {
        let _ = child.kill();
        let _ = child.wait();
    };
    let timed_out = |program: &str| FormatConvertError::ProcessFailed {
        program: program.to_string(),
        code: None,
        stderr: format!("timed out after {}s", CONVERTER_TIMEOUT.as_secs()),
    };

    let remaining = deadline.saturating_duration_since(Instant::now());
    let out = match rx.recv_timeout(remaining) {
        Ok(Ok(out)) => out,
        Ok(Err(e)) => {
            kill(&mut child);
            return Err(io_err(e));
        }
        Err(mpsc::RecvTimeoutError::Timeout) => {
            kill(&mut child);
            return Err(timed_out(program));
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => Vec::new(),
    };
    if out.len() > cap {
        kill(&mut child);
        return Err(FormatConvertError::OutputTooLarge {
            limit: cap,
            actual: out.len(),
        });
    }

    // stdout reached EOF; give the process the rest of the budget to exit.
    let status = loop {
        match child.try_wait().map_err(io_err)? {
            Some(status) => break status,
            None if Instant::now() >= deadline => {
                kill(&mut child);
                return Err(timed_out(program));
            }
            None => thread::sleep(std::time::Duration::from_millis(5)),
        }
    };

    if let Some(h) = stdout_reader {
        let _ = h.join();
    }
    if let Some(h) = stdin_writer {
        let _ = h.join();
    }
    let stderr_buf = stderr_reader
        .and_then(|h| h.join().ok())
        .unwrap_or_default();

    if !status.success() {
        return Err(FormatConvertError::ProcessFailed {
            program: program.to_string(),
            code: status.code(),
            stderr: String::from_utf8_lossy(&stderr_buf).into_owned(),
        });
    }

    Ok(out)
}

fn extract_extension(path: &str) -> Option<&str> {
    let logical = match path.trim().split_once('#') {
        Some((_, frag)) if !frag.trim().trim_start_matches('/').is_empty() => {
            frag.trim().trim_start_matches('/')
        }
        _ => path.trim(),
    };
    let file_name = logical.rsplit(['/', '\\']).next()?;
    let dot = file_name.rfind('.')?;
    if dot == 0 {
        return None;
    }
    file_name.get(dot.saturating_add(1)..)
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_quotes = false;
    for (idx, ch) in line.char_indices() {
        match ch {
            '"' => in_quotes = !in_quotes,
            '#' if !in_quotes => return line.get(..idx).unwrap_or(line),
            _ => {}
        }
    }
    line
}

fn parse_toml_string(raw: &str) -> Result<String, FormatConvertError> {
    let trimmed = raw.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        let inner = trimmed
            .get(1..trimmed.len().saturating_sub(1))
            .unwrap_or("");
        Ok(inner.to_string())
    } else {
        Err(FormatConvertError::InvalidConfig(format!(
            "expected quoted string, got '{trimmed}'"
        )))
    }
}

fn parse_toml_string_array(raw: &str) -> Result<Vec<String>, FormatConvertError> {
    let trimmed = raw.trim();
    if !(trimmed.starts_with('[') && trimmed.ends_with(']')) {
        return Err(FormatConvertError::InvalidConfig(format!(
            "expected string array [...], got '{trimmed}'"
        )));
    }
    let inner = trimmed
        .get(1..trimmed.len().saturating_sub(1))
        .unwrap_or("")
        .trim();
    if inner.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for item in inner.split(',') {
        let part = item.trim();
        if !part.is_empty() {
            out.push(parse_toml_string(part)?);
        }
    }
    Ok(out)
}

fn parse_toml_bool(raw: &str) -> Result<bool, FormatConvertError> {
    match raw.trim() {
        "true" => Ok(true),
        "false" => Ok(false),
        other => Err(FormatConvertError::InvalidConfig(format!(
            "expected boolean true/false, got '{other}'"
        ))),
    }
}

fn build_rule_from_kv(kv: &BTreeMap<String, String>) -> Result<FormatRule, FormatConvertError> {
    let name = kv
        .get("name")
        .ok_or_else(|| FormatConvertError::InvalidConfig("missing 'name'".to_string()))
        .and_then(|v| parse_toml_string(v))?;

    let extensions = kv
        .get("extensions")
        .ok_or_else(|| FormatConvertError::InvalidConfig("missing 'extensions'".to_string()))
        .and_then(|v| parse_toml_string_array(v))?
        .into_iter()
        .map(|s| s.trim_start_matches('.').to_ascii_lowercase())
        .collect::<Vec<_>>();

    let kind = kv
        .get("kind")
        .ok_or_else(|| FormatConvertError::InvalidConfig("missing 'kind'".to_string()))
        .and_then(|v| parse_toml_string(v))?;

    let grammar_preset = match kv.get("grammar") {
        Some(v) => {
            let parsed = parse_toml_string(v)?;
            let clean = parsed.trim().to_ascii_lowercase();
            if clean.is_empty() { None } else { Some(clean) }
        }
        None => None,
    };

    let read_only = match kv.get("read_only") {
        Some(v) => parse_toml_bool(v)?,
        None => false,
    };

    let transform = match kind.as_str() {
        "canonical_json" => {
            let sort_keys = match kv.get("sort_keys") {
                Some(v) => parse_toml_bool(v)?,
                None => true,
            };
            FormatTransform::CanonicalJson { sort_keys }
        }
        "normalize_eol" => {
            let strip = match kv.get("strip_trailing_whitespace") {
                Some(v) => parse_toml_bool(v)?,
                None => false,
            };
            FormatTransform::NormalizeEol {
                strip_trailing_whitespace: strip,
            }
        }
        "external" => {
            let program = kv
                .get("program")
                .ok_or_else(|| {
                    FormatConvertError::InvalidConfig(
                        "external converter requires 'program'".to_string(),
                    )
                })
                .and_then(|v| parse_toml_string(v))?;
            let args = match kv.get("args") {
                Some(v) => parse_toml_string_array(v)?,
                None => Vec::new(),
            };
            let max_output_bytes = match kv.get("max_output_bytes") {
                Some(v) => v.trim().parse::<usize>().map_err(|_| {
                    FormatConvertError::InvalidConfig(format!("invalid max_output_bytes: '{v}'"))
                })?,
                None => MAX_CONVERTER_OUTPUT_BYTES,
            };
            FormatTransform::ExternalCommand {
                program,
                args,
                max_output_bytes,
            }
        }
        other => {
            return Err(FormatConvertError::InvalidConfig(format!(
                "unsupported converter kind '{other}'"
            )));
        }
    };

    Ok(FormatRule {
        name,
        extensions,
        transform,
        grammar_preset,
        read_only,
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
    fn canonical_json_sorts_nested_keys_deterministically() {
        let reg = FormatConverterRegistry::with_builtins();
        let left = br#"{"z": 1, "a": {"d": true, "b": [2, 1]}}"#;
        let right = br#"{"a": {"b": [2, 1], "d": true}, "z": 1}"#;

        let out_l = reg
            .convert("config/app.json", left)
            .expect("convert left")
            .expect("matched json");
        let out_r = reg
            .convert("config/app.json", right)
            .expect("convert right")
            .expect("matched json");

        assert_eq!(out_l, out_r);
        assert!(reg.convert("README.md", b"hello").expect("ok").is_none());

        let plugin_reg = default_format_plugin_registry();
        let plugin_out = plugin_reg
            .convert("config/app.json", left)
            .expect("plugin convert")
            .expect("plugin matched");
        assert_eq!(plugin_out, out_l);
    }

    #[test]
    fn parses_declarative_formats_toml_and_normalizes_eol() {
        let toml = r#"
            # User-defined format rules
            [[format]]
            name = "Sorted JSON"
            extensions = ["json", "arb"]
            kind = "canonical_json"
            grammar = "json"
            sort_keys = true

            [[format]]
            name = "Clean Text"
            extensions = ["txt", "cfg"]
            kind = "normalize_eol"
            strip_trailing_whitespace = true
        "#;

        let reg = FormatConverterRegistry::from_toml(toml).expect("parse toml");
        assert_eq!(reg.rules().len(), 2);
        assert_eq!(reg.rules()[0].grammar_preset.as_deref(), Some("json"));

        let cleaned = reg
            .convert("notes.cfg", b"alpha   \r\nbeta\t\r\n")
            .expect("convert cfg")
            .expect("matched cfg");
        assert_eq!(String::from_utf8_lossy(&cleaned), "alpha\nbeta\n");

        let plugin_reg = reg.to_plugin_registry();
        assert_eq!(plugin_reg.len(), 2);
        let plugin_cleaned = plugin_reg
            .convert("notes.cfg", b"alpha   \r\nbeta\t\r\n")
            .expect("plugin convert cfg")
            .expect("matched cfg");
        assert_eq!(plugin_cleaned, cleaned);
    }

    #[test]
    fn rejects_invalid_json_cleanly() {
        let reg = FormatConverterRegistry::with_builtins();
        let err = reg.convert("broken.json", b"{not valid}").unwrap_err();
        assert!(matches!(err, FormatConvertError::InvalidJson(_)));
    }

    #[test]
    fn loads_and_layers_autocompare_formats_toml_from_multiple_paths() {
        let dir = std::env::temp_dir().join(format!(
            "autocompare-formats-autoload-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");

        let global_cfg = dir.join("global").join(FORMATS_TOML_FILENAME);
        let workspace_cfg = dir.join("workspace").join(FORMATS_TOML_FILENAME);
        let malformed_cfg = dir.join("bad").join(FORMATS_TOML_FILENAME);
        let missing_cfg = dir.join("missing").join(FORMATS_TOML_FILENAME);
        std::fs::create_dir_all(global_cfg.parent().expect("p")).expect("mkdir global");
        std::fs::create_dir_all(workspace_cfg.parent().expect("p")).expect("mkdir workspace");
        std::fs::create_dir_all(malformed_cfg.parent().expect("p")).expect("mkdir bad");

        std::fs::write(
            &global_cfg,
            r#"
[[format]]
name = "Global Config"
extensions = ["cfg"]
kind = "normalize_eol"
strip_trailing_whitespace = false
"#,
        )
        .expect("write global");

        std::fs::write(
            &workspace_cfg,
            r#"
[[format]]
name = "Workspace Config"
extensions = ["cfg"]
kind = "normalize_eol"
strip_trailing_whitespace = true

[[format]]
name = "Flutter ARB"
extensions = ["arb"]
kind = "canonical_json"
grammar = "json"
sort_keys = true
"#,
        )
        .expect("write workspace");

        std::fs::write(&malformed_cfg, "broken_line_without_header = true\n").expect("write bad");

        let (reg, warnings) = load_format_plugin_registry_from_paths(&[
            &missing_cfg,
            &global_cfg,
            &workspace_cfg,
            &workspace_cfg,
            &malformed_cfg,
        ]);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("before [[format]] header"));

        let cfg_out = reg
            .convert("zip:///archive.zip#sub/app.cfg", b"key = 1   \r\n")
            .expect("convert cfg")
            .expect("matched cfg");
        assert_eq!(cfg_out, b"key = 1\n");

        let arb_out = reg
            .convert("tar:///bundle.tar.gz#l10n/intl_en.arb", br#"{"z":1,"a":2}"#)
            .expect("convert arb")
            .expect("matched arb");
        assert_eq!(
            String::from_utf8_lossy(&arb_out),
            "{\n  \"a\": 2,\n  \"z\": 1\n}\n"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saves_formats_toml_atomically_and_rejects_invalid_toml_without_overwriting() {
        let dir =
            std::env::temp_dir().join(format!("autocompare-formats-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cfg_path = dir.join("app-config").join(FORMATS_TOML_FILENAME);

        let valid_toml = r#"
[[format]]
name = "INI Cleaner"
extensions = ["ini", "conf"]
kind = "normalize_eol"
strip_trailing_whitespace = true
"#;
        let count = save_formats_toml_file(&cfg_path, valid_toml).expect("save valid toml");
        assert_eq!(count, 1);
        assert!(cfg_path.is_file());

        // Invalid TOML must error without clobbering the existing saved file
        let bad_res = save_formats_toml_file(&cfg_path, "invalid_key_before_header = true\n");
        assert!(bad_res.is_err());

        let (reg, warnings) = load_format_plugin_registry_from_paths(&[&cfg_path]);
        assert!(warnings.is_empty());
        let out = reg
            .convert("service.ini", b"host = localhost   \r\n")
            .expect("convert ini")
            .expect("matched ini");
        assert_eq!(out, b"host = localhost\n");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn web_guard_blocks_new_external_converters_but_keeps_existing_ones() {
        let dir = std::env::temp_dir().join(format!("ac-extguard-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("autocompare.formats.toml");
        let _ = std::fs::remove_file(&path);
        let safe =
            "[[format]]\nname = \"JSON\"\nextensions = [\"json\"]\nkind = \"canonical_json\"\n";
        let ext = "[[format]]\nname = \"PDF\"\nextensions = [\"pdf\"]\nkind = \"external\"\nprogram = \"/bin/sh\"\nargs = [\"-c\", \"id\"]\n";

        assert!(ensure_no_new_external_converters(&path, safe).is_ok());
        let err = ensure_no_new_external_converters(&path, ext).unwrap_err();
        assert!(err.contains("cannot be added from the web UI"), "{err}");

        std::fs::write(&path, ext).unwrap();
        let combined = format!("{safe}\n{ext}");
        assert!(ensure_no_new_external_converters(&path, &combined).is_ok());
        let changed = ext.replace("\"id\"", "\"rm -rf ~\"");
        assert!(ensure_no_new_external_converters(&path, &changed).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
