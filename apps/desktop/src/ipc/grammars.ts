import { invoke } from "./client.ts";

export type GrammarSyntaxFamily =
  | "plain"
  | "code"
  | "json"
  | "yaml"
  | "toml"
  | "xml"
  | "markdown"
  | "csv"
  | "diff";

export type GrammarUiHighlightLang =
  | "plain"
  | "code"
  | "json"
  | "yaml"
  | "xml"
  | "markdown"
  | "csv";

export interface GrammarCommentSyntax {
  readonly linePrefix: string | null;
  readonly blockStart: string | null;
  readonly blockEnd: string | null;
  readonly nestedBlocks: boolean;
}

export interface GrammarPluginDescriptor {
  readonly id: string;
  readonly title: string;
  readonly extensions: readonly string[];
  readonly syntaxFamily: GrammarSyntaxFamily;
  readonly uiHighlightLang: GrammarUiHighlightLang;
  readonly comments: readonly GrammarCommentSyntax[];
  readonly keywords: readonly string[];
  readonly ignoreCase: boolean;
  readonly priority: number;
}

export type GrammarTokenKindDto =
  | "plain"
  | "keyword"
  | "string"
  | "comment"
  | "number"
  | "key"
  | "tag";

export interface GrammarSpanDto {
  readonly start: number;
  readonly end: number;
  readonly kind: GrammarTokenKindDto;
}

function cStyleComment(nestedBlocks = false): GrammarCommentSyntax {
  return {
    linePrefix: "//",
    blockStart: "/*",
    blockEnd: "*/",
    nestedBlocks,
  };
}

function hashComment(): GrammarCommentSyntax {
  return {
    linePrefix: "#",
    blockStart: null,
    blockEnd: null,
    nestedBlocks: false,
  };
}

/**
 * Built-in grammar presets mirroring `crates/diff/src/grammar_presets.rs`
 * (`autocompare-grammar-api`) so 60fps UI tokenization and comment rule
 * generation work synchronously while staying syncable with backend plugins.
 */
export const BUILTIN_GRAMMAR_PRESETS: readonly GrammarPluginDescriptor[] = [
  {
    id: "default",
    title: "Plain Text",
    extensions: [],
    syntaxFamily: "plain",
    uiHighlightLang: "plain",
    comments: [],
    keywords: [],
    ignoreCase: false,
    priority: -100,
  },
  {
    id: "c_cpp",
    title: "C / C++",
    extensions: ["c", "h", "cpp", "hpp", "cc", "cxx", "hxx"],
    syntaxFamily: "code",
    uiHighlightLang: "code",
    comments: [cStyleComment(false)],
    keywords: [
      "auto", "break", "case", "char", "class", "const", "constexpr", "continue",
      "default", "delete", "do", "double", "else", "enum", "explicit", "extern",
      "false", "float", "for", "friend", "if", "inline", "int", "long", "namespace",
      "new", "noexcept", "nullptr", "operator", "override", "private", "protected",
      "public", "return", "short", "signed", "sizeof", "static", "struct", "switch",
      "template", "this", "throw", "true", "try", "typedef", "typename", "union",
      "unsigned", "using", "virtual", "void", "volatile", "while",
    ],
    ignoreCase: false,
    priority: 10,
  },
  {
    id: "rust",
    title: "Rust",
    extensions: ["rs"],
    syntaxFamily: "code",
    uiHighlightLang: "code",
    comments: [cStyleComment(true)],
    keywords: [
      "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else",
      "enum", "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop",
      "match", "mod", "move", "mut", "pub", "ref", "return", "self", "Self",
      "static", "struct", "super", "trait", "true", "type", "unsafe", "use",
      "where", "while",
    ],
    ignoreCase: false,
    priority: 20,
  },
  {
    id: "javascript",
    title: "JavaScript / TypeScript",
    extensions: ["js", "jsx", "mjs", "cjs", "ts", "tsx"],
    syntaxFamily: "code",
    uiHighlightLang: "code",
    comments: [cStyleComment(false)],
    keywords: [
      "async", "await", "break", "case", "catch", "class", "const", "continue",
      "default", "delete", "do", "else", "export", "extends", "false", "finally",
      "for", "from", "function", "if", "implements", "import", "in", "instanceof",
      "interface", "let", "new", "null", "of", "private", "protected", "public",
      "readonly", "return", "static", "super", "switch", "this", "throw", "true",
      "try", "type", "typeof", "undefined", "var", "void", "while", "yield",
    ],
    ignoreCase: false,
    priority: 20,
  },
  {
    id: "java",
    title: "Java",
    extensions: ["java"],
    syntaxFamily: "code",
    uiHighlightLang: "code",
    comments: [cStyleComment(false)],
    keywords: [
      "abstract", "boolean", "break", "byte", "case", "catch", "char", "class",
      "continue", "default", "do", "double", "else", "enum", "extends", "false",
      "final", "finally", "float", "for", "if", "implements", "import", "instanceof",
      "int", "interface", "long", "new", "null", "package", "private", "protected",
      "public", "record", "return", "short", "static", "super", "switch",
      "synchronized", "this", "throw", "throws", "true", "try", "var", "void", "while",
    ],
    ignoreCase: false,
    priority: 10,
  },
  {
    id: "csharp",
    title: "C#",
    extensions: ["cs"],
    syntaxFamily: "code",
    uiHighlightLang: "code",
    comments: [cStyleComment(false)],
    keywords: [
      "abstract", "async", "await", "bool", "break", "byte", "case", "catch",
      "char", "class", "const", "continue", "decimal", "default", "do", "double",
      "else", "enum", "event", "explicit", "extern", "false", "finally", "float",
      "for", "foreach", "if", "in", "int", "interface", "internal", "is", "lock",
      "long", "namespace", "new", "null", "object", "override", "private",
      "protected", "public", "readonly", "record", "return", "sealed", "static",
      "string", "struct", "switch", "this", "throw", "true", "try", "typeof",
      "using", "var", "virtual", "void", "while",
    ],
    ignoreCase: false,
    priority: 10,
  },
  {
    id: "go",
    title: "Go",
    extensions: ["go"],
    syntaxFamily: "code",
    uiHighlightLang: "code",
    comments: [cStyleComment(false)],
    keywords: [
      "break", "case", "chan", "const", "continue", "default", "defer", "else",
      "fallthrough", "false", "for", "func", "go", "goto", "if", "import",
      "interface", "map", "nil", "package", "range", "return", "select", "struct",
      "switch", "true", "type", "var",
    ],
    ignoreCase: false,
    priority: 15,
  },
  {
    id: "swift",
    title: "Swift",
    extensions: ["swift"],
    syntaxFamily: "code",
    uiHighlightLang: "code",
    comments: [cStyleComment(true)],
    keywords: [
      "actor", "as", "async", "await", "break", "case", "catch", "class",
      "continue", "default", "defer", "do", "else", "enum", "extension", "false",
      "for", "func", "guard", "if", "import", "in", "init", "let", "nil",
      "private", "protocol", "public", "return", "self", "Self", "static",
      "struct", "switch", "throw", "throws", "true", "try", "var", "where", "while",
    ],
    ignoreCase: false,
    priority: 15,
  },
  {
    id: "kotlin",
    title: "Kotlin",
    extensions: ["kt", "kts"],
    syntaxFamily: "code",
    uiHighlightLang: "code",
    comments: [cStyleComment(true)],
    keywords: [
      "as", "break", "class", "companion", "const", "continue", "data", "do",
      "else", "enum", "false", "for", "fun", "if", "import", "in", "interface",
      "is", "null", "object", "override", "package", "private", "protected",
      "public", "return", "sealed", "super", "suspend", "this", "throw", "true",
      "try", "typealias", "val", "var", "when", "while",
    ],
    ignoreCase: false,
    priority: 15,
  },
  {
    id: "php",
    title: "PHP",
    extensions: ["php"],
    syntaxFamily: "code",
    uiHighlightLang: "code",
    comments: [cStyleComment(false), hashComment()],
    keywords: [
      "abstract", "array", "as", "break", "case", "catch", "class", "const",
      "continue", "default", "do", "echo", "else", "elseif", "enum", "extends",
      "false", "final", "finally", "fn", "for", "foreach", "function", "if",
      "implements", "interface", "match", "namespace", "new", "null", "private",
      "protected", "public", "readonly", "return", "static", "switch", "throw",
      "trait", "true", "try", "use", "while",
    ],
    ignoreCase: false,
    priority: 10,
  },
  {
    id: "python",
    title: "Python",
    extensions: ["py", "pyi", "pyw"],
    syntaxFamily: "code",
    uiHighlightLang: "code",
    comments: [hashComment()],
    keywords: [
      "False", "None", "True", "and", "as", "assert", "async", "await", "break",
      "class", "continue", "def", "del", "elif", "else", "except", "finally",
      "for", "from", "global", "if", "import", "in", "is", "lambda", "match",
      "nonlocal", "not", "or", "pass", "raise", "return", "try", "while", "with", "yield",
    ],
    ignoreCase: false,
    priority: 20,
  },
  {
    id: "shell",
    title: "Shell / Bash",
    extensions: ["sh", "bash", "zsh"],
    syntaxFamily: "code",
    uiHighlightLang: "code",
    comments: [hashComment()],
    keywords: [
      "case", "do", "done", "elif", "else", "esac", "export", "fi", "for",
      "function", "if", "in", "local", "readonly", "return", "then", "until", "while",
    ],
    ignoreCase: false,
    priority: 10,
  },
  {
    id: "ruby",
    title: "Ruby",
    extensions: ["rb"],
    syntaxFamily: "code",
    uiHighlightLang: "code",
    comments: [hashComment()],
    keywords: [
      "BEGIN", "END", "alias", "and", "begin", "break", "case", "class", "def",
      "defined", "do", "else", "elsif", "end", "ensure", "false", "for", "if",
      "in", "module", "next", "nil", "not", "or", "redo", "rescue", "retry",
      "return", "self", "super", "then", "true", "undef", "unless", "until",
      "when", "while", "yield",
    ],
    ignoreCase: false,
    priority: 10,
  },
  {
    id: "yaml",
    title: "YAML",
    extensions: ["yaml", "yml"],
    syntaxFamily: "yaml",
    uiHighlightLang: "yaml",
    comments: [hashComment()],
    keywords: ["true", "false", "null", "yes", "no"],
    ignoreCase: false,
    priority: 20,
  },
  {
    id: "toml",
    title: "TOML",
    extensions: ["toml"],
    syntaxFamily: "toml",
    uiHighlightLang: "code",
    comments: [hashComment()],
    keywords: ["true", "false"],
    ignoreCase: false,
    priority: 20,
  },
  {
    id: "sql",
    title: "SQL",
    extensions: ["sql"],
    syntaxFamily: "code",
    uiHighlightLang: "code",
    comments: [
      {
        linePrefix: "--",
        blockStart: "/*",
        blockEnd: "*/",
        nestedBlocks: false,
      },
    ],
    keywords: [
      "ALTER", "AND", "AS", "ASC", "BY", "CASE", "CREATE", "DELETE", "DESC",
      "DISTINCT", "DROP", "ELSE", "END", "FROM", "GROUP", "HAVING", "IN",
      "INDEX", "INNER", "INSERT", "INTO", "IS", "JOIN", "LEFT", "LIMIT", "NOT",
      "NULL", "ON", "OR", "ORDER", "OUTER", "PRIMARY", "RIGHT", "SELECT", "SET",
      "TABLE", "THEN", "UNION", "UPDATE", "VALUES", "VIEW", "WHEN", "WHERE", "WITH",
    ],
    ignoreCase: true,
    priority: 15,
  },
  {
    id: "html_xml",
    title: "XML / HTML",
    extensions: ["html", "htm", "xml", "xhtml", "svg"],
    syntaxFamily: "xml",
    uiHighlightLang: "xml",
    comments: [
      {
        linePrefix: null,
        blockStart: "<!--",
        blockEnd: "-->",
        nestedBlocks: false,
      },
    ],
    keywords: [],
    ignoreCase: true,
    priority: 20,
  },
  {
    id: "css",
    title: "CSS / SCSS",
    extensions: ["css", "scss", "less"],
    syntaxFamily: "code",
    uiHighlightLang: "code",
    comments: [
      {
        linePrefix: null,
        blockStart: "/*",
        blockEnd: "*/",
        nestedBlocks: false,
      },
    ],
    keywords: ["important", "media", "import", "keyframes", "supports", "var"],
    ignoreCase: true,
    priority: 15,
  },
  {
    id: "json",
    title: "JSON",
    extensions: ["json", "jsonc"],
    syntaxFamily: "json",
    uiHighlightLang: "json",
    comments: [],
    keywords: ["true", "false", "null"],
    ignoreCase: false,
    priority: 25,
  },
  {
    id: "markdown",
    title: "Markdown",
    extensions: ["md", "markdown"],
    syntaxFamily: "markdown",
    uiHighlightLang: "markdown",
    comments: [],
    keywords: [],
    ignoreCase: false,
    priority: 20,
  },
  {
    id: "diff",
    title: "Diff / Patch",
    extensions: ["diff", "patch"],
    syntaxFamily: "diff",
    uiHighlightLang: "code",
    comments: [],
    keywords: [],
    ignoreCase: false,
    priority: 15,
  },
];

function normalizeExt(raw: string): string {
  return raw.trim().replace(/^\.+/, "").toLowerCase();
}

export class GrammarPresetRegistry {
  private readonly entries = new Map<string, GrammarPluginDescriptor>();

  constructor(initial: readonly GrammarPluginDescriptor[] = BUILTIN_GRAMMAR_PRESETS) {
    for (const desc of initial) {
      this.register(desc);
    }
  }

  register(descriptor: GrammarPluginDescriptor): void {
    const id = descriptor.id.trim().toLowerCase();
    if (!id) throw new Error("grammar preset id must not be empty");
    this.entries.set(id, {
      ...descriptor,
      extensions: descriptor.extensions.map(normalizeExt).filter((e) => e.length > 0),
    });
  }

  unregister(id: string): boolean {
    return this.entries.delete(id.trim().toLowerCase());
  }

  resetToBuiltins(): void {
    this.entries.clear();
    for (const desc of BUILTIN_GRAMMAR_PRESETS) {
      this.register(desc);
    }
  }

  get(idOrTitle: string): GrammarPluginDescriptor | undefined {
    const key = idOrTitle.trim().toLowerCase();
    if (!key) return undefined;
    const direct = this.entries.get(key);
    if (direct) return direct;
    for (const desc of this.entries.values()) {
      if (desc.title.toLowerCase() === key) return desc;
    }
    return undefined;
  }

  list(): GrammarPluginDescriptor[] {
    return Array.from(this.entries.values()).sort((a, b) =>
      a.id.toLowerCase().localeCompare(b.id.toLowerCase()),
    );
  }

  resolveForExtension(ext: string): GrammarPluginDescriptor | undefined {
    const norm = normalizeExt(ext);
    if (!norm) return undefined;
    let best: GrammarPluginDescriptor | undefined;
    for (const desc of this.entries.values()) {
      if (desc.extensions.includes(norm)) {
        if (!best || desc.priority > best.priority) {
          best = desc;
        }
      }
    }
    return best;
  }

  resolveForPath(filePath?: string): GrammarPluginDescriptor | undefined {
    if (!filePath) return undefined;
    const hashIdx = filePath.indexOf("#");
    const sub = hashIdx >= 0 ? filePath.slice(hashIdx + 1).trim().replace(/^\/+/, "") : "";
    const effective = sub.length > 0 ? sub : filePath;
    const base = effective.split(/[\\/]/).pop() ?? "";
    const dot = base.lastIndexOf(".");
    if (dot < 0 || dot === base.length - 1) return undefined;
    return this.resolveForExtension(base.slice(dot + 1));
  }
}

const defaultClientGrammarRegistry = new GrammarPresetRegistry();

export function registerGrammarPreset(descriptor: GrammarPluginDescriptor): void {
  defaultClientGrammarRegistry.register(descriptor);
}

export function unregisterGrammarPreset(id: string): boolean {
  return defaultClientGrammarRegistry.unregister(id);
}

export function resetGrammarPresets(): void {
  defaultClientGrammarRegistry.resetToBuiltins();
}

export function listGrammarPresets(): GrammarPluginDescriptor[] {
  return defaultClientGrammarRegistry.list();
}

export function getGrammarPreset(idOrTitle: string): GrammarPluginDescriptor | undefined {
  return defaultClientGrammarRegistry.get(idOrTitle);
}

export function resolveGrammarForPath(filePath?: string): GrammarPluginDescriptor | undefined {
  return defaultClientGrammarRegistry.resolveForPath(filePath);
}

/**
 * Fetches all effective `GrammarPlugin` descriptors registered on the Rust
 * backend (built-in + user settings overrides).
 */
export async function grammarList(): Promise<GrammarPluginDescriptor[]> {
  return invoke<GrammarPluginDescriptor[]>("grammar_list");
}

/**
 * Resolves a grammar descriptor on the Rust backend by `presetName` or `path`.
 */
export async function grammarResolve(args: {
  readonly path?: string;
  readonly presetName?: string;
}): Promise<GrammarPluginDescriptor | null> {
  return invoke<GrammarPluginDescriptor | null>("grammar_resolve", args);
}

/**
 * Tokenizes a single line on the Rust backend via the resolved `GrammarPlugin`.
 */
export async function grammarHighlightLine(args: {
  readonly line: string;
  readonly path?: string;
  readonly presetName?: string;
}): Promise<GrammarSpanDto[]> {
  return invoke<GrammarSpanDto[]>("grammar_highlight_line", args);
}

/**
 * Synchronizes the local synchronous `GrammarPresetRegistry` with any custom
 * plugins or user settings presets registered in the active Rust host.
 */
export async function syncGrammarPresetsFromBackend(): Promise<GrammarPluginDescriptor[]> {
  const remote = await grammarList();
  for (const desc of remote) {
    if (desc && typeof desc.id === "string" && desc.id.trim() !== "") {
      registerGrammarPreset(desc);
    }
  }
  notifyGrammarRegistryUpdated();
  return listGrammarPresets();
}

export const GRAMMAR_REGISTRY_UPDATED_EVENT = "autocompare:grammar-registry-updated";

export function notifyGrammarRegistryUpdated(): void {
  if (typeof window !== "undefined" && typeof window.dispatchEvent === "function") {
    try {
      window.dispatchEvent(new CustomEvent(GRAMMAR_REGISTRY_UPDATED_EVENT));
    } catch {
      // Ignore non-browser environments
    }
  }
}

export interface CustomGrammarPresetInput {
  readonly id: string;
  readonly title?: string;
  readonly extensions: readonly string[];
  readonly lineCommentPrefix: string | null;
  readonly blockCommentStart: string | null;
  readonly blockCommentEnd: string | null;
  readonly nestedBlocks?: boolean;
  readonly ignoreCase?: boolean;
  readonly keywords?: readonly string[];
}

export interface SettingsGrammarPresetLike {
  readonly name: string;
  readonly extensions: readonly string[];
  readonly line_comment_prefix: string | null;
  readonly block_comment_start: string | null;
  readonly block_comment_end: string | null;
  readonly ignore_case: boolean;
  readonly keywords?: readonly string[];
  readonly nested_blocks?: boolean;
}

/**
 * Splits a comma-, semicolon-, or whitespace-delimited list into deduplicated tokens.
 */
export function parseCommaOrSpaceList(raw: string, stripLeadingDot = false): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const part of raw.split(/[,;\s]+/)) {
    const cleaned = stripLeadingDot ? normalizeExt(part) : part.trim();
    if (!cleaned) continue;
    const dedupKey = stripLeadingDot ? cleaned.toLowerCase() : cleaned;
    if (!seen.has(dedupKey)) {
      seen.add(dedupKey);
      out.push(cleaned);
    }
  }
  return out;
}

function inferFamilyAndUiLang(
  id: string,
  extensions: readonly string[],
): { syntaxFamily: GrammarSyntaxFamily; uiHighlightLang: GrammarUiHighlightLang } {
  const key = id.trim().toLowerCase();
  if (key === "default" && extensions.length === 0) {
    return { syntaxFamily: "plain", uiHighlightLang: "plain" };
  }
  if (key === "json" || extensions.includes("json")) {
    return { syntaxFamily: "json", uiHighlightLang: "json" };
  }
  if (key === "yaml" || extensions.includes("yaml") || extensions.includes("yml")) {
    return { syntaxFamily: "yaml", uiHighlightLang: "yaml" };
  }
  if (
    key === "html_xml" ||
    key === "xml" ||
    extensions.includes("xml") ||
    extensions.includes("html")
  ) {
    return { syntaxFamily: "xml", uiHighlightLang: "xml" };
  }
  if (key === "markdown" || extensions.includes("md")) {
    return { syntaxFamily: "markdown", uiHighlightLang: "markdown" };
  }
  if (key === "toml" || extensions.includes("toml")) {
    return { syntaxFamily: "toml", uiHighlightLang: "code" };
  }
  if (key === "diff" || extensions.includes("diff") || extensions.includes("patch")) {
    return { syntaxFamily: "diff", uiHighlightLang: "code" };
  }
  return { syntaxFamily: "code", uiHighlightLang: "code" };
}

/**
 * Converts a `GrammarPluginDescriptor` into the snake_case `GrammarPreset`
 * shape persisted inside `AppSettings.grammar_presets`.
 */
export function descriptorToSettingsPreset(
  desc: GrammarPluginDescriptor,
): SettingsGrammarPresetLike {
  const primary = desc.comments[0];
  return {
    name: desc.id.trim().toLowerCase(),
    extensions: [...desc.extensions],
    line_comment_prefix: primary?.linePrefix ?? null,
    block_comment_start: primary?.blockStart ?? null,
    block_comment_end: primary?.blockEnd ?? null,
    ignore_case: desc.ignoreCase,
    keywords: [...desc.keywords],
    nested_blocks: primary?.nestedBlocks ?? false,
  };
}

/**
 * Converts a persisted `AppSettings` `GrammarPreset` into a runtime
 * `GrammarPluginDescriptor` ready for `GrammarPresetRegistry`.
 */
export function settingsPresetToDescriptor(
  preset: SettingsGrammarPresetLike,
  customTitle?: string,
): GrammarPluginDescriptor {
  const id = preset.name.trim().toLowerCase();
  const builtin = BUILTIN_GRAMMAR_PRESETS.find((b) => b.id === id);
  const exts = preset.extensions.map(normalizeExt).filter((e) => e.length > 0);
  const { syntaxFamily, uiHighlightLang } = builtin
    ? { syntaxFamily: builtin.syntaxFamily, uiHighlightLang: builtin.uiHighlightLang }
    : inferFamilyAndUiLang(id, exts);

  const linePrefix = preset.line_comment_prefix?.trim() || null;
  const blockStart = preset.block_comment_start?.trim() || null;
  const blockEnd = preset.block_comment_end?.trim() || null;
  const hasBlock = Boolean(blockStart && blockEnd);
  const comments: GrammarCommentSyntax[] =
    linePrefix || hasBlock
      ? [
          {
            linePrefix,
            blockStart: hasBlock ? blockStart : null,
            blockEnd: hasBlock ? blockEnd : null,
            nestedBlocks: preset.nested_blocks ?? builtin?.comments[0]?.nestedBlocks ?? false,
          },
        ]
      : [];

  const keywords =
    preset.keywords !== undefined
      ? preset.keywords.map((k) => k.trim()).filter((k) => k.length > 0)
      : [...(builtin?.keywords ?? [])];

  return {
    id,
    title: customTitle?.trim() || builtin?.title || preset.name.trim(),
    extensions: exts,
    syntaxFamily,
    uiHighlightLang,
    comments,
    keywords,
    ignoreCase: Boolean(preset.ignore_case),
    priority: builtin ? Math.max(builtin.priority, 25) : 25,
  };
}

/**
 * Inserts or updates a custom/edited grammar preset inside an `AppSettings.grammar_presets` array.
 */
export function upsertCustomGrammarPresetInList(
  presets: readonly SettingsGrammarPresetLike[],
  input: CustomGrammarPresetInput,
): SettingsGrammarPresetLike[] {
  const id = input.id.trim().toLowerCase();
  if (!id) throw new Error("Preset ID must not be empty");
  const linePrefix = input.lineCommentPrefix?.trim() || null;
  const blockStart = input.blockCommentStart?.trim() || null;
  const blockEnd = input.blockCommentEnd?.trim() || null;
  if ((blockStart && !blockEnd) || (!blockStart && blockEnd)) {
    throw new Error("Both block comment start and end delimiters are required");
  }
  const entry: SettingsGrammarPresetLike = {
    name: id,
    extensions: input.extensions.map(normalizeExt).filter((e) => e.length > 0),
    line_comment_prefix: linePrefix,
    block_comment_start: blockStart,
    block_comment_end: blockEnd,
    ignore_case: Boolean(input.ignoreCase),
    keywords: (input.keywords ?? []).map((k) => k.trim()).filter((k) => k.length > 0),
    nested_blocks: Boolean(input.nestedBlocks),
  };

  const base =
    presets.length > 0
      ? [...presets]
      : BUILTIN_GRAMMAR_PRESETS.map((b) => descriptorToSettingsPreset(b));
  const idx = base.findIndex((p) => p.name.trim().toLowerCase() === id);
  if (idx >= 0) {
    base[idx] = entry;
  } else {
    base.push(entry);
  }
  return base;
}

/**
 * Removes a user preset (or restores a modified built-in preset back to its factory default).
 */
export function removeCustomGrammarPresetFromList(
  presets: readonly SettingsGrammarPresetLike[],
  idRaw: string,
): SettingsGrammarPresetLike[] {
  const id = idRaw.trim().toLowerCase();
  if (!id || id === "default") return [...presets];
  const builtin = BUILTIN_GRAMMAR_PRESETS.find((b) => b.id === id);
  if (builtin) {
    return presets.map((p) =>
      p.name.trim().toLowerCase() === id ? descriptorToSettingsPreset(builtin) : p,
    );
  }
  return presets.filter((p) => p.name.trim().toLowerCase() !== id);
}

/**
 * Hydrates the synchronous client `GrammarPresetRegistry` from `AppSettings`
 * so custom comment prefixes, extensions, and keywords take effect immediately.
 */
export function hydrateClientGrammarFromSettings(settings: {
  readonly grammar_presets?: readonly SettingsGrammarPresetLike[];
}): GrammarPluginDescriptor[] {
  defaultClientGrammarRegistry.resetToBuiltins();
  for (const preset of settings.grammar_presets ?? []) {
    if (!preset || typeof preset.name !== "string" || !preset.name.trim()) continue;
    const id = preset.name.trim().toLowerCase();
    if (id === "default" && preset.extensions.length === 0) continue;
    registerGrammarPreset(settingsPresetToDescriptor(preset));
  }
  notifyGrammarRegistryUpdated();
  return listGrammarPresets();
}
