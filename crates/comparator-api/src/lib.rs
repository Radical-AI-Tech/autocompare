//! Compile-time comparator plugin socket for AutoCompare (`autocompare-comparator-api`).
//!
//! Mirrors the zero-dependency `*-api` architecture established by
//! `autocompare-store-api`:
//! - Defines [`ComparatorPlugin`], [`ComparatorDescriptor`], [`CompareRequest`],
//!   [`CompareSummary`], and [`ComparatorRegistry`] using only `std`.
//! - Concrete diff engines (`text`, `folder`, `table`, `hex`, `picture`, `audio`,
//!   or external domain comparators) implement [`ComparatorPlugin`] in separate
//!   crates without modifying core orchestration or host shells.
//! - Host entrypoints (`src-tauri`, `autocompare-server`, `autocompare-cli`)
//!   assemble a [`ComparatorRegistry`] at startup via `Box<dyn ComparatorPlugin>`.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

/// Capabilities advertised by a [`ComparatorPlugin`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ComparatorCapability {
    /// Compares a left and right input pair.
    TwoWay,
    /// Supports an optional common ancestor (`base_path`) for 3-way merge.
    ThreeWayMerge,
    /// Walks recursive directory/archive hierarchies rather than single blobs.
    DirectoryTree,
    /// Supports paged `(offset, limit)` row/byte window streaming.
    PagedRows,
    /// Supports mutating/editing sides in place.
    InlineEdit,
    /// Strictly read-only inspection (e.g. decoded audio/picture telemetry).
    ReadOnly,
}

impl ComparatorCapability {
    /// Canonical snake_case identifier shared over JSON IPC/RPC.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TwoWay => "two_way",
            Self::ThreeWayMerge => "three_way_merge",
            Self::DirectoryTree => "directory_tree",
            Self::PagedRows => "paged_rows",
            Self::InlineEdit => "inline_edit",
            Self::ReadOnly => "read_only",
        }
    }
}

/// Static metadata describing a registered [`ComparatorPlugin`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComparatorDescriptor {
    /// Unique lowercase plugin identifier (e.g. `"text"`, `"folder"`, `"table"`).
    pub id: String,
    /// Human-readable display title (e.g. `"Table Compare"`).
    pub title: String,
    /// Short one-line description of what this engine compares.
    pub subtitle: String,
    /// Lowercase file extensions with leading dot (e.g. `".csv"`, `".png"`).
    pub extensions: Vec<String>,
    /// Selection priority when multiple plugins match the same file extension.
    pub priority: i32,
    /// Declared engine capabilities.
    pub capabilities: Vec<ComparatorCapability>,
}

impl ComparatorDescriptor {
    /// Creates a new descriptor with default priority `10` and no extension claims.
    #[must_use]
    pub fn new(
        id: impl Into<String>,
        title: impl Into<String>,
        subtitle: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            subtitle: subtitle.into(),
            extensions: Vec::new(),
            priority: 10,
            capabilities: vec![ComparatorCapability::TwoWay],
        }
    }

    /// Builder setter for matched lowercase file extensions (with leading `.`).
    #[must_use]
    pub fn with_extensions<I, S>(mut self, extensions: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.extensions = extensions.into_iter().map(Into::into).collect();
        self
    }

    /// Builder setter for extension-matching priority.
    #[must_use]
    pub const fn with_priority(mut self, priority: i32) -> Self {
        self.priority = priority;
        self
    }

    /// Builder setter for advertised [`ComparatorCapability`] flags.
    #[must_use]
    pub fn with_capabilities<I>(mut self, capabilities: I) -> Self
    where
        I: IntoIterator<Item = ComparatorCapability>,
    {
        self.capabilities = capabilities.into_iter().collect();
        self
    }
}

/// Backend-agnostic comparison request passed to [`ComparatorPlugin::compare`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompareRequest {
    /// Left file, directory, or VFS URI path.
    pub left_path: String,
    /// Right file, directory, or VFS URI path.
    pub right_path: String,
    /// Optional ancestor path for 3-way merge comparators.
    pub base_path: Option<String>,
    /// Optional key-value tuning parameters (e.g. `"ignore_case" -> "true"`).
    pub options: BTreeMap<String, String>,
}

impl CompareRequest {
    /// Creates a two-way comparison request for `left_path` and `right_path`.
    #[must_use]
    pub fn two_way(left_path: impl Into<String>, right_path: impl Into<String>) -> Self {
        Self {
            left_path: left_path.into(),
            right_path: right_path.into(),
            base_path: None,
            options: BTreeMap::new(),
        }
    }

    /// Attaches a tuning option key-value pair.
    #[must_use]
    pub fn with_option(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.options.insert(key.into(), value.into());
        self
    }

    /// Parses a boolean option flag (`"true"`, `"1"`, `"yes"` -> `true`), returning `default` if unset.
    #[must_use]
    pub fn bool_option(&self, key: &str, default: bool) -> bool {
        match self.options.get(key).map(String::as_str) {
            Some("true" | "1" | "yes" | "on") => true,
            Some("false" | "0" | "no" | "off") => false,
            _ => default,
        }
    }
}

/// High-level outcome produced by a [`ComparatorPlugin`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompareVerdict {
    /// Both inputs are equivalent under the active comparison rules.
    Identical,
    /// Inputs differ without unresolvable merge conflicts.
    Different,
    /// Inputs have conflicting changes (e.g. 3-way merge conflict).
    Conflict,
    /// Inputs exist and were decoded, but cannot be meaningfully compared (e.g. sample-rate mismatch).
    Incomparable {
        /// Plain-English explanation of why comparison could not align the inputs.
        reason: String,
    },
}

impl CompareVerdict {
    /// Canonical lowercase label for JSON serialization.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Identical => "identical",
            Self::Different => "different",
            Self::Conflict => "conflict",
            Self::Incomparable { .. } => "incomparable",
        }
    }
}

/// Structured summary returned by [`ComparatorPlugin::compare`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompareSummary {
    /// Identifier of the [`ComparatorPlugin`] that executed the comparison.
    pub comparator_id: String,
    /// Overall comparison verdict.
    pub verdict: CompareVerdict,
    /// Count of logical units on the left side (lines, rows, bytes, entries, pixels, frames).
    pub left_count: u64,
    /// Count of logical units on the right side.
    pub right_count: u64,
    /// Count of differing hunks, rows, entries, pixels, or windows.
    pub diff_count: u64,
    /// Engine-specific diagnostic key-value pairs (e.g. `"truncated" -> "false"`).
    pub details: BTreeMap<String, String>,
}

/// Errors returned by [`ComparatorPlugin`] operations and [`ComparatorRegistry`] validation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComparatorError {
    /// Descriptor or request parameters failed validation.
    InvalidInput(String),
    /// A target path was not found.
    Missing(String),
    /// Underlying filesystem or stream I/O failed.
    Io(String),
    /// Input format or operation is unsupported by this comparator.
    Unsupported(String),
    /// Comparison was cancelled before completion.
    Cancelled,
    /// Comparator plugin ID was not found in the registry.
    UnknownComparator(String),
}

impl fmt::Display for ComparatorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput(msg) => write!(f, "invalid comparator input: {msg}"),
            Self::Missing(path) => write!(f, "path not found: {path}"),
            Self::Io(msg) => write!(f, "comparator I/O error: {msg}"),
            Self::Unsupported(msg) => write!(f, "unsupported comparison input: {msg}"),
            Self::Cancelled => write!(f, "comparison cancelled"),
            Self::UnknownComparator(id) => write!(f, "unknown comparator plugin: '{id}'"),
        }
    }
}

impl std::error::Error for ComparatorError {}

impl From<std::io::Error> for ComparatorError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err.to_string())
    }
}

/// Specialized result alias for [`ComparatorPlugin`] operations.
pub type Result<T> = std::result::Result<T, ComparatorError>;

/// Validates a [`ComparatorDescriptor`] prior to registration.
///
/// # Errors
///
/// Returns [`ComparatorError::InvalidInput`] if `id` or `title` is empty, if `id`
/// contains whitespace or NUL bytes, or if any extension lacks a leading `'.'`.
pub fn validate_descriptor(desc: &ComparatorDescriptor) -> Result<()> {
    let id = desc.id.trim();
    if id.is_empty() || id != desc.id || id.contains('\0') || id.chars().any(char::is_whitespace) {
        return Err(ComparatorError::InvalidInput(
            "comparator id must be non-empty and free of whitespace or NUL bytes".to_string(),
        ));
    }
    if desc.title.trim().is_empty() {
        return Err(ComparatorError::InvalidInput(
            "comparator title must not be empty".to_string(),
        ));
    }
    for ext in &desc.extensions {
        if !ext.starts_with('.') || ext.len() < 2 {
            return Err(ComparatorError::InvalidInput(format!(
                "extension '{ext}' on comparator '{}' must start with '.' and have >= 1 char",
                desc.id
            )));
        }
    }
    Ok(())
}

/// Compile-time plugin socket for AutoCompare diff engines.
///
/// Implementations are stateless or internally synchronized (`Send + Sync`) so
/// a single registered instance can serve concurrent CLI, Tauri IPC, and HTTP RPC requests.
pub trait ComparatorPlugin: Send + Sync {
    /// Returns static metadata, supported extensions, and priority for this comparator.
    fn descriptor(&self) -> ComparatorDescriptor;

    /// Executes a comparison over `req` and returns a normalized [`CompareSummary`].
    ///
    /// # Errors
    ///
    /// Returns [`ComparatorError`] if paths are missing, unreadable, or unsupported.
    fn compare(&self, req: &CompareRequest) -> Result<CompareSummary>;
}

impl<T: ComparatorPlugin + ?Sized> ComparatorPlugin for &T {
    fn descriptor(&self) -> ComparatorDescriptor {
        (**self).descriptor()
    }

    fn compare(&self, req: &CompareRequest) -> Result<CompareSummary> {
        (**self).compare(req)
    }
}

impl<T: ComparatorPlugin + ?Sized> ComparatorPlugin for Box<T> {
    fn descriptor(&self) -> ComparatorDescriptor {
        (**self).descriptor()
    }

    fn compare(&self, req: &CompareRequest) -> Result<CompareSummary> {
        (**self).compare(req)
    }
}

impl<T: ComparatorPlugin + ?Sized> ComparatorPlugin for Arc<T> {
    fn descriptor(&self) -> ComparatorDescriptor {
        (**self).descriptor()
    }

    fn compare(&self, req: &CompareRequest) -> Result<CompareSummary> {
        (**self).compare(req)
    }
}

#[derive(Clone)]
struct RegisteredEntry {
    descriptor: ComparatorDescriptor,
    plugin: Arc<dyn ComparatorPlugin>,
}

/// Cloneable, thread-safe registry of compile-time [`ComparatorPlugin`] trait objects.
#[derive(Clone, Default)]
pub struct ComparatorRegistry {
    entries: Vec<RegisteredEntry>,
}

impl fmt::Debug for ComparatorRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let ids: Vec<&str> = self
            .entries
            .iter()
            .map(|e| e.descriptor.id.as_str())
            .collect();
        f.debug_struct("ComparatorRegistry")
            .field("plugins", &ids)
            .finish()
    }
}

impl ComparatorRegistry {
    /// Creates an empty comparator registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers or replaces a [`ComparatorPlugin`] after validating its descriptor.
    ///
    /// # Errors
    ///
    /// Returns [`ComparatorError::InvalidInput`] if the plugin's descriptor is malformed.
    pub fn register(&mut self, plugin: Box<dyn ComparatorPlugin>) -> Result<()> {
        let descriptor = plugin.descriptor();
        validate_descriptor(&descriptor)?;
        let arc_plugin: Arc<dyn ComparatorPlugin> = Arc::from(plugin);
        if let Some(existing) = self
            .entries
            .iter_mut()
            .find(|e| e.descriptor.id.eq_ignore_ascii_case(&descriptor.id))
        {
            existing.descriptor = descriptor;
            existing.plugin = arc_plugin;
        } else {
            self.entries.push(RegisteredEntry {
                descriptor,
                plugin: arc_plugin,
            });
        }
        Ok(())
    }

    /// Builder helper to register a plugin inline.
    ///
    /// # Errors
    ///
    /// Propagates validation errors from [`ComparatorRegistry::register`].
    pub fn with_plugin(mut self, plugin: Box<dyn ComparatorPlugin>) -> Result<Self> {
        self.register(plugin)?;
        Ok(self)
    }

    /// Number of registered comparator plugins.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when no comparator plugins have been registered.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Lists descriptors of all registered plugins in registration order.
    #[must_use]
    pub fn descriptors(&self) -> Vec<ComparatorDescriptor> {
        self.entries.iter().map(|e| e.descriptor.clone()).collect()
    }

    /// Looks up a plugin by `id` (case-insensitive).
    #[must_use]
    pub fn get(&self, id: &str) -> Option<&dyn ComparatorPlugin> {
        self.entries
            .iter()
            .find(|e| e.descriptor.id.eq_ignore_ascii_case(id))
            .map(|e| e.plugin.as_ref())
    }

    /// Resolves `raw_kind` case-insensitively to a canonical registered ID, falling back to `"text"`.
    #[must_use]
    pub fn resolve_id(&self, raw_kind: &str) -> String {
        let trimmed = raw_kind.trim();
        if trimmed.is_empty() {
            return "text".to_string();
        }
        self.entries
            .iter()
            .find(|e| e.descriptor.id.eq_ignore_ascii_case(trimmed))
            .map(|e| e.descriptor.id.clone())
            .unwrap_or_else(|| "text".to_string())
    }

    /// Infers the best registered comparator ID for one or more file/folder paths.
    ///
    /// Matches extensions case-insensitively, picking the plugin with the highest
    /// `priority`. Paths ending in `/` or `\` or lacking a `.` in their basename
    /// fall back to `"folder"`, and all other paths fall back to `"text"`.
    #[must_use]
    pub fn infer_for_paths<S: AsRef<str>>(&self, paths: &[S]) -> String {
        let Some(first_raw) = paths.first().map(AsRef::as_ref) else {
            return "text".to_string();
        };
        let first = first_raw.trim().to_ascii_lowercase();
        if first.is_empty() {
            return "text".to_string();
        }

        let mut best: Option<&ComparatorDescriptor> = None;
        for entry in &self.entries {
            if entry.descriptor.extensions.is_empty() {
                continue;
            }
            let matched = entry
                .descriptor
                .extensions
                .iter()
                .any(|ext| first.ends_with(&ext.to_ascii_lowercase()));
            if matched && best.is_none_or(|b| entry.descriptor.priority > b.priority) {
                best = Some(&entry.descriptor);
            }
        }
        if let Some(winner) = best {
            return winner.id.clone();
        }

        let base = first.rsplit(['/', '\\']).next().unwrap_or("");
        if first.ends_with('/')
            || first.ends_with('\\')
            || (!base.is_empty() && !base.contains('.'))
        {
            return "folder".to_string();
        }
        "text".to_string()
    }

    /// Dispatches `req` to the comparator identified by `id` (case-insensitive).
    ///
    /// # Errors
    ///
    /// Returns [`ComparatorError::UnknownComparator`] if `id` is not registered,
    /// or propagates the comparator's own error.
    pub fn compare_by_id(&self, id: &str, req: &CompareRequest) -> Result<CompareSummary> {
        let plugin = self
            .get(id)
            .ok_or_else(|| ComparatorError::UnknownComparator(id.to_string()))?;
        plugin.compare(req)
    }

    /// Infers the best comparator from `req.left_path` / `req.right_path` and executes `compare`.
    ///
    /// # Errors
    ///
    /// Returns [`ComparatorError`] if the inferred comparator is absent or comparison fails.
    pub fn compare_auto(&self, req: &CompareRequest) -> Result<CompareSummary> {
        let inferred = if !req.left_path.trim().is_empty() {
            self.infer_for_paths(&[req.left_path.as_str()])
        } else {
            self.infer_for_paths(&[req.right_path.as_str()])
        };
        self.compare_by_id(&inferred, req)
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

    struct DummyPlugin {
        desc: ComparatorDescriptor,
    }

    impl ComparatorPlugin for DummyPlugin {
        fn descriptor(&self) -> ComparatorDescriptor {
            self.desc.clone()
        }

        fn compare(&self, req: &CompareRequest) -> Result<CompareSummary> {
            let verdict = if req.left_path == req.right_path {
                CompareVerdict::Identical
            } else {
                CompareVerdict::Different
            };
            Ok(CompareSummary {
                comparator_id: self.desc.id.clone(),
                verdict,
                left_count: 1,
                right_count: 1,
                diff_count: u64::from(req.left_path != req.right_path),
                details: BTreeMap::new(),
            })
        }
    }

    #[test]
    fn registers_resolves_by_priority_and_dispatches() {
        let mut reg = ComparatorRegistry::new();
        reg.register(Box::new(DummyPlugin {
            desc: ComparatorDescriptor::new("text", "Text Compare", "Line diff")
                .with_extensions([".txt", ".json"])
                .with_priority(10),
        }))
        .expect("register text");
        reg.register(Box::new(DummyPlugin {
            desc: ComparatorDescriptor::new("structured", "Structured Diff", "AST diff")
                .with_extensions([".json", ".yaml"])
                .with_priority(50),
        }))
        .expect("register structured");

        assert_eq!(reg.len(), 2);
        assert_eq!(reg.resolve_id("STRUCTURED"), "structured");
        assert_eq!(reg.resolve_id("unknown"), "text");
        assert_eq!(reg.infer_for_paths(&["/tmp/config.JSON"]), "structured");
        assert_eq!(reg.infer_for_paths(&["/tmp/notes.txt"]), "text");
        assert_eq!(reg.infer_for_paths(&["/tmp/dir_a/"]), "folder");

        let summary = reg
            .compare_auto(&CompareRequest::two_way("/tmp/a.json", "/tmp/b.json"))
            .expect("compare_auto");
        assert_eq!(summary.comparator_id, "structured");
        assert_eq!(summary.verdict, CompareVerdict::Different);
        assert_eq!(summary.diff_count, 1);
    }

    #[test]
    fn rejects_invalid_descriptors() {
        let mut reg = ComparatorRegistry::new();
        let bad_id = DummyPlugin {
            desc: ComparatorDescriptor::new("bad id", "Bad", "Space in id"),
        };
        assert!(matches!(
            reg.register(Box::new(bad_id)),
            Err(ComparatorError::InvalidInput(_))
        ));

        let bad_ext = DummyPlugin {
            desc: ComparatorDescriptor::new("csv", "CSV", "Missing dot").with_extensions(["csv"]),
        };
        assert!(matches!(
            reg.register(Box::new(bad_ext)),
            Err(ComparatorError::InvalidInput(_))
        ));
    }
}
