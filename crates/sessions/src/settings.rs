use autocompare_diff::default_grammar_registry;
use autocompare_grammar_api::{
    CommentSyntax, GrammarDescriptor, GrammarPlugin, GrammarRegistry, StaticGrammarPlugin,
    StringSyntax, SyntaxFamily,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

use crate::error::SessionError;

/// The current schema version for AppSettings.
pub const CURRENT_SETTINGS_SCHEMA_VERSION: u32 = 1;

/// Syntax grammar preset defining comment syntax, keywords, file associations, and case sensitivity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrammarPreset {
    /// Name of the grammar preset (e.g. "rust", "python", "c_cpp", "html_xml", "sql", "default").
    pub name: String,
    /// File extensions associated with this grammar preset (without leading dot).
    #[serde(default)]
    pub extensions: Vec<String>,
    /// Single-line comment prefix (e.g. "//", "#", "--").
    #[serde(default)]
    pub line_comment_prefix: Option<String>,
    /// Multi-line block comment start delimiter (e.g. "/*", "<!--").
    #[serde(default)]
    pub block_comment_start: Option<String>,
    /// Multi-line block comment end delimiter (e.g. "*/", "-->").
    #[serde(default)]
    pub block_comment_end: Option<String>,
    /// Whether case differences are considered unimportant under this grammar.
    #[serde(default)]
    pub ignore_case: bool,
    /// Optional syntax keywords highlighted under this grammar preset.
    #[serde(default)]
    pub keywords: Vec<String>,
    /// Whether block comments nest (e.g. `/* /* ... */ */`).
    #[serde(default)]
    pub nested_blocks: bool,
}

impl GrammarPreset {
    /// Creates a new custom grammar preset with the given name.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            extensions: Vec::new(),
            line_comment_prefix: None,
            block_comment_start: None,
            block_comment_end: None,
            ignore_case: false,
            keywords: Vec::new(),
            nested_blocks: false,
        }
    }

    /// Builder method to associate file extensions.
    pub fn with_extensions(mut self, extensions: Vec<String>) -> Self {
        self.extensions = extensions;
        self
    }

    /// Builder method to set single-line comment prefix.
    pub fn with_line_comment(mut self, prefix: impl Into<String>) -> Self {
        self.line_comment_prefix = Some(prefix.into());
        self
    }

    /// Builder method to set multi-line block comment delimiters.
    pub fn with_block_comment(mut self, start: impl Into<String>, end: impl Into<String>) -> Self {
        self.block_comment_start = Some(start.into());
        self.block_comment_end = Some(end.into());
        self
    }

    /// Builder method to set case insensitivity.
    pub fn with_ignore_case(mut self, ignore: bool) -> Self {
        self.ignore_case = ignore;
        self
    }

    /// Builder method to set highlighted language keywords.
    pub fn with_keywords(mut self, keywords: Vec<String>) -> Self {
        self.keywords = keywords;
        self
    }

    /// Builder method to enable nested block comments.
    pub fn with_nested_blocks(mut self, nested: bool) -> Self {
        self.nested_blocks = nested;
        self
    }

    /// Default generic grammar preset with no special comment syntax.
    pub fn default_preset() -> Self {
        Self::new("default")
    }

    /// C/C++/Java/Rust/JavaScript/Go style comments (`//` and `/* ... */`).
    pub fn c_style(name: impl Into<String>, extensions: Vec<String>) -> Self {
        Self::new(name)
            .with_extensions(extensions)
            .with_line_comment("//")
            .with_block_comment("/*", "*/")
    }

    /// Python/Shell/Ruby/YAML style line comments (`#`).
    pub fn hash_style(name: impl Into<String>, extensions: Vec<String>) -> Self {
        Self::new(name)
            .with_extensions(extensions)
            .with_line_comment("#")
    }

    /// SQL style comments (`--` and `/* ... */`).
    pub fn sql_style(name: impl Into<String>, extensions: Vec<String>) -> Self {
        Self::new(name)
            .with_extensions(extensions)
            .with_line_comment("--")
            .with_block_comment("/*", "*/")
            .with_ignore_case(true)
    }

    /// HTML / XML style comments (`<!-- ... -->`).
    pub fn xml_style(name: impl Into<String>, extensions: Vec<String>) -> Self {
        Self::new(name)
            .with_extensions(extensions)
            .with_block_comment("<!--", "-->")
    }

    /// Checks whether this grammar preset handles the given file extension.
    pub fn matches_extension(&self, ext: &str) -> bool {
        let needle = ext.trim_start_matches('.').to_ascii_lowercase();
        self.extensions
            .iter()
            .any(|e| e.to_ascii_lowercase() == needle)
    }

    /// Checks whether this grammar preset handles the file at the given path.
    pub fn matches_path<P: AsRef<Path>>(&self, path: P) -> bool {
        path.as_ref()
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| self.matches_extension(ext))
    }

    /// Returns true if the given line (trimmed of leading whitespace) begins with a line comment prefix.
    pub fn is_comment_line(&self, line: &str) -> bool {
        if let Some(ref prefix) = self.line_comment_prefix {
            line.trim_start().starts_with(prefix)
        } else {
            false
        }
    }

    /// Strips any trailing line comment from a line of text, if this preset defines a line comment prefix.
    pub fn strip_line_comment<'a>(&self, line: &'a str) -> &'a str {
        if let Some(ref prefix) = self.line_comment_prefix {
            line.split(prefix.as_str()).next().unwrap_or(line)
        } else {
            line
        }
    }

    /// Converts a compile-time [`GrammarDescriptor`] into a serializable [`GrammarPreset`].
    #[must_use]
    pub fn from_descriptor(desc: &GrammarDescriptor) -> Self {
        let primary = desc.primary_comment();
        Self {
            name: desc.id.clone(),
            extensions: desc.extensions.clone(),
            line_comment_prefix: primary.and_then(|c| c.line_prefix.clone()),
            block_comment_start: primary.and_then(|c| c.block_start.clone()),
            block_comment_end: primary.and_then(|c| c.block_end.clone()),
            ignore_case: desc.ignore_case,
            keywords: desc.keywords.clone(),
            nested_blocks: primary.is_some_and(|c| c.nested_blocks),
        }
    }

    /// Converts this [`GrammarPreset`] into a [`GrammarDescriptor`] for [`GrammarRegistry`] registration.
    #[must_use]
    pub fn to_descriptor(&self) -> GrammarDescriptor {
        let mut comments = Vec::new();
        let has_line = self
            .line_comment_prefix
            .as_deref()
            .is_some_and(|s| !s.is_empty());
        let has_block = self
            .block_comment_start
            .as_deref()
            .is_some_and(|s| !s.is_empty())
            && self
                .block_comment_end
                .as_deref()
                .is_some_and(|s| !s.is_empty());
        if has_line || has_block {
            comments.push(CommentSyntax {
                line_prefix: self.line_comment_prefix.clone().filter(|s| !s.is_empty()),
                block_start: if has_block {
                    self.block_comment_start.clone()
                } else {
                    None
                },
                block_end: if has_block {
                    self.block_comment_end.clone()
                } else {
                    None
                },
                nested_blocks: self.nested_blocks
                    || matches!(self.name.as_str(), "rust" | "swift" | "kotlin"),
            });
        }
        let family = if self.name == "default" && self.extensions.is_empty() {
            SyntaxFamily::Plain
        } else {
            match self.name.as_str() {
                "json" => SyntaxFamily::Json,
                "yaml" => SyntaxFamily::Yaml,
                "html_xml" | "xml" | "html" => SyntaxFamily::Xml,
                "markdown" => SyntaxFamily::Markdown,
                "sql" => SyntaxFamily::Sql,
                "toml" => SyntaxFamily::Toml,
                "shell" => SyntaxFamily::Shell,
                "diff" => SyntaxFamily::Diff,
                _ => SyntaxFamily::Code,
            }
        };
        GrammarDescriptor::new(self.name.clone(), self.name.clone())
            .with_family(family)
            .with_extensions(self.extensions.iter().map(String::as_str))
            .with_comments(comments)
            .with_strings([StringSyntax::double_quoted(), StringSyntax::single_quoted()])
            .with_keywords(self.keywords.iter().map(String::as_str))
            .with_ignore_case(self.ignore_case)
            .with_priority(25)
    }

    /// Wraps this preset into a boxed [`GrammarPlugin`].
    #[must_use]
    pub fn into_plugin(&self) -> Box<dyn GrammarPlugin> {
        Box::new(StaticGrammarPlugin::new(self.to_descriptor()))
    }

    /// Standard suite of built-in grammar presets sourced from [`default_grammar_registry`].
    #[must_use]
    pub fn builtin_presets() -> Vec<Self> {
        default_grammar_registry()
            .descriptors()
            .iter()
            .map(Self::from_descriptor)
            .collect()
    }
}

/// Returns the default list of grammar presets.
pub fn default_grammar_presets() -> Vec<GrammarPreset> {
    GrammarPreset::builtin_presets()
}

/// Supported keymap preset names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KeymapPreset {
    /// Default standard keyboard shortcuts.
    Default,
    /// Modal Vim-style navigation and editing shortcuts.
    Vim,
    /// Visual Studio Code compatible shortcuts.
    Vscode,
    /// GNU Emacs compatible keybindings.
    Emacs,
}

impl KeymapPreset {
    /// Canonical identifier string for this preset.
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Vim => "vim",
            Self::Vscode => "vscode",
            Self::Emacs => "emacs",
        }
    }

    /// Parses a string slice into a known [`KeymapPreset`], handling common aliases.
    ///
    /// Case-insensitive. Recognized aliases include:
    /// - `"default"`, `"standard"`, `"mac"`, `"macos"` -> `Default`
    /// - `"vim"`, `"vi"` -> `Vim`
    /// - `"vscode"`, `"code"` -> `Vscode`
    /// - `"emacs"` -> `Emacs`
    pub fn from_preset_name(s: &str) -> Option<Self> {
        let trimmed = s.trim();
        if trimmed.eq_ignore_ascii_case("default")
            || trimmed.eq_ignore_ascii_case("standard")
            || trimmed.eq_ignore_ascii_case("mac")
            || trimmed.eq_ignore_ascii_case("macos")
        {
            Some(Self::Default)
        } else if trimmed.eq_ignore_ascii_case("vim") || trimmed.eq_ignore_ascii_case("vi") {
            Some(Self::Vim)
        } else if trimmed.eq_ignore_ascii_case("vscode") || trimmed.eq_ignore_ascii_case("code") {
            Some(Self::Vscode)
        } else if trimmed.eq_ignore_ascii_case("emacs") {
            Some(Self::Emacs)
        } else {
            None
        }
    }

    /// All available keymap presets in canonical order.
    pub const fn all() -> &'static [Self] {
        &[Self::Default, Self::Vim, Self::Vscode, Self::Emacs]
    }
}

/// Application configuration including theme, keybindings, and grammar presets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppSettings {
    /// Schema version for forward/backward compatibility.
    pub schema_version: u32,
    /// Color theme name (e.g. "dark", "light", "high_contrast").
    #[serde(default = "default_theme")]
    pub theme: String,
    /// Keymap preset name (e.g. "default", "vim", "vscode", "emacs").
    #[serde(default = "default_keymap")]
    pub keymap: String,
    /// Syntax highlighting / grammar preset name (e.g. "default", "standard", "extended").
    #[serde(
        default = "default_grammar_preset",
        alias = "grammar_preset",
        alias = "grammar"
    )]
    pub grammar_preset_name: String,
    /// Configured syntax grammar presets for Beyond Compare file format parity.
    #[serde(default = "default_grammar_presets")]
    pub grammar_presets: Vec<GrammarPreset>,
    /// Optional editor font family.
    #[serde(default)]
    pub font_family: Option<String>,
    /// Optional editor font size in points.
    #[serde(default)]
    pub font_size: Option<u32>,
    /// Optional tab indentation width.
    #[serde(default)]
    pub tab_size: Option<u32>,
    /// Whether auto-save is enabled.
    #[serde(default)]
    pub auto_save: bool,
    /// Whether line numbers are displayed.
    #[serde(default)]
    pub show_line_numbers: bool,
    /// Whether this settings document is locked against accidental modification or overwrite.
    #[serde(default)]
    pub locked: bool,
    /// Extra user-configured key-value preferences.
    #[serde(default)]
    pub extra: HashMap<String, String>,
}

fn default_theme() -> String {
    "dark".to_string()
}

fn default_keymap() -> String {
    "default".to_string()
}

fn default_grammar_preset() -> String {
    "default".to_string()
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            schema_version: CURRENT_SETTINGS_SCHEMA_VERSION,
            theme: default_theme(),
            keymap: default_keymap(),
            grammar_preset_name: default_grammar_preset(),
            grammar_presets: default_grammar_presets(),
            font_family: None,
            font_size: Some(13),
            tab_size: Some(4),
            auto_save: false,
            show_line_numbers: true,
            locked: false,
            extra: HashMap::new(),
        }
    }
}

impl AppSettings {
    /// Creates a new AppSettings instance with default values at the current schema version.
    pub fn new() -> Self {
        Self::default()
    }

    /// Builder method to customize theme, keymap, and grammar preset name.
    pub fn with_presets(
        theme: impl Into<String>,
        keymap: impl Into<String>,
        grammar_preset: impl Into<String>,
    ) -> Self {
        Self {
            schema_version: CURRENT_SETTINGS_SCHEMA_VERSION,
            theme: theme.into(),
            keymap: keymap.into(),
            grammar_preset_name: grammar_preset.into(),
            grammar_presets: default_grammar_presets(),
            ..Default::default()
        }
    }

    /// Look up a grammar preset by name.
    pub fn grammar_preset(&self, name: &str) -> Option<&GrammarPreset> {
        self.grammar_presets.iter().find(|p| p.name == name)
    }

    /// Look up a grammar preset matching a file extension (case-insensitive).
    pub fn find_preset_for_extension(&self, ext: &str) -> Option<&GrammarPreset> {
        self.grammar_presets
            .iter()
            .find(|p| p.matches_extension(ext))
    }

    /// Look up a grammar preset matching a file path.
    pub fn find_preset_for_path<P: AsRef<Path>>(&self, path: P) -> Option<&GrammarPreset> {
        self.grammar_presets.iter().find(|p| p.matches_path(&path))
    }

    /// Adds or updates a grammar preset.
    pub fn add_grammar_preset(&mut self, preset: GrammarPreset) {
        if let Some(pos) = self
            .grammar_presets
            .iter()
            .position(|p| p.name == preset.name)
        {
            if let Some(slot) = self.grammar_presets.get_mut(pos) {
                *slot = preset;
            }
        } else {
            self.grammar_presets.push(preset);
        }
    }

    /// Builder method to override the grammar presets list.
    pub fn with_grammar_presets(mut self, presets: Vec<GrammarPreset>) -> Self {
        self.grammar_presets = presets;
        self
    }

    /// Builds a [`GrammarRegistry`] combining [`default_grammar_registry`] with user-configured presets.
    #[must_use]
    pub fn grammar_registry(&self) -> GrammarRegistry {
        let mut reg = default_grammar_registry();
        for preset in &self.grammar_presets {
            if reg
                .descriptor_by_id(&preset.name)
                .is_some_and(|b| Self::from_descriptor_matches(b, preset))
            {
                continue;
            }
            let _ = reg.register(preset.into_plugin());
        }
        reg
    }

    fn from_descriptor_matches(desc: &GrammarDescriptor, preset: &GrammarPreset) -> bool {
        &GrammarPreset::from_descriptor(desc) == preset
    }

    /// Returns true if the settings document is locked.
    pub fn is_locked(&self) -> bool {
        self.locked
    }

    /// Sets whether the settings document is locked.
    pub fn set_locked(&mut self, locked: bool) {
        self.locked = locked;
    }

    /// Builder method to set whether the settings document is locked.
    pub fn with_locked(mut self, locked: bool) -> Self {
        self.locked = locked;
        self
    }

    /// Returns the resolved [`KeymapPreset`] enum, defaulting to [`KeymapPreset::Default`]
    /// if the configured keymap string is unrecognized.
    pub fn keymap_preset(&self) -> KeymapPreset {
        match KeymapPreset::from_preset_name(&self.keymap) {
            Some(preset) => preset,
            None => KeymapPreset::Default,
        }
    }

    /// Sets the keymap from a typed [`KeymapPreset`].
    pub fn set_keymap_preset(&mut self, preset: KeymapPreset) {
        self.keymap = preset.as_str().to_string();
    }

    /// Builder method to set the keymap from a typed [`KeymapPreset`].
    pub fn with_keymap_preset(mut self, preset: KeymapPreset) -> Self {
        self.set_keymap_preset(preset);
        self
    }

    /// Returns true if the configured theme indicates dark mode.
    pub fn is_dark_theme(&self) -> bool {
        let t = self.theme.trim().to_ascii_lowercase();
        t != "light" && !t.contains("light")
    }

    /// Returns true if the configured theme indicates light mode.
    pub fn is_light_theme(&self) -> bool {
        let t = self.theme.trim().to_ascii_lowercase();
        t == "light" || t.contains("light")
    }

    /// Serializes the settings to a compact JSON string.
    pub fn to_json(&self) -> Result<String, SessionError> {
        serde_json::to_string(self).map_err(SessionError::Json)
    }

    /// Serializes the settings to a pretty-printed JSON string.
    pub fn to_json_pretty(&self) -> Result<String, SessionError> {
        serde_json::to_string_pretty(self).map_err(SessionError::Json)
    }

    /// Deserializes and automatically migrates any supported JSON version to current.
    pub fn from_json(json_str: &str) -> Result<Self, SessionError> {
        migrate_settings(json_str)
    }

    /// Saves the settings document as pretty-printed JSON to the specified file path.
    ///
    /// If the settings document is locked (`self.locked == true`), returns an I/O
    /// PermissionDenied error. To bypass the lock check, use [`save_to_file_force`].
    pub fn save_to_file<P: AsRef<Path>>(&self, path: P) -> Result<(), SessionError> {
        if self.locked {
            return Err(SessionError::Io(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "Cannot overwrite locked app settings document; unlock or use save_to_file_force",
            )));
        }
        self.save_to_file_force(path)
    }

    /// Saves the settings document unconditionally, bypassing any lock check.
    /// The write is atomic (sibling `.tmp` file + rename): a crash can never
    /// leave a torn half-written document behind.
    pub fn save_to_file_force<P: AsRef<Path>>(&self, path: P) -> Result<(), SessionError> {
        let json = self.to_json_pretty()?;
        crate::atomic_write(path.as_ref(), json.as_bytes())
    }

    /// Loads settings from a file path, automatically migrating if needed.
    pub fn load_from_file<P: AsRef<Path>>(path: P) -> Result<Self, SessionError> {
        let content = std::fs::read_to_string(path).map_err(SessionError::Io)?;
        Self::from_json(&content)
    }

    /// Migrates an older JSON representation to the current schema version.
    pub fn migrate(old_json: &str) -> Result<Self, SessionError> {
        migrate_settings(old_json)
    }
}

/// Migrates an arbitrary JSON string into a current [`AppSettings`].
pub fn migrate_settings(old_json: &str) -> Result<AppSettings, SessionError> {
    if old_json.trim().is_empty() {
        return Err(SessionError::CorruptInput("Empty JSON input".to_string()));
    }

    let root: serde_json::Value = serde_json::from_str(old_json)?;

    match root {
        serde_json::Value::Object(ref map) => {
            let version_opt = map.get("schema_version");
            let version = match version_opt {
                None => 0,
                Some(serde_json::Value::Null) => 0,
                Some(serde_json::Value::Number(num)) => match num.as_u64() {
                    Some(v) => {
                        if v > u32::MAX as u64 {
                            return Err(SessionError::UnsupportedVersion {
                                found: u32::MAX,
                                max_supported: CURRENT_SETTINGS_SCHEMA_VERSION,
                            });
                        }
                        v as u32
                    }
                    None => {
                        return Err(SessionError::CorruptInput(
                            "schema_version must be an unsigned integer".to_string(),
                        ));
                    }
                },
                Some(_) => {
                    return Err(SessionError::CorruptInput(
                        "schema_version must be a numeric integer".to_string(),
                    ));
                }
            };

            if version > CURRENT_SETTINGS_SCHEMA_VERSION {
                return Err(SessionError::UnsupportedVersion {
                    found: version,
                    max_supported: CURRENT_SETTINGS_SCHEMA_VERSION,
                });
            }

            if version == CURRENT_SETTINGS_SCHEMA_VERSION {
                let settings: AppSettings = serde_json::from_value(root)?;
                Ok(settings)
            } else {
                // v0 migration
                let theme = map
                    .get("theme")
                    .or_else(|| map.get("color_theme"))
                    .or_else(|| map.get("appearance"))
                    .or_else(|| map.get("palette"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("dark")
                    .to_string();

                let keymap = map
                    .get("keymap")
                    .or_else(|| map.get("keys"))
                    .or_else(|| map.get("keybindings"))
                    .or_else(|| map.get("key_map"))
                    .or_else(|| map.get("shortcut_preset"))
                    .or_else(|| map.get("shortcuts"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("default")
                    .to_string();

                let grammar_preset_name = map
                    .get("grammar_preset_name")
                    .or_else(|| map.get("grammar_preset"))
                    .or_else(|| map.get("grammar"))
                    .or_else(|| map.get("syntax"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("default")
                    .to_string();

                let grammar_presets = if let Some(serde_json::Value::Array(arr)) =
                    map.get("grammar_presets").or_else(|| map.get("presets"))
                {
                    let mut presets = Vec::new();
                    for item in arr {
                        if let Ok(preset) = serde_json::from_value::<GrammarPreset>(item.clone()) {
                            presets.push(preset);
                        }
                    }
                    if presets.is_empty() {
                        default_grammar_presets()
                    } else {
                        presets
                    }
                } else {
                    default_grammar_presets()
                };

                let font_family = map
                    .get("font_family")
                    .or_else(|| map.get("font"))
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string);

                let font_size = map
                    .get("font_size")
                    .or_else(|| map.get("size"))
                    .and_then(|v| v.as_u64())
                    .map(|v| v as u32);

                let tab_size = map
                    .get("tab_size")
                    .or_else(|| map.get("tab_width"))
                    .or_else(|| map.get("indent_size"))
                    .and_then(|v| v.as_u64())
                    .map(|v| v as u32);

                let auto_save = map
                    .get("auto_save")
                    .or_else(|| map.get("autosave"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);

                let show_line_numbers = map
                    .get("show_line_numbers")
                    .or_else(|| map.get("line_numbers"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);

                let locked = map
                    .get("locked")
                    .or_else(|| map.get("is_locked"))
                    .or_else(|| map.get("read_only"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);

                let mut extra = HashMap::new();
                let raw_extra = map
                    .get("extra")
                    .or_else(|| map.get("custom"))
                    .or_else(|| map.get("preferences"));

                if let Some(serde_json::Value::Object(extra_map)) = raw_extra {
                    for (k, v) in extra_map {
                        if let Some(s) = v.as_str() {
                            extra.insert(k.clone(), s.to_string());
                        } else if let Some(n) = v.as_i64() {
                            extra.insert(k.clone(), n.to_string());
                        } else if let Some(b) = v.as_bool() {
                            extra.insert(k.clone(), b.to_string());
                        }
                    }
                }

                Ok(AppSettings {
                    schema_version: CURRENT_SETTINGS_SCHEMA_VERSION,
                    theme,
                    keymap,
                    grammar_preset_name,
                    grammar_presets,
                    font_family,
                    font_size,
                    tab_size,
                    auto_save,
                    show_line_numbers,
                    locked,
                    extra,
                })
            }
        }
        _ => Err(SessionError::CorruptInput(
            "Root JSON must be an object for AppSettings".to_string(),
        )),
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

    #[test]
    fn test_settings_builder_and_roundtrip_unit() {
        let s = AppSettings::with_presets("light", "default", "python").with_locked(true);
        assert_eq!(s.schema_version, CURRENT_SETTINGS_SCHEMA_VERSION);
        assert_eq!(s.theme, "light");
        assert_eq!(s.keymap, "default");
        assert_eq!(s.grammar_preset_name, "python");
        assert!(s.is_locked());
        assert!(!s.grammar_presets.is_empty());
        let json = s.to_json().expect("to_json");
        let parsed = AppSettings::from_json(&json).expect("from_json");
        assert_eq!(s, parsed);
        assert!(parsed.is_locked());
    }

    #[test]
    fn test_grammar_preset_extension_lookup() {
        let s = AppSettings::new();
        let rs_preset = s.find_preset_for_extension("rs").expect("find rs preset");
        assert_eq!(rs_preset.name, "rust");
        assert_eq!(rs_preset.line_comment_prefix.as_deref(), Some("//"));
        assert!(rs_preset.matches_path("src/lib.rs"));

        let py_preset = s.find_preset_for_extension(".py").expect("find py preset");
        assert_eq!(py_preset.name, "python");
        assert_eq!(py_preset.line_comment_prefix.as_deref(), Some("#"));
        assert!(py_preset.matches_path(Path::new("scripts/run.py")));

        assert!(s.find_preset_for_extension("unknown_xyz").is_none());
        assert!(s.find_preset_for_path("data.unknown_xyz").is_none());
    }

    #[test]
    fn test_grammar_preset_comment_helpers() {
        let rust_preset = GrammarPreset::c_style("rust", vec!["rs".to_string()]);
        assert!(rust_preset.is_comment_line("   // this is a rust comment"));
        assert!(!rust_preset.is_comment_line("let x = 42; // inline comment"));
        assert_eq!(
            rust_preset.strip_line_comment("let x = 42; // inline"),
            "let x = 42; "
        );
        assert_eq!(
            rust_preset.strip_line_comment("no comments here"),
            "no comments here"
        );
    }

    #[test]
    fn test_custom_grammar_preset() {
        let mut s = AppSettings::new();
        let custom = GrammarPreset::new("lua")
            .with_extensions(vec!["lua".to_string()])
            .with_line_comment("--")
            .with_block_comment("--[[", "]]");
        s.add_grammar_preset(custom);

        let lua_preset = s.find_preset_for_extension("lua").expect("find lua");
        assert_eq!(lua_preset.name, "lua");
        assert_eq!(lua_preset.line_comment_prefix.as_deref(), Some("--"));
        assert_eq!(lua_preset.block_comment_start.as_deref(), Some("--[["));
    }

    #[test]
    fn test_settings_v0_migration_unit() {
        let v0 = r#"{"theme": "dracula", "grammar": "markdown", "is_locked": true}"#;
        let s = migrate_settings(v0).expect("migrate");
        assert_eq!(s.schema_version, CURRENT_SETTINGS_SCHEMA_VERSION);
        assert_eq!(s.theme, "dracula");
        assert_eq!(s.grammar_preset_name, "markdown");
        assert!(s.is_locked());
        assert!(!s.grammar_presets.is_empty());
    }

    #[test]
    fn test_settings_future_version_unit() {
        let v9 = r#"{"schema_version": 9, "theme": "dracula"}"#;
        assert!(migrate_settings(v9).is_err());
    }

    #[test]
    fn test_settings_locked_guard() {
        let temp_dir = std::env::temp_dir();
        let file_path = temp_dir.join(format!("test_settings_locked_{}.json", std::process::id()));
        let mut settings = AppSettings::new();
        settings.set_locked(true);

        assert!(settings.save_to_file(&file_path).is_err());
        assert!(settings.save_to_file_force(&file_path).is_ok());

        let loaded = AppSettings::load_from_file(&file_path).expect("load locked settings");
        assert!(loaded.is_locked());
        let _ = std::fs::remove_file(file_path);
    }

    #[test]
    fn test_keymap_preset_parsing_and_resolution() {
        assert_eq!(
            KeymapPreset::from_preset_name("default"),
            Some(KeymapPreset::Default)
        );
        assert_eq!(
            KeymapPreset::from_preset_name("standard"),
            Some(KeymapPreset::Default)
        );
        assert_eq!(
            KeymapPreset::from_preset_name("mac"),
            Some(KeymapPreset::Default)
        );
        assert_eq!(
            KeymapPreset::from_preset_name("macos"),
            Some(KeymapPreset::Default)
        );
        assert_eq!(
            KeymapPreset::from_preset_name("vim"),
            Some(KeymapPreset::Vim)
        );
        assert_eq!(
            KeymapPreset::from_preset_name("vi"),
            Some(KeymapPreset::Vim)
        );
        assert_eq!(
            KeymapPreset::from_preset_name("VI"),
            Some(KeymapPreset::Vim)
        );
        assert_eq!(
            KeymapPreset::from_preset_name("vscode"),
            Some(KeymapPreset::Vscode)
        );
        assert_eq!(
            KeymapPreset::from_preset_name("code"),
            Some(KeymapPreset::Vscode)
        );
        assert_eq!(
            KeymapPreset::from_preset_name("emacs"),
            Some(KeymapPreset::Emacs)
        );
        assert_eq!(
            KeymapPreset::from_preset_name("EMACS"),
            Some(KeymapPreset::Emacs)
        );
        assert_eq!(KeymapPreset::from_preset_name("unknown_keymap"), None);

        let mut s = AppSettings::new();
        assert_eq!(s.keymap_preset(), KeymapPreset::Default);
        s.set_keymap_preset(KeymapPreset::Vim);
        assert_eq!(s.keymap, "vim");
        assert_eq!(s.keymap_preset(), KeymapPreset::Vim);

        let s2 = AppSettings::new().with_keymap_preset(KeymapPreset::Vscode);
        assert_eq!(s2.keymap, "vscode");
        assert_eq!(s2.keymap_preset(), KeymapPreset::Vscode);
    }

    #[test]
    fn test_keymap_preset_all_canonical_strings() {
        let all = KeymapPreset::all();
        assert_eq!(all.len(), 4);
        assert_eq!(KeymapPreset::Default.as_str(), "default");
        assert_eq!(KeymapPreset::Vim.as_str(), "vim");
        assert_eq!(KeymapPreset::Vscode.as_str(), "vscode");
        assert_eq!(KeymapPreset::Emacs.as_str(), "emacs");
        for preset in all {
            assert_eq!(
                KeymapPreset::from_preset_name(preset.as_str()),
                Some(*preset)
            );
        }
    }

    #[test]
    fn test_settings_theme_mode_helpers() {
        let dark_s = AppSettings::new();
        assert!(dark_s.is_dark_theme());
        assert!(!dark_s.is_light_theme());

        let light_s = AppSettings::with_presets("light", "default", "default");
        assert!(!light_s.is_dark_theme());
        assert!(light_s.is_light_theme());

        let sol_light = AppSettings::with_presets("solarized_light", "default", "default");
        assert!(!sol_light.is_dark_theme());
        assert!(sol_light.is_light_theme());
    }

    #[test]
    fn test_settings_schema_migration_keymap_aliases() {
        let json = r#"{
            "appearance": "light",
            "key_map": "vi",
            "shortcut_preset": "ignore_me_if_earlier",
            "syntax": "rust"
        }"#;
        let s = migrate_settings(json).expect("migrate keymap aliases");
        assert_eq!(s.schema_version, CURRENT_SETTINGS_SCHEMA_VERSION);
        assert_eq!(s.theme, "light");
        assert!(s.is_light_theme());
        assert_eq!(s.keymap, "vi");
        assert_eq!(s.keymap_preset(), KeymapPreset::Vim);
    }

    #[test]
    fn test_edge_keymap_settings_fixture_migration() {
        let fixture_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("crates dir")
            .parent()
            .expect("repo root")
            .join("checks/ux-keymap/round-1/fixtures/edge_keymap_settings.json");
        if fixture_path.exists() {
            let loaded = AppSettings::load_from_file(&fixture_path).expect("load edge fixture");
            assert_eq!(loaded.schema_version, CURRENT_SETTINGS_SCHEMA_VERSION);
            assert!(loaded.is_light_theme());
            assert_eq!(loaded.keymap_preset(), KeymapPreset::Vim);
            assert!(loaded.is_locked());
            assert_eq!(loaded.tab_size, Some(2));
            assert_eq!(
                loaded.extra.get("vim_esc_delay_ms").map(String::as_str),
                Some("25")
            );
        }
    }
}
