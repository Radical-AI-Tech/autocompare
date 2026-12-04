//! Built-in [`GrammarPlugin`] syntax and comment presets plus bridges to [`crate::grammar`].
//!
//! Centralizes the 21 standard language presets (`default`, `c_cpp`, `rust`, `javascript`,
//! `java`, `csharp`, `go`, `swift`, `kotlin`, `php`, `python`, `shell`, `ruby`, `yaml`,
//! `toml`, `sql`, `html_xml`, `css`, `json`, `markdown`, `diff`) behind the compile-time
//! [`GrammarPlugin`] socket so `crates/sessions`, `src-tauri`, `crates/server`, and
//! external crates share one authoritative source of syntax & comment rules.

#![forbid(unsafe_code)]

use autocompare_grammar_api::{
    CommentSyntax, GrammarDescriptor, GrammarPlugin, GrammarRegistry, StaticGrammarPlugin,
    StringSyntax, SyntaxFamily,
};

use crate::grammar::{
    CommentRule, GrammarOptions, LineEndingRule, StringLiteralRule, WhitespaceRule,
};

/// Converts a [`CommentSyntax`] descriptor rule into an engine [`CommentRule`].
#[must_use]
pub fn comment_rule_from_syntax(syntax: &CommentSyntax) -> CommentRule {
    CommentRule {
        line_prefix: syntax.line_prefix.clone(),
        block_start: syntax.block_start.clone(),
        block_end: syntax.block_end.clone(),
        nested: syntax.nested_blocks,
    }
}

/// Converts all comment rules on `desc` into engine [`CommentRule`]s.
#[must_use]
pub fn comment_rules_from_descriptor(desc: &GrammarDescriptor) -> Vec<CommentRule> {
    desc.comments.iter().map(comment_rule_from_syntax).collect()
}

/// Converts a [`StringSyntax`] descriptor rule into an engine [`StringLiteralRule`].
#[must_use]
pub fn string_rule_from_syntax(syntax: &StringSyntax) -> StringLiteralRule {
    StringLiteralRule {
        start: syntax.start.clone(),
        end: syntax.end.clone(),
        escape: syntax.escape,
        multiline: syntax.multiline,
    }
}

/// Builds engine [`GrammarOptions`] seeded from `desc` (`ignore_comments = !desc.comments.is_empty()`).
#[must_use]
pub fn grammar_options_from_descriptor(desc: &GrammarDescriptor) -> GrammarOptions {
    GrammarOptions {
        ignore_case: desc.ignore_case,
        whitespace: WhitespaceRule::CompareAll,
        line_ending: LineEndingRule::Ignore,
        ignore_comments: !desc.comments.is_empty(),
        comment_rules: comment_rules_from_descriptor(desc),
        string_rules: desc.strings.iter().map(string_rule_from_syntax).collect(),
        ignore_string_contents: false,
        ignore_blank_lines: false,
    }
}

fn c_family_strings() -> Vec<StringSyntax> {
    vec![StringSyntax::double_quoted(), StringSyntax::single_quoted()]
}

/// Returns boxed [`GrammarPlugin`] instances for all 21 built-in language presets.
#[must_use]
pub fn builtin_grammar_plugins() -> Vec<Box<dyn GrammarPlugin>> {
    let descriptors = vec![
        GrammarDescriptor::new("default", "Plain Text")
            .with_family(SyntaxFamily::Plain)
            .with_priority(0),
        GrammarDescriptor::new("c_cpp", "C / C++")
            .with_family(SyntaxFamily::Code)
            .with_extensions(["c", "cpp", "cc", "h", "hpp", "cxx", "hxx"])
            .with_comments([CommentSyntax::c_style()])
            .with_strings(c_family_strings())
            .with_keywords([
                "auto",
                "break",
                "case",
                "char",
                "class",
                "const",
                "constexpr",
                "continue",
                "default",
                "do",
                "double",
                "else",
                "enum",
                "extern",
                "false",
                "float",
                "for",
                "if",
                "inline",
                "int",
                "long",
                "namespace",
                "nullptr",
                "private",
                "protected",
                "public",
                "return",
                "short",
                "signed",
                "sizeof",
                "static",
                "struct",
                "switch",
                "template",
                "true",
                "typedef",
                "typename",
                "union",
                "unsigned",
                "using",
                "virtual",
                "void",
                "volatile",
                "while",
            ]),
        GrammarDescriptor::new("rust", "Rust")
            .with_family(SyntaxFamily::Code)
            .with_extensions(["rs"])
            .with_comments([CommentSyntax::nested_c_style()])
            .with_strings([StringSyntax::double_quoted()])
            .with_keywords([
                "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else",
                "enum", "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop", "match",
                "mod", "move", "mut", "pub", "ref", "return", "Self", "self", "static", "struct",
                "super", "trait", "true", "type", "unsafe", "use", "where", "while",
            ]),
        GrammarDescriptor::new("javascript", "JavaScript / TypeScript")
            .with_family(SyntaxFamily::Code)
            .with_extensions(["js", "jsx", "ts", "tsx", "mjs", "cjs"])
            .with_comments([CommentSyntax::c_style()])
            .with_strings([
                StringSyntax::double_quoted(),
                StringSyntax::single_quoted(),
                StringSyntax::backtick_multiline(),
            ])
            .with_keywords([
                "async",
                "await",
                "break",
                "case",
                "catch",
                "class",
                "const",
                "continue",
                "default",
                "else",
                "export",
                "extends",
                "false",
                "finally",
                "for",
                "from",
                "function",
                "if",
                "implements",
                "import",
                "in",
                "interface",
                "let",
                "new",
                "null",
                "private",
                "protected",
                "public",
                "readonly",
                "return",
                "switch",
                "throw",
                "true",
                "try",
                "type",
                "typeof",
                "undefined",
                "var",
                "void",
                "while",
            ]),
        GrammarDescriptor::new("java", "Java")
            .with_family(SyntaxFamily::Code)
            .with_extensions(["java"])
            .with_comments([CommentSyntax::c_style()])
            .with_strings(c_family_strings())
            .with_keywords([
                "abstract",
                "boolean",
                "break",
                "byte",
                "case",
                "catch",
                "char",
                "class",
                "continue",
                "default",
                "do",
                "double",
                "else",
                "enum",
                "extends",
                "false",
                "final",
                "finally",
                "float",
                "for",
                "if",
                "implements",
                "import",
                "int",
                "interface",
                "long",
                "new",
                "null",
                "package",
                "private",
                "protected",
                "public",
                "record",
                "return",
                "short",
                "static",
                "super",
                "switch",
                "this",
                "throw",
                "true",
                "try",
                "void",
                "while",
            ]),
        GrammarDescriptor::new("csharp", "C#")
            .with_family(SyntaxFamily::Code)
            .with_extensions(["cs"])
            .with_comments([CommentSyntax::c_style()])
            .with_strings(c_family_strings())
            .with_keywords([
                "async",
                "await",
                "bool",
                "break",
                "case",
                "catch",
                "class",
                "const",
                "continue",
                "default",
                "else",
                "enum",
                "false",
                "finally",
                "for",
                "foreach",
                "if",
                "in",
                "int",
                "interface",
                "internal",
                "namespace",
                "new",
                "null",
                "override",
                "private",
                "protected",
                "public",
                "readonly",
                "record",
                "return",
                "sealed",
                "static",
                "string",
                "struct",
                "switch",
                "this",
                "throw",
                "true",
                "try",
                "using",
                "var",
                "virtual",
                "void",
                "while",
            ]),
        GrammarDescriptor::new("go", "Go")
            .with_family(SyntaxFamily::Code)
            .with_extensions(["go"])
            .with_comments([CommentSyntax::c_style()])
            .with_strings([
                StringSyntax::double_quoted(),
                StringSyntax::single_quoted(),
                StringSyntax::backtick_multiline(),
            ])
            .with_keywords([
                "break",
                "case",
                "chan",
                "const",
                "continue",
                "default",
                "defer",
                "else",
                "fallthrough",
                "false",
                "for",
                "func",
                "go",
                "if",
                "import",
                "interface",
                "map",
                "nil",
                "package",
                "range",
                "return",
                "select",
                "struct",
                "switch",
                "true",
                "type",
                "var",
            ]),
        GrammarDescriptor::new("swift", "Swift")
            .with_family(SyntaxFamily::Code)
            .with_extensions(["swift"])
            .with_comments([CommentSyntax::nested_c_style()])
            .with_strings([
                StringSyntax::triple_double_quoted(),
                StringSyntax::double_quoted(),
            ])
            .with_keywords([
                "actor",
                "as",
                "async",
                "await",
                "break",
                "case",
                "catch",
                "class",
                "continue",
                "default",
                "defer",
                "do",
                "else",
                "enum",
                "extension",
                "false",
                "for",
                "func",
                "guard",
                "if",
                "import",
                "in",
                "init",
                "let",
                "nil",
                "private",
                "protocol",
                "public",
                "return",
                "self",
                "static",
                "struct",
                "switch",
                "throw",
                "throws",
                "true",
                "try",
                "var",
                "where",
                "while",
            ]),
        GrammarDescriptor::new("kotlin", "Kotlin")
            .with_family(SyntaxFamily::Code)
            .with_extensions(["kt", "kts"])
            .with_comments([CommentSyntax::c_style()])
            .with_strings([
                StringSyntax::triple_double_quoted(),
                StringSyntax::double_quoted(),
                StringSyntax::single_quoted(),
            ])
            .with_keywords([
                "as",
                "break",
                "class",
                "companion",
                "continue",
                "data",
                "else",
                "enum",
                "false",
                "for",
                "fun",
                "if",
                "import",
                "in",
                "interface",
                "is",
                "null",
                "object",
                "override",
                "package",
                "private",
                "protected",
                "public",
                "return",
                "sealed",
                "super",
                "suspend",
                "this",
                "throw",
                "true",
                "try",
                "typealias",
                "val",
                "var",
                "when",
                "while",
            ]),
        GrammarDescriptor::new("php", "PHP")
            .with_family(SyntaxFamily::Code)
            .with_extensions(["php", "phtml"])
            .with_comments([CommentSyntax::c_style(), CommentSyntax::hash_line()])
            .with_strings(c_family_strings())
            .with_keywords([
                "abstract",
                "array",
                "as",
                "break",
                "case",
                "catch",
                "class",
                "const",
                "continue",
                "default",
                "echo",
                "else",
                "elseif",
                "extends",
                "false",
                "final",
                "finally",
                "fn",
                "for",
                "foreach",
                "function",
                "if",
                "implements",
                "interface",
                "match",
                "namespace",
                "new",
                "null",
                "private",
                "protected",
                "public",
                "readonly",
                "return",
                "static",
                "switch",
                "this",
                "throw",
                "trait",
                "true",
                "try",
                "use",
                "while",
            ]),
        GrammarDescriptor::new("python", "Python")
            .with_family(SyntaxFamily::Code)
            .with_extensions(["py", "pyw", "pyi"])
            .with_comments([CommentSyntax::hash_line()])
            .with_strings([
                StringSyntax::triple_double_quoted(),
                StringSyntax::double_quoted(),
                StringSyntax::single_quoted(),
            ])
            .with_keywords([
                "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class",
                "continue", "def", "del", "elif", "else", "except", "finally", "for", "from",
                "global", "if", "import", "in", "is", "lambda", "nonlocal", "not", "or", "pass",
                "raise", "return", "try", "while", "with", "yield",
            ]),
        GrammarDescriptor::new("shell", "Shell Script")
            .with_family(SyntaxFamily::Shell)
            .with_extensions(["sh", "bash", "zsh", "fish"])
            .with_comments([CommentSyntax::hash_line()])
            .with_strings(c_family_strings())
            .with_keywords([
                "case", "do", "done", "elif", "else", "esac", "export", "fi", "for", "function",
                "if", "in", "local", "readonly", "return", "set", "shift", "then", "unset",
                "until", "while",
            ]),
        GrammarDescriptor::new("ruby", "Ruby")
            .with_family(SyntaxFamily::Code)
            .with_extensions(["rb"])
            .with_comments([CommentSyntax::hash_line()])
            .with_strings(c_family_strings())
            .with_keywords([
                "begin", "break", "case", "class", "def", "do", "else", "elsif", "end", "ensure",
                "false", "for", "if", "in", "module", "next", "nil", "redo", "rescue", "retry",
                "return", "self", "super", "then", "true", "unless", "until", "when", "while",
                "yield",
            ]),
        GrammarDescriptor::new("yaml", "YAML")
            .with_family(SyntaxFamily::Yaml)
            .with_extensions(["yaml", "yml"])
            .with_comments([CommentSyntax::hash_line()])
            .with_strings(c_family_strings())
            .with_keywords(["true", "false", "null", "yes", "no"]),
        GrammarDescriptor::new("toml", "TOML")
            .with_family(SyntaxFamily::Toml)
            .with_extensions(["toml"])
            .with_comments([CommentSyntax::hash_line()])
            .with_strings([
                StringSyntax::triple_double_quoted(),
                StringSyntax::double_quoted(),
                StringSyntax::single_quoted(),
            ])
            .with_keywords(["true", "false"]),
        GrammarDescriptor::new("sql", "SQL")
            .with_family(SyntaxFamily::Sql)
            .with_extensions(["sql"])
            .with_comments([CommentSyntax::sql_style()])
            .with_strings([StringSyntax::single_quoted(), StringSyntax::double_quoted()])
            .with_ignore_case(true)
            .with_keywords([
                "ALTER", "AND", "AS", "ASC", "BY", "CASE", "CREATE", "DELETE", "DESC", "DISTINCT",
                "DROP", "ELSE", "END", "EXISTS", "FROM", "GROUP", "HAVING", "IN", "INDEX", "INNER",
                "INSERT", "INTO", "IS", "JOIN", "LEFT", "LIMIT", "NOT", "NULL", "ON", "OR",
                "ORDER", "OUTER", "PRIMARY", "RIGHT", "SELECT", "SET", "TABLE", "THEN", "UNION",
                "UNIQUE", "UPDATE", "VALUES", "VIEW", "WHEN", "WHERE",
            ]),
        GrammarDescriptor::new("html_xml", "HTML / XML")
            .with_family(SyntaxFamily::Xml)
            .with_extensions(["html", "htm", "xml", "svg", "xhtml"])
            .with_comments([CommentSyntax::xml_style()])
            .with_strings(c_family_strings()),
        GrammarDescriptor::new("css", "CSS / SCSS")
            .with_family(SyntaxFamily::Code)
            .with_extensions(["css", "scss", "less"])
            .with_comments([CommentSyntax::c_style()])
            .with_strings(c_family_strings()),
        GrammarDescriptor::new("json", "JSON")
            .with_family(SyntaxFamily::Json)
            .with_extensions(["json"])
            .with_strings([StringSyntax::double_quoted()])
            .with_keywords(["true", "false", "null"]),
        GrammarDescriptor::new("markdown", "Markdown")
            .with_family(SyntaxFamily::Markdown)
            .with_extensions(["md", "markdown"])
            .with_comments([CommentSyntax::hash_line()]),
        GrammarDescriptor::new("diff", "Unified Diff / Patch")
            .with_family(SyntaxFamily::Diff)
            .with_extensions(["diff", "patch"]),
    ];

    descriptors
        .into_iter()
        .map(|d| Box::new(StaticGrammarPlugin::new(d)) as Box<dyn GrammarPlugin>)
        .collect()
}

/// Constructs a [`GrammarRegistry`] pre-populated with all 21 built-in [`GrammarPlugin`] presets.
#[must_use]
pub fn default_grammar_registry() -> GrammarRegistry {
    let mut reg = GrammarRegistry::new();
    for plugin in builtin_grammar_plugins() {
        let _ = reg.register(plugin);
    }
    reg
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
    use crate::grammar::{Importance, compare_lines_importance};

    #[test]
    fn default_registry_covers_all_builtin_languages_and_bridges_to_diff() {
        let reg = default_grammar_registry();
        assert_eq!(reg.len(), 21);

        let rs = reg.resolve_for_path("/crates/lib.rs").expect("rust");
        assert_eq!(rs.id, "rust");
        assert!(rs.primary_comment().expect("comment").nested_blocks);

        let opts = grammar_options_from_descriptor(&rs);
        assert_eq!(
            compare_lines_importance(
                "let x = /* outer /* inner */ */ 1;",
                "let x = /* updated */ 1;",
                &opts
            ),
            Importance::UnimportantDifference
        );

        let sql = reg.resolve_for_path("schema.SQL").expect("sql");
        assert_eq!(sql.id, "sql");
        assert!(sql.ignore_case);
        let sql_opts = grammar_options_from_descriptor(&sql);
        assert_eq!(
            compare_lines_importance(
                "SELECT id FROM users -- a",
                "select id from users -- b",
                &sql_opts
            ),
            Importance::UnimportantDifference
        );
    }
}
