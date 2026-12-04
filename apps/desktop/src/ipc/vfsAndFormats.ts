import { invoke } from "./client.ts";

export interface VfsProviderDescriptorDto {
  readonly id: string;
  readonly title: string;
  readonly schemes: readonly string[];
  readonly extensions: readonly string[];
  readonly readOnly: boolean;
  readonly priority: number;
}

export interface FormatConverterDescriptorDto {
  readonly id: string;
  readonly name: string;
  readonly extensions: readonly string[];
  readonly kind: "canonical_json" | "normalize_eol" | "external" | "custom";
  readonly grammarPreset?: string;
  readonly readOnly: boolean;
  readonly priority: number;
}

export interface FormatConvertResultDto {
  readonly converted: boolean;
  readonly content: string;
}

export const FALLBACK_VFS_PROVIDERS: readonly VfsProviderDescriptorDto[] = [
  {
    id: "local",
    title: "Local Filesystem",
    schemes: ["file"],
    extensions: [],
    readOnly: false,
    priority: -100,
  },
  {
    id: "zip",
    title: "Zip Archive",
    schemes: ["zip"],
    extensions: ["zip"],
    readOnly: true,
    priority: 20,
  },
  {
    id: "tar_gz",
    title: "Tar / Gzip Archive",
    schemes: ["tar", "tgz"],
    extensions: ["tar.gz", "tgz", "tar", "gz"],
    readOnly: true,
    priority: 20,
  },
  {
    id: "bcss",
    title: "Session Snapshot (.bcss)",
    schemes: ["bcss"],
    extensions: ["bcss"],
    readOnly: true,
    priority: 25,
  },
];

export const FALLBACK_FORMAT_CONVERTERS: readonly FormatConverterDescriptorDto[] = [
  {
    id: "canonical-json",
    name: "Canonical JSON",
    extensions: ["json"],
    kind: "canonical_json",
    grammarPreset: "json",
    readOnly: false,
    priority: 20,
  },
];

export interface VfsProviderSummaryDisplay {
  readonly schemeBadges: readonly string[];
  readonly extensionMaskLabel: string;
  readonly capabilityLabel: string;
}

export function formatVfsProviderSummary(
  provider: VfsProviderDescriptorDto,
): VfsProviderSummaryDisplay {
  const schemeBadges = provider.schemes.map((s) => `${s.replace(/:\/\/$/, "")}://`);
  const extensionMaskLabel =
    provider.extensions.length > 0
      ? provider.extensions.map((ext) => `*.${ext.replace(/^\./, "")}`).join("; ")
      : "Local directory / fallback";
  const capabilityLabel = provider.readOnly ? "Read-Only" : "Read / Write";
  return { schemeBadges, extensionMaskLabel, capabilityLabel };
}

export type VfsSchemeSelector = "auto" | "file" | "zip" | "tar" | "bcss";

export interface ParsedVfsUri {
  readonly scheme: VfsSchemeSelector;
  readonly targetPath: string;
  readonly subpath: string;
  readonly readOnly: boolean;
}

/** Infers a virtual archive/snapshot scheme from file extension when no explicit `scheme://` is set. */
export function inferArchiveOrSnapshotScheme(
  targetPath: string,
): "zip" | "tar" | "bcss" | null {
  const lower = targetPath.trim().toLowerCase();
  if (!lower) return null;
  if (lower.endsWith(".bcss")) return "bcss";
  if (lower.endsWith(".zip")) return "zip";
  if (
    lower.endsWith(".tar.gz") ||
    lower.endsWith(".tgz") ||
    lower.endsWith(".tar") ||
    lower.endsWith(".gz")
  ) {
    return "tar";
  }
  return null;
}

/** Splits a folder/archive URI (`scheme://target#subpath` or `/path/to/archive.zip#subpath`) into parts. */
export function parseVfsUri(raw: string): ParsedVfsUri {
  const trimmed = raw.trim();
  if (!trimmed) {
    return { scheme: "auto", targetPath: "", subpath: "", readOnly: false };
  }

  const hashIdx = trimmed.indexOf("#");
  const basePart = hashIdx >= 0 ? trimmed.slice(0, hashIdx).trim() : trimmed;
  const rawSub = hashIdx >= 0 ? trimmed.slice(hashIdx + 1).trim() : "";
  const subpath = rawSub.replace(/^\/+|\/+$/g, "");

  const schemeMatch = /^([a-zA-Z][a-zA-Z0-9+.-]*):\/\/(.*)$/.exec(basePart);
  if (schemeMatch) {
    const rawScheme = (schemeMatch[1] ?? "").toLowerCase();
    const rest = schemeMatch[2] ?? "";
    if (rawScheme === "zip") {
      return { scheme: "zip", targetPath: rest, subpath, readOnly: true };
    }
    if (rawScheme === "tar" || rawScheme === "tgz") {
      return { scheme: "tar", targetPath: rest, subpath, readOnly: true };
    }
    if (rawScheme === "bcss") {
      return { scheme: "bcss", targetPath: rest, subpath, readOnly: true };
    }
    if (rawScheme === "file") {
      return {
        scheme: "file",
        targetPath: rest,
        subpath,
        readOnly: inferArchiveOrSnapshotScheme(rest) !== null,
      };
    }
  }

  return {
    scheme: "auto",
    targetPath: basePart,
    subpath,
    readOnly: inferArchiveOrSnapshotScheme(basePart) !== null,
  };
}

/** Rebuilds a clean VFS URI or plain path from `{ scheme, targetPath, subpath }`. */
export function formatVfsUri(parts: {
  readonly scheme: VfsSchemeSelector;
  readonly targetPath: string;
  readonly subpath?: string;
}): string {
  const cleanTarget = parts.targetPath.trim();
  if (!cleanTarget) return "";
  const cleanSub = (parts.subpath ?? "").trim().replace(/^\/+|\/+$/g, "");
  const base =
    parts.scheme === "auto" ? cleanTarget : `${parts.scheme}://${cleanTarget}`;
  return cleanSub.length > 0 ? `${base}#${cleanSub}` : base;
}

/**
 * Joins a relative entry path (`src/main.rs`) onto a folder/archive root URI so
 * double-clicking an archive or `#subpath` entry produces a valid `#subpath/entry` URI.
 */
export function joinVfsChildUri(rootUriOrPath: string, relChildPath: string): string {
  const child = relChildPath.trim().replace(/^\/+|\/+$/g, "");
  const parsed = parseVfsUri(rootUriOrPath);
  if (!parsed.targetPath) return child;
  if (!child) return formatVfsUri(parsed);

  const inferred = inferArchiveOrSnapshotScheme(parsed.targetPath);
  const isVirtual =
    (parsed.scheme !== "auto" && parsed.scheme !== "file") ||
    inferred !== null ||
    parsed.subpath.length > 0;

  if (isVirtual) {
    const effectiveScheme: VfsSchemeSelector =
      parsed.scheme === "auto" ? (inferred ?? "file") : parsed.scheme;
    const nextSub = parsed.subpath ? `${parsed.subpath}/${child}` : child;
    return formatVfsUri({
      scheme: effectiveScheme,
      targetPath: parsed.targetPath,
      subpath: nextSub,
    });
  }

  return `${parsed.targetPath.replace(/\/$/, "")}/${child}`;
}

export interface FormatSaveConfigResultDto {
  readonly configPath: string;
  readonly rulesSaved: number;
  readonly formats: readonly FormatConverterDescriptorDto[];
  readonly warnings: readonly string[];
}

export function vfsSchemes(): Promise<string[]> {
  return invoke<string[]>("vfs_schemes");
}

export function vfsProviders(): Promise<VfsProviderDescriptorDto[]> {
  return invoke<VfsProviderDescriptorDto[]>("vfs_providers");
}

export function formatList(): Promise<FormatConverterDescriptorDto[]> {
  return invoke<FormatConverterDescriptorDto[]>("format_list");
}

export function formatConvert(path: string, content: string): Promise<FormatConvertResultDto> {
  return invoke<FormatConvertResultDto>("format_convert", { path, content });
}

export function formatSaveConfig(toml: string): Promise<FormatSaveConfigResultDto> {
  return invoke<FormatSaveConfigResultDto>("format_save_config", { toml });
}

