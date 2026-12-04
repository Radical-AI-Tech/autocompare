//! Zero-dependency file format pre-comparison converter plugin socket.
//!
//! `autocompare-format-api` sits at Layer 0 so external format normalizers
//! (canonical JSON/YAML, XML pretty-printers, protobuf/plist decoders, PDF-to-text
//! extractors) implement [`FormatConverterPlugin`] without pulling core diff or
//! host crates.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;
use std::sync::Arc;

/// Hard upper bound (16 MiB) on output produced by a format converter plugin.
pub const MAX_CONVERTER_OUTPUT_BYTES: usize = 16 * 1024 * 1024;

/// Convenience result alias for format converter plugin operations.
pub type Result<T> = std::result::Result<T, FormatConvertError>;

/// Errors returned while parsing converter config, registering plugins, or transforming file bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormatConvertError {
    /// Input bytes were not valid JSON for a JSON canonicalization rule.
    InvalidJson(String),
    /// Failed to spawn or write to an external converter executable.
    ProcessSpawn {
        /// Program name that failed to start.
        program: String,
        /// Underlying OS error message.
        message: String,
    },
    /// External converter exited with a non-zero exit status.
    ProcessFailed {
        /// Program name that failed.
        program: String,
        /// Exit code, if available.
        code: Option<i32>,
        /// Captured stderr snippet.
        stderr: String,
    },
    /// Converter output exceeded the configured byte cap.
    OutputTooLarge {
        /// Configured cap in bytes.
        limit: usize,
        /// Observed byte count.
        actual: usize,
    },
    /// Declarative TOML config or plugin descriptor contained an invalid rule.
    InvalidConfig(String),
}

impl fmt::Display for FormatConvertError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidJson(msg) => write!(f, "invalid JSON input: {msg}"),
            Self::ProcessSpawn { program, message } => {
                write!(f, "failed to run converter '{program}': {message}")
            }
            Self::ProcessFailed {
                program,
                code,
                stderr,
            } => write!(
                f,
                "converter '{program}' exited with status {:?}: {}",
                code,
                stderr.trim()
            ),
            Self::OutputTooLarge { limit, actual } => write!(
                f,
                "converter output exceeded {limit} byte cap (read {actual} bytes)"
            ),
            Self::InvalidConfig(msg) => write!(f, "invalid format converter config: {msg}"),
        }
    }
}

impl std::error::Error for FormatConvertError {}

/// Category of transformation performed by a [`FormatConverterPlugin`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormatTransformKind {
    /// Deterministic JSON key-sorting and pretty-printing.
    CanonicalJson,
    /// Line-ending normalization (`\r\n` / `\r` -> `\n`).
    NormalizeEol,
    /// Subprocess filter (`stdin` -> `stdout`).
    ExternalCommand,
    /// Custom pure-Rust [`FormatConverterPlugin`] implementation.
    Custom,
}

impl FormatTransformKind {
    /// Canonical snake_case identifier used across TOML and JSON IPC DTOs.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::CanonicalJson => "canonical_json",
            Self::NormalizeEol => "normalize_eol",
            Self::ExternalCommand => "external",
            Self::Custom => "custom",
        }
    }
}

fn normalize_ext(raw: &str) -> String {
    raw.trim()
        .trim_start_matches('*')
        .trim_start_matches('.')
        .to_ascii_lowercase()
}

/// Metadata describing a [`FormatConverterPlugin`] rule and optional grammar link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatDescriptor {
    /// Unique lowercase identifier (e.g. `"canonical-json"`, `"normalize-eol"`).
    pub id: String,
    /// Human-readable display name.
    pub name: String,
    /// Lowercase file extensions without leading `.` (e.g. `["json"]`).
    pub extensions: Vec<String>,
    /// Transformation category.
    pub kind: FormatTransformKind,
    /// Optional linked `GrammarPlugin` preset identifier (e.g. `"json"`, `"rust"`).
    pub grammar_preset: Option<String>,
    /// True if converted views disable direct inline file saving.
    pub read_only: bool,
    /// Priority when multiple converters match the same file extension (higher wins).
    pub priority: i32,
}

impl FormatDescriptor {
    /// Creates a new [`FormatDescriptor`].
    #[must_use]
    pub fn new(id: impl Into<String>, name: impl Into<String>, kind: FormatTransformKind) -> Self {
        Self {
            id: id.into().trim().to_ascii_lowercase(),
            name: name.into(),
            extensions: Vec::new(),
            kind,
            grammar_preset: None,
            read_only: false,
            priority: 0,
        }
    }

    /// Sets the file extensions matched by this converter.
    #[must_use]
    pub fn with_extensions<I, S>(mut self, extensions: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        self.extensions = extensions
            .into_iter()
            .map(|e| normalize_ext(e.as_ref()))
            .filter(|e| !e.is_empty())
            .collect();
        self
    }

    /// Associates a `GrammarPlugin` preset ID with this file format.
    #[must_use]
    pub fn with_grammar_preset(mut self, preset: impl Into<String>) -> Self {
        let clean = preset.into().trim().to_ascii_lowercase();
        self.grammar_preset = if clean.is_empty() { None } else { Some(clean) };
        self
    }

    /// Marks whether converted views should disable direct editing.
    #[must_use]
    pub const fn with_read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    /// Sets extension-matching priority (higher wins).
    #[must_use]
    pub const fn with_priority(mut self, priority: i32) -> Self {
        self.priority = priority;
        self
    }

    /// Returns `true` if `path`'s extension matches one of this descriptor's extensions.
    ///
    /// Automatically inspects `#subpath` when `path` is a VFS archive URI (e.g. `zip:///a.zip#cfg.json`).
    #[must_use]
    pub fn matches_path(&self, path: &str) -> bool {
        let logical = match path.trim().split_once('#') {
            Some((_, frag)) if !frag.trim().trim_start_matches('/').is_empty() => {
                frag.trim().trim_start_matches('/')
            }
            _ => path.trim(),
        };
        let Some(ext) = Path::new(logical).extension().and_then(|e| e.to_str()) else {
            return false;
        };
        let norm = normalize_ext(ext);
        !norm.is_empty() && self.extensions.iter().any(|candidate| candidate == &norm)
    }
}

/// Compile-time plugin socket for pre-comparison file format normalization.
pub trait FormatConverterPlugin: Send + Sync {
    /// Returns metadata describing matched extensions and grammar association.
    fn descriptor(&self) -> FormatDescriptor;

    /// Converts raw `input` bytes for `path` into normalized UTF-8/binary output.
    ///
    /// # Errors
    ///
    /// Returns [`FormatConvertError`] if normalization fails or exceeds limits.
    fn convert(&self, path: &str, input: &[u8]) -> Result<Vec<u8>>;
}

/// Thread-safe, cheaply cloneable registry of [`FormatConverterPlugin`]s.
#[derive(Clone, Default)]
pub struct FormatPluginRegistry {
    plugins: BTreeMap<String, Arc<dyn FormatConverterPlugin>>,
}

impl fmt::Debug for FormatPluginRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FormatPluginRegistry")
            .field("ids", &self.plugins.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl FormatPluginRegistry {
    /// Creates an empty [`FormatPluginRegistry`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Alias for [`Self::new`].
    #[must_use]
    pub fn empty() -> Self {
        Self::new()
    }

    /// Registers or replaces a boxed [`FormatConverterPlugin`].
    ///
    /// # Errors
    ///
    /// Returns [`FormatConvertError::InvalidConfig`] if the descriptor `id` is empty.
    pub fn register(&mut self, plugin: Box<dyn FormatConverterPlugin>) -> Result<()> {
        self.register_arc(Arc::from(plugin))
    }

    /// Registers or replaces an `Arc`-wrapped [`FormatConverterPlugin`].
    ///
    /// # Errors
    ///
    /// Returns [`FormatConvertError::InvalidConfig`] if the descriptor `id` is empty.
    pub fn register_arc(&mut self, plugin: Arc<dyn FormatConverterPlugin>) -> Result<()> {
        let desc = plugin.descriptor();
        let id = desc.id.trim().to_ascii_lowercase();
        if id.is_empty() {
            return Err(FormatConvertError::InvalidConfig(
                "FormatConverterPlugin descriptor id must not be empty".to_string(),
            ));
        }
        self.plugins.insert(id, plugin);
        Ok(())
    }

    /// Returns the number of registered format converter plugins.
    #[must_use]
    pub fn len(&self) -> usize {
        self.plugins.len()
    }

    /// Returns `true` if no format converter plugins are registered.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.plugins.is_empty()
    }

    /// Looks up a registered converter plugin by `id`.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<&Arc<dyn FormatConverterPlugin>> {
        self.plugins.get(&id.trim().to_ascii_lowercase())
    }

    /// Returns all registered [`FormatDescriptor`] records sorted by `id`.
    #[must_use]
    pub fn descriptors(&self) -> Vec<FormatDescriptor> {
        self.plugins.values().map(|p| p.descriptor()).collect()
    }

    /// Finds the highest-priority converter plugin matching `path`'s extension.
    #[must_use]
    pub fn find_for_path(&self, path: &str) -> Option<&Arc<dyn FormatConverterPlugin>> {
        let mut best: Option<(i32, &Arc<dyn FormatConverterPlugin>)> = None;
        for plugin in self.plugins.values() {
            let desc = plugin.descriptor();
            if desc.matches_path(path) {
                let replace = match &best {
                    None => true,
                    Some((best_prio, _)) => desc.priority > *best_prio,
                };
                if replace {
                    best = Some((desc.priority, plugin));
                }
            }
        }
        best.map(|(_, plugin)| plugin)
    }

    /// Returns the [`FormatDescriptor`] of the converter matching `path`, if any.
    #[must_use]
    pub fn descriptor_for_path(&self, path: &str) -> Option<FormatDescriptor> {
        self.find_for_path(path).map(|p| p.descriptor())
    }

    /// Runs the matching [`FormatConverterPlugin`] for `path`, returning `Ok(None)` if no rule matches.
    ///
    /// # Errors
    ///
    /// Propagates [`FormatConvertError`] or returns [`FormatConvertError::OutputTooLarge`]
    /// if the converted payload exceeds [`MAX_CONVERTER_OUTPUT_BYTES`].
    pub fn convert(&self, path: &str, input: &[u8]) -> Result<Option<Vec<u8>>> {
        let Some(plugin) = self.find_for_path(path) else {
            return Ok(None);
        };
        let out = plugin.convert(path, input)?;
        if out.len() > MAX_CONVERTER_OUTPUT_BYTES {
            return Err(FormatConvertError::OutputTooLarge {
                limit: MAX_CONVERTER_OUTPUT_BYTES,
                actual: out.len(),
            });
        }
        Ok(Some(out))
    }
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

    struct UpperPlugin;

    impl FormatConverterPlugin for UpperPlugin {
        fn descriptor(&self) -> FormatDescriptor {
            FormatDescriptor::new("upper", "Uppercase Custom", FormatTransformKind::Custom)
                .with_extensions([" *.UP ", ".upper"])
                .with_grammar_preset("rust")
                .with_read_only(true)
                .with_priority(15)
        }

        fn convert(&self, _path: &str, input: &[u8]) -> Result<Vec<u8>> {
            Ok(String::from_utf8_lossy(input)
                .to_ascii_uppercase()
                .into_bytes())
        }
    }

    #[test]
    fn registers_and_converts_matching_extension_with_grammar_link() {
        let mut reg = FormatPluginRegistry::new();
        reg.register(Box::new(UpperPlugin))
            .expect("register upper plugin");
        assert_eq!(reg.len(), 1);

        let desc = reg
            .descriptor_for_path("/tmp/demo.up")
            .expect("match .up extension");
        assert_eq!(desc.grammar_preset.as_deref(), Some("rust"));
        assert!(desc.read_only);

        let converted = reg
            .convert("/tmp/demo.upper", b"hello world")
            .expect("convert ok")
            .expect("matched");
        assert_eq!(converted, b"HELLO WORLD");

        let untouched = reg.convert("/tmp/demo.txt", b"hello").expect("no match ok");
        assert!(untouched.is_none());
    }

    #[test]
    fn rejects_empty_descriptor_id() {
        struct EmptyId;
        impl FormatConverterPlugin for EmptyId {
            fn descriptor(&self) -> FormatDescriptor {
                FormatDescriptor::new("  ", "Invalid", FormatTransformKind::Custom)
            }
            fn convert(&self, _path: &str, input: &[u8]) -> Result<Vec<u8>> {
                Ok(input.to_vec())
            }
        }
        let mut reg = FormatPluginRegistry::new();
        assert!(reg.register(Box::new(EmptyId)).is_err());
    }
}
