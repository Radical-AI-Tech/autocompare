//! Compile-time grammar and syntax preset plugin socket (`autocompare-grammar-api`).
//!
//! Completes the zero-dependency `*-api` plugin socket triad alongside
//! `autocompare-store-api` and `autocompare-comparator-api`:
//! - Defines [`GrammarPlugin`], [`GrammarDescriptor`], [`CommentSyntax`],
//!   [`StringSyntax`], [`SyntaxFamily`], [`GrammarSpan`], and [`GrammarRegistry`]
//!   using only `std`.
//! - Concrete language presets (`rust`, `python`, `c_cpp`, `sql`, `html_xml`, `yaml`,
//!   `toml`, `json`, `markdown`, or external Tree-sitter / domain DSL plugins)
//!   implement [`GrammarPlugin`] without modifying diff engines or host shells.

#![forbid(unsafe_code)]

use std::fmt;
use std::sync::Arc;

/// High-level syntax family used to group grammars and drive UI syntax highlighting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum SyntaxFamily {
    /// Unstructured plain text with no syntax tokens.
    #[default]
    Plain,
    /// General programming language source code (`rs`, `ts`, `py`, `c`, `go`, `java`, etc.).
    Code,
    /// JSON / JSONC documents.
    Json,
    /// YAML documents.
    Yaml,
    /// XML, HTML, XHTML, or SVG markup.
    Xml,
    /// Markdown prose documents.
    Markdown,
    /// Delimited CSV / TSV text.
    Csv,
    /// SQL scripts and DDL/DML queries.
    Sql,
    /// TOML / INI configuration files.
    Toml,
    /// POSIX / Bash / Zsh / Fish shell scripts.
    Shell,
    /// Unified diff and patch files.
    Diff,
}

impl SyntaxFamily {
    /// Canonical lowercase identifier serialized across IPC/RPC.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Plain => "plain",
            Self::Code => "code",
            Self::Json => "json",
            Self::Yaml => "yaml",
            Self::Xml => "xml",
            Self::Markdown => "markdown",
            Self::Csv => "csv",
            Self::Sql => "sql",
            Self::Toml => "toml",
            Self::Shell => "shell",
            Self::Diff => "diff",
        }
    }

    /// Maps this family onto the 7 UI highlight modes (`SyntaxLang` in `syntaxHighlight.ts`).
    #[must_use]
    pub const fn ui_highlight_lang(self) -> &'static str {
        match self {
            Self::Plain | Self::Diff => "plain",
            Self::Json => "json",
            Self::Yaml => "yaml",
            Self::Xml => "xml",
            Self::Markdown => "markdown",
            Self::Csv => "csv",
            Self::Code | Self::Sql | Self::Toml | Self::Shell => "code",
        }
    }

    /// Parses a family identifier case-insensitively, defaulting to [`SyntaxFamily::Plain`].
    #[must_use]
    pub fn from_label(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "code" | "source" | "source code" => Self::Code,
            "json" => Self::Json,
            "yaml" | "yml" => Self::Yaml,
            "xml" | "html" | "xml / html" => Self::Xml,
            "markdown" | "md" => Self::Markdown,
            "csv" | "tsv" | "csv / tsv" => Self::Csv,
            "sql" => Self::Sql,
            "toml" | "ini" => Self::Toml,
            "shell" | "sh" | "bash" => Self::Shell,
            "diff" | "patch" => Self::Diff,
            _ => Self::Plain,
        }
    }
}

/// Comment delimiter rule advertised by a [`GrammarPlugin`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentSyntax {
    /// Single-line comment prefix (e.g. `"//"`, `"#"`, `"--"`).
    pub line_prefix: Option<String>,
    /// Multi-line block comment opening delimiter (e.g. `"/*"`, `"<!--"`, `"--[["`).
    pub block_start: Option<String>,
    /// Multi-line block comment closing delimiter (e.g. `"*/"`, `"-->"`, `"]]"`).
    pub block_end: Option<String>,
    /// Whether block comments nest recursively (e.g. `true` in Rust and Swift).
    pub nested_blocks: bool,
}

impl CommentSyntax {
    /// C-family comments (`//` and non-nested `/* ... */`).
    #[must_use]
    pub fn c_style() -> Self {
        Self {
            line_prefix: Some("//".to_string()),
            block_start: Some("/*".to_string()),
            block_end: Some("*/".to_string()),
            nested_blocks: false,
        }
    }

    /// Rust / Swift comments (`//` and nested `/* ... */`).
    #[must_use]
    pub fn nested_c_style() -> Self {
        Self {
            line_prefix: Some("//".to_string()),
            block_start: Some("/*".to_string()),
            block_end: Some("*/".to_string()),
            nested_blocks: true,
        }
    }

    /// Hash line comments (`#`).
    #[must_use]
    pub fn hash_line() -> Self {
        Self {
            line_prefix: Some("#".to_string()),
            block_start: None,
            block_end: None,
            nested_blocks: false,
        }
    }

    /// SQL comments (`--` and `/* ... */`).
    #[must_use]
    pub fn sql_style() -> Self {
        Self {
            line_prefix: Some("--".to_string()),
            block_start: Some("/*".to_string()),
            block_end: Some("*/".to_string()),
            nested_blocks: false,
        }
    }

    /// XML / HTML block comments (`<!-- ... -->`).
    #[must_use]
    pub fn xml_style() -> Self {
        Self {
            line_prefix: None,
            block_start: Some("<!--".to_string()),
            block_end: Some("-->".to_string()),
            nested_blocks: false,
        }
    }
}

/// String literal delimiter rule advertised by a [`GrammarPlugin`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StringSyntax {
    /// Opening delimiter (e.g. `"\""`, `"'"`, `"\"\"\""`, `"`"`).
    pub start: String,
    /// Closing delimiter.
    pub end: String,
    /// Optional escape character (typically `Some('\\')`).
    pub escape: Option<char>,
    /// Whether literals may span multiple lines.
    pub multiline: bool,
}

impl StringSyntax {
    /// Standard single-line double-quoted string (`"..."` with `\` escape).
    #[must_use]
    pub fn double_quoted() -> Self {
        Self {
            start: "\"".to_string(),
            end: "\"".to_string(),
            escape: Some('\\'),
            multiline: false,
        }
    }

    /// Standard single-line single-quoted string (`'...'` with `\` escape).
    #[must_use]
    pub fn single_quoted() -> Self {
        Self {
            start: "'".to_string(),
            end: "'".to_string(),
            escape: Some('\\'),
            multiline: false,
        }
    }

    /// Backtick template/raw literal (`` `...` ``, multiline).
    #[must_use]
    pub fn backtick_multiline() -> Self {
        Self {
            start: "`".to_string(),
            end: "`".to_string(),
            escape: Some('\\'),
            multiline: true,
        }
    }

    /// Triple double-quoted multiline string (`"""..."""`).
    #[must_use]
    pub fn triple_double_quoted() -> Self {
        Self {
            start: "\"\"\"".to_string(),
            end: "\"\"\"".to_string(),
            escape: Some('\\'),
            multiline: true,
        }
    }
}

/// Normalize a file extension into lowercase without a leading dot (e.g. `".RS"` -> `"rs"`).
#[must_use]
pub fn normalize_extension(ext: &str) -> String {
    ext.trim().trim_start_matches('.').to_ascii_lowercase()
}

/// Static metadata describing a registered [`GrammarPlugin`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrammarDescriptor {
    /// Canonical lowercase preset identifier (e.g. `"rust"`, `"python"`, `"c_cpp"`).
    pub id: String,
    /// Human-readable display title (e.g. `"Rust"`, `"Python"`, `"C / C++"`).
    pub title: String,
    /// Associated lowercase file extensions without leading dot (e.g. `["rs"]`).
    pub extensions: Vec<String>,
    /// Syntax family used for editor highlighting and category grouping.
    pub syntax_family: SyntaxFamily,
    /// Comment delimiter rules (first entry is primary for single-preset serialization).
    pub comments: Vec<CommentSyntax>,
    /// String literal delimiter rules.
    pub strings: Vec<StringSyntax>,
    /// Reserved language keywords for syntax highlighting.
    pub keywords: Vec<String>,
    /// Whether identifier casing is unimportant by default (e.g. `true` for SQL).
    pub ignore_case: bool,
    /// Selection priority when multiple grammar plugins claim the same extension.
    pub priority: i32,
}

impl GrammarDescriptor {
    /// Creates a new grammar descriptor with default priority `10` and `SyntaxFamily::Plain`.
    #[must_use]
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            extensions: Vec::new(),
            syntax_family: SyntaxFamily::Plain,
            comments: Vec::new(),
            strings: Vec::new(),
            keywords: Vec::new(),
            ignore_case: false,
            priority: 10,
        }
    }

    /// Builder setter normalizing file extensions (with or without leading `.`).
    #[must_use]
    pub fn with_extensions<I, S>(mut self, extensions: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        self.extensions = extensions
            .into_iter()
            .map(|s| normalize_extension(s.as_ref()))
            .filter(|s| !s.is_empty())
            .collect();
        self
    }

    /// Builder setter for [`SyntaxFamily`].
    #[must_use]
    pub const fn with_family(mut self, family: SyntaxFamily) -> Self {
        self.syntax_family = family;
        self
    }

    /// Builder setter replacing comment syntax rules.
    #[must_use]
    pub fn with_comments<I>(mut self, comments: I) -> Self
    where
        I: IntoIterator<Item = CommentSyntax>,
    {
        self.comments = comments.into_iter().collect();
        self
    }

    /// Builder setter replacing string syntax rules.
    #[must_use]
    pub fn with_strings<I>(mut self, strings: I) -> Self
    where
        I: IntoIterator<Item = StringSyntax>,
    {
        self.strings = strings.into_iter().collect();
        self
    }

    /// Builder setter replacing reserved language keywords.
    #[must_use]
    pub fn with_keywords<I, S>(mut self, keywords: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.keywords = keywords.into_iter().map(Into::into).collect();
        self
    }

    /// Builder setter for default case-insensitivity.
    #[must_use]
    pub const fn with_ignore_case(mut self, ignore_case: bool) -> Self {
        self.ignore_case = ignore_case;
        self
    }

    /// Builder setter for extension-matching priority.
    #[must_use]
    pub const fn with_priority(mut self, priority: i32) -> Self {
        self.priority = priority;
        self
    }

    /// Primary [`CommentSyntax`] rule if any is configured.
    #[must_use]
    pub fn primary_comment(&self) -> Option<&CommentSyntax> {
        self.comments.first()
    }

    /// Returns `true` if this grammar claims `ext` (case-insensitive, with or without leading `.`).
    #[must_use]
    pub fn matches_extension(&self, ext: &str) -> bool {
        let needle = normalize_extension(ext);
        !needle.is_empty() && self.extensions.iter().any(|e| e == &needle)
    }
}

/// Token classification emitted by [`GrammarPlugin::highlight_line`].
///
/// Wire names match frontend `SyntaxTokenType` (`syntaxHighlight.ts`) 1-to-1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GrammarTokenKind {
    Plain,
    Keyword,
    StringLiteral,
    Comment,
    Number,
    Key,
    Tag,
}

impl GrammarTokenKind {
    /// Canonical lowercase label matching frontend `SyntaxTokenType`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Plain => "plain",
            Self::Keyword => "keyword",
            Self::StringLiteral => "string",
            Self::Comment => "comment",
            Self::Number => "number",
            Self::Key => "key",
            Self::Tag => "tag",
        }
    }
}

/// Half-open character range `[start, end)` tagged with [`GrammarTokenKind`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GrammarSpan {
    pub start: usize,
    pub end: usize,
    pub kind: GrammarTokenKind,
}

/// Errors returned by [`GrammarRegistry`] registration and lookup operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GrammarError {
    /// Descriptor failed structural validation.
    InvalidDescriptor(String),
    /// Requested grammar ID does not exist in the registry.
    UnknownGrammar(String),
}

impl fmt::Display for GrammarError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidDescriptor(msg) => write!(f, "invalid grammar descriptor: {msg}"),
            Self::UnknownGrammar(id) => write!(f, "unknown grammar plugin: '{id}'"),
        }
    }
}

impl std::error::Error for GrammarError {}

/// Specialized result alias for [`GrammarPlugin`] and [`GrammarRegistry`] operations.
pub type Result<T> = std::result::Result<T, GrammarError>;

/// Validates a [`GrammarDescriptor`] prior to registration.
///
/// # Errors
///
/// Returns [`GrammarError::InvalidDescriptor`] if `id` or `title` is empty, if `id`
/// contains whitespace or NUL bytes, or if a block comment rule has mismatched delimiters.
pub fn validate_grammar_descriptor(desc: &GrammarDescriptor) -> Result<()> {
    let id = desc.id.trim();
    if id.is_empty() || id != desc.id || id.contains('\0') || id.chars().any(char::is_whitespace) {
        return Err(GrammarError::InvalidDescriptor(
            "grammar id must be non-empty and free of whitespace or NUL bytes".to_string(),
        ));
    }
    if desc.title.trim().is_empty() {
        return Err(GrammarError::InvalidDescriptor(
            "grammar title must not be empty".to_string(),
        ));
    }
    for ext in &desc.extensions {
        if ext.is_empty() || ext.starts_with('.') || ext.contains('\0') {
            return Err(GrammarError::InvalidDescriptor(format!(
                "extension '{ext}' on grammar '{}' must be normalized without leading '.'",
                desc.id
            )));
        }
    }
    for c in &desc.comments {
        if let Some(ref prefix) = c.line_prefix
            && prefix.is_empty()
        {
            return Err(GrammarError::InvalidDescriptor(format!(
                "grammar '{}' must not define an empty line_prefix comment delimiter",
                desc.id
            )));
        }
        if c.block_start.is_some() != c.block_end.is_some() {
            return Err(GrammarError::InvalidDescriptor(format!(
                "grammar '{}' must specify both block_start and block_end or neither",
                desc.id
            )));
        }
        if c.block_start.as_deref().is_some_and(str::is_empty)
            || c.block_end.as_deref().is_some_and(str::is_empty)
        {
            return Err(GrammarError::InvalidDescriptor(format!(
                "grammar '{}' must not define empty block comment delimiters",
                desc.id
            )));
        }
    }
    for s in &desc.strings {
        if s.start.is_empty() || s.end.is_empty() {
            return Err(GrammarError::InvalidDescriptor(format!(
                "grammar '{}' must not define empty string literal delimiters",
                desc.id
            )));
        }
    }
    Ok(())
}

/// Strips single-line and inline block comments from `line` while preserving delimiters inside strings.
#[must_use]
pub fn default_strip_line_comments(desc: &GrammarDescriptor, line: &str) -> String {
    if desc.comments.is_empty() || line.is_empty() {
        return line.to_string();
    }
    let mut out = String::with_capacity(line.len());
    let mut idx = 0usize;
    while idx < line.len() {
        let rest = line.get(idx..).unwrap_or("");
        if rest.is_empty() {
            break;
        }

        // Preserve string literals so `//` or `#` inside quotes is never stripped
        if let Some(srule) = desc
            .strings
            .iter()
            .find(|s| !s.start.is_empty() && rest.starts_with(&s.start))
        {
            let after_open = srule.start.len();
            let inside = rest.get(after_open..).unwrap_or("");
            let mut bpos = 0usize;
            let mut escaped = false;
            let mut closed_end: Option<usize> = None;
            while bpos < inside.len() {
                let tail = inside.get(bpos..).unwrap_or("");
                if let Some(esc) = srule.escape
                    && tail.starts_with(esc)
                {
                    escaped = !escaped;
                    bpos = bpos.saturating_add(esc.len_utf8());
                    continue;
                }
                if !escaped && !srule.end.is_empty() && tail.starts_with(&srule.end) {
                    closed_end = Some(
                        after_open
                            .saturating_add(bpos)
                            .saturating_add(srule.end.len()),
                    );
                    break;
                }
                escaped = false;
                let step = tail.chars().next().map_or(1, char::len_utf8);
                bpos = bpos.saturating_add(step);
            }
            if let Some(span_bytes) = closed_end {
                out.push_str(rest.get(..span_bytes).unwrap_or(""));
                idx = idx.saturating_add(span_bytes);
                continue;
            }
            out.push_str(rest);
            break;
        }

        // Check line comments
        if desc.comments.iter().any(|c| {
            c.line_prefix
                .as_deref()
                .is_some_and(|p| !p.is_empty() && rest.starts_with(p))
        }) {
            break;
        }

        // Check inline block comments
        if let Some(crule) = desc.comments.iter().find(|c| {
            c.block_start
                .as_deref()
                .is_some_and(|bs| !bs.is_empty() && rest.starts_with(bs))
        }) {
            let bstart = crule.block_start.as_deref().unwrap_or("");
            let bend = crule.block_end.as_deref().unwrap_or("");
            let after = rest.get(bstart.len()..).unwrap_or("");
            if !bend.is_empty()
                && let Some(end_rel) = after.find(bend)
            {
                let consumed = bstart
                    .len()
                    .saturating_add(end_rel)
                    .saturating_add(bend.len());
                if !out.is_empty() && !out.ends_with(' ') {
                    out.push(' ');
                }
                idx = idx.saturating_add(consumed);
                continue;
            }
            break;
        }

        let ch = rest.chars().next().unwrap_or(' ');
        out.push(ch);
        idx = idx.saturating_add(ch.len_utf8());
    }
    out
}

/// Default single-line highlighter classifying comments, strings, numbers, and keywords.
#[must_use]
pub fn default_highlight_line(desc: &GrammarDescriptor, line: &str) -> Vec<GrammarSpan> {
    const MAX_HIGHLIGHT_CHARS: usize = 2000;
    if line.is_empty() {
        return Vec::new();
    }
    let total_chars = line.chars().count();
    if desc.syntax_family == SyntaxFamily::Plain || total_chars > MAX_HIGHLIGHT_CHARS {
        return vec![GrammarSpan {
            start: 0,
            end: total_chars,
            kind: GrammarTokenKind::Plain,
        }];
    }

    let chars: Vec<(usize, char)> = line.char_indices().collect();
    let mut spans: Vec<GrammarSpan> = Vec::new();
    let mut plain_start: Option<usize> = None;
    let mut i = 0usize;

    let flush_plain =
        |spans: &mut Vec<GrammarSpan>, plain_start: &mut Option<usize>, end: usize| {
            if let Some(s) = plain_start.take()
                && end > s
            {
                spans.push(GrammarSpan {
                    start: s,
                    end,
                    kind: GrammarTokenKind::Plain,
                });
            }
        };

    while i < chars.len() {
        let (boff, ch) = chars.get(i).copied().unwrap_or((0, ' '));
        let rest = line.get(boff..).unwrap_or("");

        // 1. Line comment -> remainder of line is Comment
        if desc.comments.iter().any(|c| {
            c.line_prefix
                .as_deref()
                .is_some_and(|p| !p.is_empty() && rest.starts_with(p))
        }) {
            flush_plain(&mut spans, &mut plain_start, i);
            spans.push(GrammarSpan {
                start: i,
                end: chars.len(),
                kind: GrammarTokenKind::Comment,
            });
            return spans;
        }

        // 2. Inline block comment
        if let Some(crule) = desc.comments.iter().find(|c| {
            c.block_start
                .as_deref()
                .is_some_and(|bs| !bs.is_empty() && rest.starts_with(bs))
        }) {
            flush_plain(&mut spans, &mut plain_start, i);
            let bstart = crule.block_start.as_deref().unwrap_or("");
            let bend = crule.block_end.as_deref().unwrap_or("");
            let after = rest.get(bstart.len()..).unwrap_or("");
            if !bend.is_empty()
                && let Some(end_rel) = after.find(bend)
            {
                let target_byte = boff
                    .saturating_add(bstart.len())
                    .saturating_add(end_rel)
                    .saturating_add(bend.len());
                let start_char = i;
                while i < chars.len() && chars.get(i).is_some_and(|&(b, _)| b < target_byte) {
                    i = i.saturating_add(1);
                }
                spans.push(GrammarSpan {
                    start: start_char,
                    end: i,
                    kind: GrammarTokenKind::Comment,
                });
                continue;
            }
            spans.push(GrammarSpan {
                start: i,
                end: chars.len(),
                kind: GrammarTokenKind::Comment,
            });
            return spans;
        }

        // 3. String literal (JSON keys before `:` are tagged `Key`)
        if let Some(srule) = desc
            .strings
            .iter()
            .find(|s| !s.start.is_empty() && rest.starts_with(&s.start))
        {
            flush_plain(&mut spans, &mut plain_start, i);
            let after_open = srule.start.len();
            let inside = rest.get(after_open..).unwrap_or("");
            let mut bpos = 0usize;
            let mut escaped = false;
            let mut closed_end: Option<usize> = None;
            while bpos < inside.len() {
                let tail = inside.get(bpos..).unwrap_or("");
                if let Some(esc) = srule.escape
                    && tail.starts_with(esc)
                {
                    escaped = !escaped;
                    bpos = bpos.saturating_add(esc.len_utf8());
                    continue;
                }
                if !escaped && !srule.end.is_empty() && tail.starts_with(&srule.end) {
                    closed_end = Some(
                        boff.saturating_add(after_open)
                            .saturating_add(bpos)
                            .saturating_add(srule.end.len()),
                    );
                    break;
                }
                escaped = false;
                let step = tail.chars().next().map_or(1, char::len_utf8);
                bpos = bpos.saturating_add(step);
            }
            let start_char = i;
            if let Some(target_byte) = closed_end {
                while i < chars.len() && chars.get(i).is_some_and(|&(b, _)| b < target_byte) {
                    i = i.saturating_add(1);
                }
                let trailing = line.get(target_byte..).unwrap_or("").trim_start();
                let kind = if desc.syntax_family == SyntaxFamily::Json && trailing.starts_with(':')
                {
                    GrammarTokenKind::Key
                } else {
                    GrammarTokenKind::StringLiteral
                };
                spans.push(GrammarSpan {
                    start: start_char,
                    end: i,
                    kind,
                });
                continue;
            }
            spans.push(GrammarSpan {
                start: start_char,
                end: chars.len(),
                kind: GrammarTokenKind::StringLiteral,
            });
            return spans;
        }

        // 4. Identifiers / Keywords
        if ch.is_alphabetic() || ch == '_' {
            let start_char = i;
            let start_byte = boff;
            while i < chars.len()
                && chars
                    .get(i)
                    .is_some_and(|&(_, c)| c.is_alphanumeric() || c == '_')
            {
                i = i.saturating_add(1);
            }
            let end_byte = chars.get(i).map_or(line.len(), |&(b, _)| b);
            let word = line.get(start_byte..end_byte).unwrap_or("");
            let is_kw = if desc.ignore_case {
                desc.keywords.iter().any(|k| k.eq_ignore_ascii_case(word))
            } else {
                desc.keywords.iter().any(|k| k == word)
            };
            if is_kw {
                flush_plain(&mut spans, &mut plain_start, start_char);
                spans.push(GrammarSpan {
                    start: start_char,
                    end: i,
                    kind: GrammarTokenKind::Keyword,
                });
            } else if plain_start.is_none() {
                plain_start = Some(start_char);
            }
            continue;
        }

        // 5. Numeric literals
        if ch.is_ascii_digit() {
            flush_plain(&mut spans, &mut plain_start, i);
            let start_char = i;
            while i < chars.len()
                && chars.get(i).is_some_and(|&(_, c)| {
                    c.is_ascii_hexdigit() || matches!(c, '.' | '_' | 'x' | 'X')
                })
            {
                i = i.saturating_add(1);
            }
            spans.push(GrammarSpan {
                start: start_char,
                end: i,
                kind: GrammarTokenKind::Number,
            });
            continue;
        }

        if plain_start.is_none() {
            plain_start = Some(i);
        }
        i = i.saturating_add(1);
    }

    flush_plain(&mut spans, &mut plain_start, chars.len());
    spans
}

/// Compile-time plugin socket for language syntax, comment rules, and line highlighting.
pub trait GrammarPlugin: Send + Sync {
    /// Returns static syntax metadata, file extensions, comment delimiters, and keywords.
    fn descriptor(&self) -> GrammarDescriptor;

    /// Strips comments from a single line while preserving string literals.
    fn strip_line_comments(&self, line: &str) -> String {
        let desc = self.descriptor();
        default_strip_line_comments(&desc, line)
    }

    /// Tokenizes a single line into [`GrammarSpan`] ranges for UI/report syntax highlighting.
    fn highlight_line(&self, line: &str) -> Vec<GrammarSpan> {
        let desc = self.descriptor();
        default_highlight_line(&desc, line)
    }
}

impl<T: GrammarPlugin + ?Sized> GrammarPlugin for &T {
    fn descriptor(&self) -> GrammarDescriptor {
        (**self).descriptor()
    }

    fn strip_line_comments(&self, line: &str) -> String {
        (**self).strip_line_comments(line)
    }

    fn highlight_line(&self, line: &str) -> Vec<GrammarSpan> {
        (**self).highlight_line(line)
    }
}

impl<T: GrammarPlugin + ?Sized> GrammarPlugin for Box<T> {
    fn descriptor(&self) -> GrammarDescriptor {
        (**self).descriptor()
    }

    fn strip_line_comments(&self, line: &str) -> String {
        (**self).strip_line_comments(line)
    }

    fn highlight_line(&self, line: &str) -> Vec<GrammarSpan> {
        (**self).highlight_line(line)
    }
}

impl<T: GrammarPlugin + ?Sized> GrammarPlugin for Arc<T> {
    fn descriptor(&self) -> GrammarDescriptor {
        (**self).descriptor()
    }

    fn strip_line_comments(&self, line: &str) -> String {
        (**self).strip_line_comments(line)
    }

    fn highlight_line(&self, line: &str) -> Vec<GrammarSpan> {
        (**self).highlight_line(line)
    }
}

/// Declarative [`GrammarPlugin`] backed by a static [`GrammarDescriptor`].
#[derive(Debug, Clone)]
pub struct StaticGrammarPlugin {
    descriptor: GrammarDescriptor,
}

impl StaticGrammarPlugin {
    /// Wraps a [`GrammarDescriptor`] as a [`StaticGrammarPlugin`].
    #[must_use]
    pub const fn new(descriptor: GrammarDescriptor) -> Self {
        Self { descriptor }
    }
}

impl GrammarPlugin for StaticGrammarPlugin {
    fn descriptor(&self) -> GrammarDescriptor {
        self.descriptor.clone()
    }

    fn strip_line_comments(&self, line: &str) -> String {
        default_strip_line_comments(&self.descriptor, line)
    }

    fn highlight_line(&self, line: &str) -> Vec<GrammarSpan> {
        default_highlight_line(&self.descriptor, line)
    }
}

#[derive(Clone)]
struct RegisteredGrammar {
    descriptor: GrammarDescriptor,
    plugin: Arc<dyn GrammarPlugin>,
}

/// Cloneable, thread-safe registry of compile-time [`GrammarPlugin`] trait objects.
#[derive(Clone, Default)]
pub struct GrammarRegistry {
    entries: Vec<RegisteredGrammar>,
}

impl fmt::Debug for GrammarRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let ids: Vec<&str> = self
            .entries
            .iter()
            .map(|e| e.descriptor.id.as_str())
            .collect();
        f.debug_struct("GrammarRegistry")
            .field("grammars", &ids)
            .finish()
    }
}

impl GrammarRegistry {
    /// Creates an empty [`GrammarRegistry`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers or replaces a [`GrammarPlugin`] (matched case-insensitively by `id`).
    ///
    /// # Errors
    ///
    /// Returns [`GrammarError::InvalidDescriptor`] if validation fails.
    pub fn register(&mut self, plugin: Box<dyn GrammarPlugin>) -> Result<()> {
        let descriptor = plugin.descriptor();
        validate_grammar_descriptor(&descriptor)?;
        let arc_plugin: Arc<dyn GrammarPlugin> = Arc::from(plugin);
        if let Some(existing) = self
            .entries
            .iter_mut()
            .find(|e| e.descriptor.id.eq_ignore_ascii_case(&descriptor.id))
        {
            existing.descriptor = descriptor;
            existing.plugin = arc_plugin;
        } else {
            self.entries.push(RegisteredGrammar {
                descriptor,
                plugin: arc_plugin,
            });
        }
        Ok(())
    }

    /// Builder helper registering `plugin` inline.
    ///
    /// # Errors
    ///
    /// Propagates [`GrammarRegistry::register`] validation errors.
    pub fn with_plugin(mut self, plugin: Box<dyn GrammarPlugin>) -> Result<Self> {
        self.register(plugin)?;
        Ok(self)
    }

    /// Number of registered grammar plugins.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when no grammar plugins are registered.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Lists descriptors of all registered grammar plugins in registration order.
    #[must_use]
    pub fn descriptors(&self) -> Vec<GrammarDescriptor> {
        self.entries.iter().map(|e| e.descriptor.clone()).collect()
    }

    /// Looks up a [`GrammarPlugin`] by `id` (case-insensitive).
    #[must_use]
    pub fn get(&self, id: &str) -> Option<&dyn GrammarPlugin> {
        let trimmed = id.trim();
        if trimmed.is_empty() {
            return None;
        }
        self.entries
            .iter()
            .find(|e| e.descriptor.id.eq_ignore_ascii_case(trimmed))
            .map(|e| e.plugin.as_ref())
    }

    /// Looks up a [`GrammarDescriptor`] by `id` (case-insensitive).
    #[must_use]
    pub fn descriptor_by_id(&self, id: &str) -> Option<&GrammarDescriptor> {
        let trimmed = id.trim();
        if trimmed.is_empty() {
            return None;
        }
        self.entries
            .iter()
            .find(|e| e.descriptor.id.eq_ignore_ascii_case(trimmed))
            .map(|e| &e.descriptor)
    }

    /// Resolves the highest-priority [`GrammarPlugin`] claiming `ext` (with or without `.`).
    #[must_use]
    pub fn plugin_for_extension(&self, ext: &str) -> Option<&dyn GrammarPlugin> {
        let needle = normalize_extension(ext);
        if needle.is_empty() {
            return None;
        }
        let mut winner: Option<&RegisteredGrammar> = None;
        for entry in &self.entries {
            if entry.descriptor.matches_extension(&needle)
                && winner.is_none_or(|w| entry.descriptor.priority >= w.descriptor.priority)
            {
                winner = Some(entry);
            }
        }
        winner.map(|w| w.plugin.as_ref())
    }

    /// Resolves the highest-priority [`GrammarDescriptor`] claiming `ext`.
    #[must_use]
    pub fn resolve_for_extension(&self, ext: &str) -> Option<GrammarDescriptor> {
        self.plugin_for_extension(ext)
            .map(GrammarPlugin::descriptor)
    }

    /// Extracts the basename extension of `path` (or its `#subpath` fragment) and resolves its [`GrammarPlugin`].
    #[must_use]
    pub fn plugin_for_path(&self, path: &str) -> Option<&dyn GrammarPlugin> {
        let clean = path.trim();
        if clean.is_empty() {
            return None;
        }
        let logical = match clean.split_once('#') {
            Some((_, frag)) if !frag.trim().trim_start_matches('/').is_empty() => {
                frag.trim().trim_start_matches('/')
            }
            _ => clean,
        };
        let base = logical.rsplit(['/', '\\']).next().unwrap_or(logical);
        let (_, ext) = base.rsplit_once('.')?;
        self.plugin_for_extension(ext)
    }

    /// Extracts the basename extension of `path` and resolves its [`GrammarDescriptor`].
    #[must_use]
    pub fn resolve_for_path(&self, path: &str) -> Option<GrammarDescriptor> {
        self.plugin_for_path(path).map(GrammarPlugin::descriptor)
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
    fn registers_resolves_by_priority_and_tokenizes_cleanly() {
        let mut reg = GrammarRegistry::new();
        let rust_desc = GrammarDescriptor::new("rust", "Rust")
            .with_family(SyntaxFamily::Code)
            .with_extensions([".RS"])
            .with_comments([CommentSyntax::nested_c_style()])
            .with_strings([StringSyntax::double_quoted()])
            .with_keywords(["fn", "let", "pub"])
            .with_priority(20);
        reg.register(Box::new(StaticGrammarPlugin::new(rust_desc)))
            .expect("register rust");

        let custom_rs = GrammarDescriptor::new("rust_dsl", "Rust Macro DSL")
            .with_family(SyntaxFamily::Code)
            .with_extensions(["rs"])
            .with_comments([CommentSyntax::nested_c_style()])
            .with_priority(50);
        reg.register(Box::new(StaticGrammarPlugin::new(custom_rs)))
            .expect("register higher-priority rust_dsl");

        let resolved = reg.resolve_for_path("/src/main.RS").expect("resolve .RS");
        assert_eq!(resolved.id, "rust_dsl");

        let rust_plugin = reg.get("RUST").expect("lookup by id");
        assert_eq!(
            rust_plugin.strip_line_comments("let url = \"https://a.b\"; // trailing comment"),
            "let url = \"https://a.b\"; "
        );

        let spans = rust_plugin.highlight_line("pub fn run() { let x = 42; // ok }");
        assert!(spans.iter().any(|s| s.kind == GrammarTokenKind::Keyword));
        assert!(spans.iter().any(|s| s.kind == GrammarTokenKind::Number));
        assert!(spans.iter().any(|s| s.kind == GrammarTokenKind::Comment));
    }

    #[test]
    fn rejects_invalid_grammar_descriptors() {
        let mut reg = GrammarRegistry::new();
        let bad_id = StaticGrammarPlugin::new(GrammarDescriptor::new("bad id", "Bad"));
        assert!(matches!(
            reg.register(Box::new(bad_id)),
            Err(GrammarError::InvalidDescriptor(_))
        ));

        let mismatched_block =
            StaticGrammarPlugin::new(GrammarDescriptor::new("broken", "Broken").with_comments([
                CommentSyntax {
                    line_prefix: None,
                    block_start: Some("/*".to_string()),
                    block_end: None,
                    nested_blocks: false,
                },
            ]));
        assert!(matches!(
            reg.register(Box::new(mismatched_block)),
            Err(GrammarError::InvalidDescriptor(_))
        ));

        for bad_desc in [
            GrammarDescriptor::new("empty_line", "Empty Line").with_comments([CommentSyntax {
                line_prefix: Some(String::new()),
                block_start: None,
                block_end: None,
                nested_blocks: false,
            }]),
            GrammarDescriptor::new("empty_bstart", "Empty Block Start").with_comments([
                CommentSyntax {
                    line_prefix: None,
                    block_start: Some(String::new()),
                    block_end: Some("*/".to_string()),
                    nested_blocks: false,
                },
            ]),
            GrammarDescriptor::new("empty_bend", "Empty Block End").with_comments([
                CommentSyntax {
                    line_prefix: None,
                    block_start: Some("/*".to_string()),
                    block_end: Some(String::new()),
                    nested_blocks: false,
                },
            ]),
            GrammarDescriptor::new("empty_str_start", "Empty Str Start").with_strings([
                StringSyntax {
                    start: String::new(),
                    end: "\"".to_string(),
                    escape: None,
                    multiline: false,
                },
            ]),
            GrammarDescriptor::new("empty_str_end", "Empty Str End").with_strings([StringSyntax {
                start: "\"".to_string(),
                end: String::new(),
                escape: None,
                multiline: false,
            }]),
        ] {
            assert!(
                matches!(
                    reg.register(Box::new(StaticGrammarPlugin::new(bad_desc))),
                    Err(GrammarError::InvalidDescriptor(_))
                ),
                "empty delimiter descriptor must be rejected"
            );
        }
    }
}
