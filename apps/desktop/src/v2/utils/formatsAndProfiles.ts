/**
 * Pure data model & persistence for Beyond-Compare-parity File Formats
 * (backed by `autocompare.formats.toml` / `FormatPluginRegistry`),
 * VFS Profiles (`VfsPluginRegistry`), and custom `GrammarPreset` bundle sync.
 */

import {
  BUILTIN_GRAMMAR_PRESETS,
  type SettingsGrammarPresetLike,
} from "../../ipc/grammars.ts";
import { uiPrefsStore, type ScopedStoreClient } from "../../ipc/store.ts";
import {
  PREF_DESCRIPTORS,
  readPrefRaw,
  writePrefRaw,
} from "./prefsStoreBridge.ts";

export type ConversionKind = "none" | "canonical_json" | "normalize_eol" | "external";

export interface FileFormatEntry {
  readonly id: string;
  readonly name: string;
  readonly mask: string;
  readonly enabled: boolean;
  readonly conversion: ConversionKind;
  readonly grammarPreset?: string;
  readonly externalProgram?: string;
  readonly externalArgs?: string;
  readonly disableEditing?: boolean;
}

export interface VfsProfileEntry {
  readonly id: string;
  readonly name: string;
  readonly anonymousEmail: string;
  readonly sshPrivateKeyPath: string;
  readonly sslClientCertPath: string;
  readonly asciiTypes: readonly string[];
  readonly timeoutSecs: number;
  readonly transferMode: "auto" | "binary" | "ascii";
  readonly preserveTimestamps: boolean;
}

export interface SettingsBundleGrammarOptions {
  readonly grammarPresetName?: string;
  readonly grammarPresets?: readonly SettingsGrammarPresetLike[];
}

export interface ParsedSettingsBundle {
  readonly fileFormats: FileFormatEntry[];
  readonly vfsProfiles: VfsProfileEntry[];
  readonly grammarPresetName?: string;
  readonly grammarPresets?: SettingsGrammarPresetLike[];
}

export const DEFAULT_FILE_FORMATS: readonly FileFormatEntry[] = [
  { id: "bash", name: "Bash Scripts", mask: "*.sh;*.bash;*.zsh", enabled: true, conversion: "normalize_eol", grammarPreset: "shell" },
  { id: "c-cpp", name: "C, C++, C#, Rust", mask: "*.c;*.cc;*.cpp;*.h;*.cs;*.rs", enabled: true, conversion: "none", grammarPreset: "rust" },
  { id: "csv", name: "Comma Separated", mask: "*.csv;*.tsv", enabled: true, conversion: "none" },
  { id: "json", name: "JSON (Canonical)", mask: "*.json;*.arb", enabled: true, conversion: "canonical_json", grammarPreset: "json" },
  { id: "yaml-toml", name: "YAML & TOML", mask: "*.yaml;*.yml;*.toml", enabled: true, conversion: "normalize_eol", grammarPreset: "yaml" },
  { id: "html-xml", name: "HTML / XML", mask: "*.html;*.htm;*.xml;*.xsd;*.xsl", enabled: true, conversion: "none", grammarPreset: "html_xml" },
  { id: "js-ts", name: "JavaScript / TypeScript", mask: "*.js;*.jsx;*.ts;*.tsx;*.mjs", enabled: true, conversion: "none", grammarPreset: "javascript" },
  { id: "python", name: "Python Source", mask: "*.py;*.pyi", enabled: true, conversion: "normalize_eol", grammarPreset: "python" },
  { id: "sql", name: "SQL", mask: "*.sql;*.dsql", enabled: true, conversion: "none", grammarPreset: "sql" },
  { id: "media", name: "Media Files", mask: "*.wav;*.mp3;*.flac;*.m4a", enabled: true, conversion: "none", disableEditing: true },
  { id: "picture", name: "Picture Files", mask: "*.png;*.jpg;*.jpeg;*.bmp;*.gif;*.webp", enabled: true, conversion: "none", disableEditing: true },
  { id: "pdf", name: "PDF Documents", mask: "*.pdf", enabled: true, conversion: "external", externalProgram: "pdftotext", externalArgs: "- -", disableEditing: true },
  { id: "everything", name: "Everything Else", mask: "*.*", enabled: true, conversion: "none" },
];

export const DEFAULT_VFS_PROFILES: readonly VfsProfileEntry[] = [
  {
    id: "default",
    name: "<default>",
    anonymousEmail: "user@example.com",
    sshPrivateKeyPath: "",
    sslClientCertPath: "",
    asciiTypes: ["*.c", "*.cc", "*.conf", "*.cpp", "*.css", "*.h", "*.html", "*.json", "*.md", "*.py", "*.rs", "*.sh", "*.toml", "*.ts", "*.txt", "*.xml", "*.yaml"],
    timeoutSecs: 30,
    transferMode: "auto",
    preserveTimestamps: true,
  },
];

export function extractExtensionsFromMask(mask: string): string[] {
  return mask
    .split(/[;,\s]+/)
    .map((part) => part.trim().toLowerCase())
    .filter((part) => part.startsWith("*.") && part.length > 2 && part !== "*.*")
    .map((part) => part.slice(2));
}

export function extensionsToMask(extensions: readonly string[]): string {
  const seen = new Set<string>();
  const parts: string[] = [];
  for (const raw of extensions) {
    const clean = raw.trim().replace(/^\*+/, "").replace(/^\.+/, "").toLowerCase();
    if (!clean || seen.has(clean)) continue;
    seen.add(clean);
    parts.push(`*.${clean}`);
  }
  return parts.join(";");
}

/**
 * Synchronizes `FileFormatEntry` rows with custom `GrammarPreset` definitions:
 * - Updates masks on any existing `grammar-<id>` format entries
 * - Inserts a `FileFormatEntry` before `"everything"` for any non-built-in
 *   `GrammarPreset` with non-empty extensions that is not yet linked.
 */
export function syncFormatsWithCustomGrammars(
  formats: readonly FileFormatEntry[],
  grammarPresets: readonly SettingsGrammarPresetLike[],
): FileFormatEntry[] {
  const builtinIds = new Set(BUILTIN_GRAMMAR_PRESETS.map((b) => b.id.toLowerCase()));
  const next = formats.map((f) => ({ ...f }));

  for (const preset of grammarPresets) {
    if (!preset || typeof preset.name !== "string") continue;
    const id = preset.name.trim().toLowerCase();
    if (!id || id === "default") continue;
    const mask = extensionsToMask(preset.extensions ?? []);
    if (!mask) continue;

    const syntheticId = `grammar-${id}`;
    const existingSyntheticIdx = next.findIndex((f) => f.id === syntheticId);
    if (existingSyntheticIdx >= 0) {
      next[existingSyntheticIdx] = {
        ...next[existingSyntheticIdx],
        mask,
        grammarPreset: id,
      };
      continue;
    }

    const alreadyLinked = next.some(
      (f) => f.grammarPreset?.trim().toLowerCase() === id,
    );
    if (alreadyLinked || builtinIds.has(id)) {
      continue;
    }

    const entry: FileFormatEntry = {
      id: syntheticId,
      name: `${preset.name.trim()} (Grammar)`,
      mask,
      enabled: true,
      conversion: "none",
      grammarPreset: id,
    };

    const catchAllIdx = next.findIndex((f) => f.id === "everything");
    if (catchAllIdx >= 0) {
      next.splice(catchAllIdx, 0, entry);
    } else {
      next.push(entry);
    }
  }

  return next;
}

/**
 * Generates an `autocompare.formats.toml` document directly compatible with
 * `crates/compare/src/format_converter.rs` (`FormatConverterRegistry::from_toml`).
 */
export function exportFormatsToToml(formats: readonly FileFormatEntry[]): string {
  const blocks: string[] = [
    "# AutoCompare declarative format converters (FormatPluginRegistry)",
  ];
  for (const fmt of formats) {
    if (!fmt.enabled || fmt.conversion === "none") continue;
    if (fmt.conversion === "external" && !fmt.externalProgram?.trim()) continue;
    const exts = extractExtensionsFromMask(fmt.mask);
    if (exts.length === 0) continue;
    const extList = exts.map((e) => `"${e.replace(/"/g, "")}"`).join(", ");
    const lines = [
      "",
      "[[format]]",
      `name = "${fmt.name.replace(/"/g, "")}"`,
      `extensions = [${extList}]`,
      `kind = "${fmt.conversion}"`,
    ];
    const grammarId = fmt.grammarPreset?.trim().toLowerCase();
    if (grammarId && grammarId !== "auto" && grammarId !== "default") {
      lines.push(`grammar = "${grammarId.replace(/"/g, "")}"`);
    }
    if (fmt.disableEditing === true) {
      lines.push("read_only = true");
    }
    if (fmt.conversion === "canonical_json") {
      lines.push("sort_keys = true");
    } else if (fmt.conversion === "normalize_eol") {
      lines.push("strip_trailing_whitespace = false");
    } else if (fmt.conversion === "external" && fmt.externalProgram?.trim()) {
      lines.push(`program = "${fmt.externalProgram.trim().replace(/"/g, "")}"`);
      const args = (fmt.externalArgs ?? "")
        .split(/\s+/)
        .filter(Boolean)
        .map((a) => `"${a.replace(/"/g, "")}"`)
        .join(", ");
      lines.push(`args = [${args}]`);
    }
    blocks.push(lines.join("\n"));
  }
  return `${blocks.join("\n")}\n`;
}

function slugifyTomlEntryId(name: string): string {
  return (
    name
      .trim()
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/^-+|-+$/g, "") || "custom"
  );
}

/**
 * Parses `[[format]]` blocks from an external `autocompare.formats.toml` string into
 * [`FileFormatEntry`] items compatible with `V2FileFormatsModal`.
 */
export function parseFormatsTomlToEntries(tomlText: string): FileFormatEntry[] {
  if (!tomlText || !tomlText.trim()) return [];
  const blocks: Array<Record<string, string>> = [];
  let current: Record<string, string> | null = null;

  const stripComment = (line: string): string => {
    let inQuotes = false;
    for (let i = 0; i < line.length; i += 1) {
      const ch = line[i];
      if (ch === '"') inQuotes = !inQuotes;
      else if (ch === "#" && !inQuotes) return line.slice(0, i);
    }
    return line;
  };
  const unquote = (raw: string): string | null => {
    const s = raw.trim();
    return s.length >= 2 && s.startsWith('"') && s.endsWith('"') ? s.slice(1, -1) : null;
  };
  const parseArr = (raw: string): string[] | null => {
    const s = raw.trim();
    if (!s.startsWith("[") || !s.endsWith("]")) return null;
    const inner = s.slice(1, -1).trim();
    if (!inner) return [];
    const out: string[] = [];
    for (const part of inner.split(",")) {
      const trimmed = part.trim();
      if (!trimmed) continue;
      const uq = unquote(trimmed);
      if (uq === null) return null;
      out.push(uq);
    }
    return out;
  };

  for (const rawLine of tomlText.split(/\r?\n/)) {
    const line = stripComment(rawLine).trim();
    if (!line) continue;
    if (line === "[[format]]") {
      if (current !== null) blocks.push(current);
      current = {};
      continue;
    }
    const eqIdx = line.indexOf("=");
    if (eqIdx < 0 || current === null) continue;
    const key = line.slice(0, eqIdx).trim();
    const val = line.slice(eqIdx + 1).trim();
    current[key] = val;
  }
  if (current !== null) blocks.push(current);

  const entries: FileFormatEntry[] = [];
  blocks.forEach((kv, idx) => {
    const name = kv["name"] ? unquote(kv["name"]) : null;
    const exts = kv["extensions"] ? parseArr(kv["extensions"]) : null;
    const kind = kv["kind"] ? unquote(kv["kind"]) : null;
    if (!name || !exts || exts.length === 0 || !kind) return;
    if (kind !== "canonical_json" && kind !== "normalize_eol" && kind !== "external") return;
    const mask = extensionsToMask(exts);
    if (!mask) return;
    const grammarRaw = kv["grammar"] ? unquote(kv["grammar"]) : null;
    const grammarPreset = grammarRaw?.trim().toLowerCase() || undefined;
    const disableEditing = kv["read_only"]?.trim() === "true";
    const program = kv["program"] ? unquote(kv["program"])?.trim() : undefined;
    const argsArr = kv["args"] ? parseArr(kv["args"]) : null;
    const externalArgs = argsArr && argsArr.length > 0 ? argsArr.join(" ") : undefined;
    entries.push({
      id: `toml-${slugifyTomlEntryId(name)}-${idx + 1}`,
      name,
      mask,
      enabled: true,
      conversion: kind,
      ...(grammarPreset ? { grammarPreset } : {}),
      ...(program ? { externalProgram: program } : {}),
      ...(externalArgs ? { externalArgs } : {}),
      ...(disableEditing ? { disableEditing: true } : {}),
    });
  });

  return entries;
}

/**
 * Merges externally edited `autocompare.formats.toml` rules into the UI's `FileFormatEntry`
 * list so external edits (new rules, updated masks, changed converters/programs) sync cleanly
 * when `V2FileFormatsModal` opens without discarding `conversion: "none"` grammar entries.
 */
export function mergeExternalFormatsToml(
  current: readonly FileFormatEntry[],
  tomlText: string,
): FileFormatEntry[] {
  const external = parseFormatsTomlToEntries(tomlText);
  if (external.length === 0) return [...current];

  const next = current.map((f) => ({ ...f }));
  for (const extEntry of external) {
    const extSet = new Set(extractExtensionsFromMask(extEntry.mask));
    const matchIdx = next.findIndex((existing) => {
      if (existing.name.trim().toLowerCase() === extEntry.name.trim().toLowerCase()) {
        return true;
      }
      const existingExts = extractExtensionsFromMask(existing.mask);
      return (
        existingExts.length === extSet.size &&
        existingExts.length > 0 &&
        existingExts.every((e) => extSet.has(e))
      );
    });

    if (matchIdx >= 0) {
      const prev = next[matchIdx];
      next[matchIdx] = {
        ...prev,
        name: extEntry.name,
        mask: extEntry.mask,
        enabled: true,
        conversion: extEntry.conversion,
        grammarPreset: extEntry.grammarPreset ?? prev.grammarPreset,
        externalProgram: extEntry.externalProgram,
        externalArgs: extEntry.externalArgs,
        disableEditing: extEntry.disableEditing ?? false,
      };
    } else {
      const catchAllIdx = next.findIndex((f) => f.id === "everything");
      if (catchAllIdx >= 0) {
        next.splice(catchAllIdx, 0, extEntry);
      } else {
        next.push(extEntry);
      }
    }
  }

  return next;
}

function parseFileFormats(raw: string | null): FileFormatEntry[] {
  if (!raw) return [...DEFAULT_FILE_FORMATS];
  try {
    const parsed = JSON.parse(raw) as unknown;
    return Array.isArray(parsed) && parsed.length > 0
      ? (parsed as FileFormatEntry[])
      : [...DEFAULT_FILE_FORMATS];
  } catch {
    return [...DEFAULT_FILE_FORMATS];
  }
}

export function loadFileFormats(): FileFormatEntry[] {
  return parseFileFormats(readPrefRaw(PREF_DESCRIPTORS.fileFormats));
}

export function saveFileFormats(formats: readonly FileFormatEntry[]): void {
  writePrefRaw(PREF_DESCRIPTORS.fileFormats, JSON.stringify(formats));
}

export async function loadFileFormatsAsync(
  store: ScopedStoreClient = uiPrefsStore,
): Promise<FileFormatEntry[]> {
  return parseFileFormats(await store.getRaw(PREF_DESCRIPTORS.fileFormats.storeKey));
}

function parseVfsProfiles(raw: string | null): VfsProfileEntry[] {
  if (!raw) return [...DEFAULT_VFS_PROFILES];
  try {
    const parsed = JSON.parse(raw) as unknown;
    return Array.isArray(parsed) && parsed.length > 0
      ? (parsed as VfsProfileEntry[])
      : [...DEFAULT_VFS_PROFILES];
  } catch {
    return [...DEFAULT_VFS_PROFILES];
  }
}

export function loadVfsProfiles(): VfsProfileEntry[] {
  return parseVfsProfiles(readPrefRaw(PREF_DESCRIPTORS.vfsProfiles));
}

export function saveVfsProfiles(profiles: readonly VfsProfileEntry[]): void {
  writePrefRaw(PREF_DESCRIPTORS.vfsProfiles, JSON.stringify(profiles));
}

export async function loadVfsProfilesAsync(
  store: ScopedStoreClient = uiPrefsStore,
): Promise<VfsProfileEntry[]> {
  return parseVfsProfiles(await store.getRaw(PREF_DESCRIPTORS.vfsProfiles.storeKey));
}

function sanitizeGrammarPresets(raw: unknown): SettingsGrammarPresetLike[] | undefined {
  if (!Array.isArray(raw)) return undefined;
  const out: SettingsGrammarPresetLike[] = [];
  for (const item of raw) {
    if (!item || typeof item !== "object") continue;
    const rec = item as Record<string, unknown>;
    const name = typeof rec.name === "string" ? rec.name.trim() : "";
    if (!name) continue;
    const extensions = Array.isArray(rec.extensions)
      ? rec.extensions
          .filter((e): e is string => typeof e === "string")
          .map((e) => e.trim().replace(/^\.+/, "").toLowerCase())
          .filter((e) => e.length > 0)
      : [];
    const line_comment_prefix =
      typeof rec.line_comment_prefix === "string" && rec.line_comment_prefix.trim()
        ? rec.line_comment_prefix.trim()
        : null;
    const block_comment_start =
      typeof rec.block_comment_start === "string" && rec.block_comment_start.trim()
        ? rec.block_comment_start.trim()
        : null;
    const block_comment_end =
      typeof rec.block_comment_end === "string" && rec.block_comment_end.trim()
        ? rec.block_comment_end.trim()
        : null;
    const keywords = Array.isArray(rec.keywords)
      ? rec.keywords
          .filter((k): k is string => typeof k === "string")
          .map((k) => k.trim())
          .filter((k) => k.length > 0)
      : [];
    out.push({
      name,
      extensions,
      line_comment_prefix,
      block_comment_start,
      block_comment_end,
      ignore_case: Boolean(rec.ignore_case),
      keywords,
      nested_blocks: Boolean(rec.nested_blocks),
    });
  }
  return out;
}

export function exportSettingsBundleJson(
  formats: readonly FileFormatEntry[],
  profiles: readonly VfsProfileEntry[],
  grammar?: SettingsBundleGrammarOptions,
): string {
  const payload: Record<string, unknown> = {
    schema: "autocompare-settings-bundle-v1",
    exportedAt: new Date().toISOString(),
    fileFormats: formats,
    vfsProfiles: profiles,
  };
  if (grammar?.grammarPresetName !== undefined) {
    payload.grammarPresetName = grammar.grammarPresetName;
  }
  if (grammar?.grammarPresets !== undefined) {
    payload.grammarPresets = grammar.grammarPresets;
  }
  return JSON.stringify(payload, null, 2);
}

export function parseSettingsBundleJson(jsonText: string): ParsedSettingsBundle | null {
  try {
    const parsed = JSON.parse(jsonText) as Record<string, unknown>;
    if (parsed.schema !== "autocompare-settings-bundle-v1") return null;
    const fileFormats = Array.isArray(parsed.fileFormats)
      ? (parsed.fileFormats as FileFormatEntry[])
      : [...DEFAULT_FILE_FORMATS];
    const vfsProfiles = Array.isArray(parsed.vfsProfiles)
      ? (parsed.vfsProfiles as VfsProfileEntry[])
      : [...DEFAULT_VFS_PROFILES];
    const grammarPresetName =
      typeof parsed.grammarPresetName === "string" && parsed.grammarPresetName.trim()
        ? parsed.grammarPresetName.trim()
        : undefined;
    const grammarPresets = sanitizeGrammarPresets(parsed.grammarPresets);
    return {
      fileFormats,
      vfsProfiles,
      ...(grammarPresetName !== undefined ? { grammarPresetName } : {}),
      ...(grammarPresets !== undefined ? { grammarPresets } : {}),
    };
  } catch {
    return null;
  }
}
