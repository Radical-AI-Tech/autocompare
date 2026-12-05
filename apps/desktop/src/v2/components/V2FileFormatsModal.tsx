import React, { useCallback, useEffect, useMemo, useState } from "react";
import { ArrowDown, ArrowUp, Copy, FileCode, Minus, Play, Plus, RefreshCw } from "lucide-react";
import {
  BUILTIN_GRAMMAR_PRESETS,
  descriptorToSettingsPreset,
  GRAMMAR_REGISTRY_UPDATED_EVENT,
  hydrateClientGrammarFromSettings,
  listGrammarPresets,
  parseCommaOrSpaceList,
  settingsPresetToDescriptor,
  upsertCustomGrammarPresetInList,
  type GrammarPluginDescriptor,
  type SettingsGrammarPresetLike,
} from "../../ipc/grammars";
import { settingsGet, settingsSet } from "../../ipc/session";
import {
  FALLBACK_FORMAT_CONVERTERS,
  formatConvert,
  formatList,
  formatLoadConfig,
  formatSaveConfig,
  type FormatConverterDescriptorDto,
} from "../../ipc/vfsAndFormats";
import V2Modal from "./V2Modal";
import {
  DEFAULT_FILE_FORMATS,
  exportFormatsToToml,
  extractExtensionsFromMask,
  loadFileFormats,
  mergeExternalFormatsToml,
  saveFileFormats,
  syncFormatsWithCustomGrammars,
  type ConversionKind,
  type FileFormatEntry,
} from "../utils/formatsAndProfiles";

export interface V2FileFormatsModalProps {
  readonly open: boolean;
  readonly onClose: () => void;
  readonly onSaved?: (msg: string) => void;
}

function slugifyFormatId(raw: string): string {
  return (
    raw
      .trim()
      .toLowerCase()
      .replace(/[^a-z0-9_]+/g, "_")
      .replace(/^_+|_+$/g, "") || "custom_grammar"
  );
}

function defaultSampleForMask(mask: string): { path: string; content: string } {
  const exts = extractExtensionsFromMask(mask);
  const ext = exts[0] ?? "json";
  if (ext === "json" || ext === "arb") {
    return {
      path: `sample.${ext}`,
      content: '{"z": 1, "a": {"d": 4, "c": 3}}',
    };
  }
  return {
    path: `sample.${ext}`,
    content: "first = 1\r\nsecond = 2\r\n",
  };
}

export default function V2FileFormatsModal({
  open,
  onClose,
  onSaved,
}: V2FileFormatsModalProps): React.JSX.Element {
  const [formats, setFormats] = useState<FileFormatEntry[]>(() => loadFileFormats());
  const [selectedId, setSelectedId] = useState<string>(() => formats[0]?.id ?? "json");
  const [grammarPresets, setGrammarPresets] = useState<SettingsGrammarPresetLike[]>(() =>
    BUILTIN_GRAMMAR_PRESETS.map((b) => descriptorToSettingsPreset(b)),
  );
  const [registryList, setRegistryList] = useState<GrammarPluginDescriptor[]>(() =>
    listGrammarPresets(),
  );
  const [registeredConverters, setRegisteredConverters] = useState<
    readonly FormatConverterDescriptorDto[]
  >(() => FALLBACK_FORMAT_CONVERTERS);
  const [loadingConverters, setLoadingConverters] = useState(false);
  const [previewPath, setPreviewPath] = useState("sample.json");
  const [previewInput, setPreviewInput] = useState('{"z": 1, "a": {"d": 4, "c": 3}}');
  const [previewOutput, setPreviewOutput] = useState<string | null>(null);
  const [previewConverted, setPreviewConverted] = useState<boolean | null>(null);
  const [previewRunning, setPreviewRunning] = useState(false);
  const [grammarDirty, setGrammarDirty] = useState(false);
  const [saving, setSaving] = useState(false);
  const [note, setNote] = useState<string | null>(null);

  const refreshConverters = useCallback(async (notify = false): Promise<void> => {
    setLoadingConverters(true);
    try {
      const cfg = await formatLoadConfig();
      if (cfg.exists && cfg.toml.trim().length > 0) {
        setFormats((prev) => {
          const merged = mergeExternalFormatsToml(prev, cfg.toml);
          saveFileFormats(merged);
          return merged;
        });
      }
      if (Array.isArray(cfg.formats) && cfg.formats.length > 0) {
        const sorted = [...cfg.formats].sort(
          (a, b) => b.priority - a.priority || a.id.localeCompare(b.id),
        );
        setRegisteredConverters(sorted);
        if (notify) {
          setNote(
            cfg.exists
              ? `Synced autocompare.formats.toml (${sorted.length} active FormatConverterPlugin provider(s))`
              : `Loaded ${sorted.length} registered FormatConverterPlugin provider(s)`,
          );
        }
      } else {
        setRegisteredConverters(FALLBACK_FORMAT_CONVERTERS);
      }
    } catch {
      try {
        const list = await formatList();
        if (Array.isArray(list) && list.length > 0) {
          const sorted = [...list].sort(
            (a, b) => b.priority - a.priority || a.id.localeCompare(b.id),
          );
          setRegisteredConverters(sorted);
        } else {
          setRegisteredConverters(FALLBACK_FORMAT_CONVERTERS);
        }
      } catch {
        setRegisteredConverters(FALLBACK_FORMAT_CONVERTERS);
      }
    } finally {
      setLoadingConverters(false);
    }
  }, []);

  useEffect(() => {
    if (!open) return;
    const loaded = loadFileFormats();
    const first = loaded[0];
    setFormats(loaded);
    setSelectedId(first?.id ?? "json");
    if (first) {
      const sample = defaultSampleForMask(first.mask);
      setPreviewPath(sample.path);
      setPreviewInput(sample.content);
    }
    setPreviewOutput(null);
    setPreviewConverted(null);
    setGrammarDirty(false);
    setNote(null);
    setRegistryList(listGrammarPresets());

    let cancelled = false;
    void formatLoadConfig()
      .then((cfg) => {
        if (cancelled) return;
        if (cfg.exists && cfg.toml.trim().length > 0) {
          const merged = mergeExternalFormatsToml(loaded, cfg.toml);
          setFormats(merged);
          saveFileFormats(merged);
          if (merged.length > loaded.length) {
            setNote(`Synced ${merged.length - loaded.length} external rule(s) from autocompare.formats.toml`);
          }
        }
        if (Array.isArray(cfg.formats) && cfg.formats.length > 0) {
          const sorted = [...cfg.formats].sort(
            (a, b) => b.priority - a.priority || a.id.localeCompare(b.id),
          );
          setRegisteredConverters(sorted);
        } else {
          setRegisteredConverters(FALLBACK_FORMAT_CONVERTERS);
        }
      })
      .catch(() => {
        if (!cancelled) void refreshConverters(false);
      });

    void settingsGet()
      .then((s) => {
        if (cancelled) return;
        const incoming =
          s.grammar_presets && s.grammar_presets.length > 0
            ? [...s.grammar_presets]
            : BUILTIN_GRAMMAR_PRESETS.map((b) => descriptorToSettingsPreset(b));
        setGrammarPresets(incoming);
        hydrateClientGrammarFromSettings({ grammar_presets: incoming });
        setRegistryList(listGrammarPresets());
      })
      .catch(() => undefined);

    return () => {
      cancelled = true;
    };
  }, [open, refreshConverters]);

  useEffect(() => {
    const refresh = (): void => setRegistryList(listGrammarPresets());
    window.addEventListener(GRAMMAR_REGISTRY_UPDATED_EVENT, refresh);
    return () => window.removeEventListener(GRAMMAR_REGISTRY_UPDATED_EVENT, refresh);
  }, []);

  const availableGrammars = useMemo<GrammarPluginDescriptor[]>(() => {
    const byId = new Map<string, GrammarPluginDescriptor>();
    for (const desc of registryList) {
      byId.set(desc.id.toLowerCase(), desc);
    }
    for (const preset of grammarPresets) {
      const id = preset.name.trim().toLowerCase();
      if (!id) continue;
      byId.set(id, settingsPresetToDescriptor(preset));
    }
    return Array.from(byId.values()).sort((a, b) => a.id.localeCompare(b.id));
  }, [registryList, grammarPresets]);

  const selected = formats.find((f) => f.id === selectedId) ?? formats[0];
  const selectedIdx = formats.findIndex((f) => f.id === selected?.id);

  const selectFormatItem = (fmt: FileFormatEntry): void => {
    setSelectedId(fmt.id);
    const sample = defaultSampleForMask(fmt.mask);
    setPreviewPath(sample.path);
    setPreviewInput(sample.content);
    setPreviewOutput(null);
    setPreviewConverted(null);
  };

  const handleRunPreview = async (): Promise<void> => {
    const targetPath = previewPath.trim() || "sample.json";
    setPreviewRunning(true);
    try {
      const res = await formatConvert(targetPath, previewInput);
      setPreviewOutput(res.content);
      setPreviewConverted(res.converted);
      setNote(
        res.converted
          ? `Converted '${targetPath}' via FormatPluginRegistry`
          : `No matching converter changed '${targetPath}' (pass-through)`,
      );
    } catch (err) {
      setNote(err instanceof Error ? err.message : String(err));
    } finally {
      setPreviewRunning(false);
    }
  };

  const activeGrammarId = selected?.grammarPreset?.trim().toLowerCase() || "";
  const linkedGrammar = useMemo<GrammarPluginDescriptor | undefined>(() => {
    if (!activeGrammarId || activeGrammarId === "auto") return undefined;
    return availableGrammars.find((g) => g.id.toLowerCase() === activeGrammarId);
  }, [activeGrammarId, availableGrammars]);

  const updateSelected = (patch: Partial<FileFormatEntry>): void => {
    if (!selected) return;
    setFormats((prev) => prev.map((f) => (f.id === selected.id ? { ...f, ...patch } : f)));
  };

  const patchLinkedGrammar = (patch: {
    lineCommentPrefix?: string | null;
    blockCommentStart?: string | null;
    blockCommentEnd?: string | null;
    nestedBlocks?: boolean;
    ignoreCase?: boolean;
    keywordsRaw?: string;
  }): void => {
    if (!selected || !linkedGrammar) return;
    const primary = linkedGrammar.comments[0];
    const lineCommentPrefix =
      patch.lineCommentPrefix !== undefined
        ? patch.lineCommentPrefix
        : (primary?.linePrefix ?? null);
    const blockCommentStart =
      patch.blockCommentStart !== undefined
        ? patch.blockCommentStart
        : (primary?.blockStart ?? null);
    const blockCommentEnd =
      patch.blockCommentEnd !== undefined
        ? patch.blockCommentEnd
        : (primary?.blockEnd ?? null);

    // Allow partial typing in blockStart/blockEnd without throwing until both or neither are set
    const normalizedBlockStart = blockCommentStart?.trim() || null;
    const normalizedBlockEnd = blockCommentEnd?.trim() || null;
    const effectiveBlockStart =
      normalizedBlockStart && normalizedBlockEnd ? normalizedBlockStart : null;
    const effectiveBlockEnd =
      normalizedBlockStart && normalizedBlockEnd ? normalizedBlockEnd : null;

    const extsFromMask = extractExtensionsFromMask(selected.mask);
    const extensions =
      linkedGrammar.extensions.length > 0 ? linkedGrammar.extensions : extsFromMask;
    const keywords =
      patch.keywordsRaw !== undefined
        ? parseCommaOrSpaceList(patch.keywordsRaw, false)
        : linkedGrammar.keywords;

    try {
      const updatedList = upsertCustomGrammarPresetInList(grammarPresets, {
        id: linkedGrammar.id,
        title: linkedGrammar.title,
        extensions,
        lineCommentPrefix: lineCommentPrefix?.trim() || null,
        blockCommentStart: effectiveBlockStart,
        blockCommentEnd: effectiveBlockEnd,
        nestedBlocks: patch.nestedBlocks ?? primary?.nestedBlocks ?? false,
        ignoreCase: patch.ignoreCase ?? linkedGrammar.ignoreCase,
        keywords,
      });
      setGrammarPresets(updatedList);
      setGrammarDirty(true);
    } catch (err) {
      setNote(err instanceof Error ? err.message : String(err));
    }
  };

  const handleCreateLinkedGrammar = (): void => {
    if (!selected) return;
    const baseId = slugifyFormatId(selected.id.replace(/^custom-\d+$/, selected.name));
    const exts = extractExtensionsFromMask(selected.mask);
    const updatedList = upsertCustomGrammarPresetInList(grammarPresets, {
      id: baseId,
      title: selected.name,
      extensions: exts.length > 0 ? exts : ["custom"],
      lineCommentPrefix: "#",
      blockCommentStart: null,
      blockCommentEnd: null,
      nestedBlocks: false,
      ignoreCase: false,
      keywords: [],
    });
    setGrammarPresets(updatedList);
    setGrammarDirty(true);
    updateSelected({ grammarPreset: baseId });
    setNote(`Linked custom grammar '${baseId}'`);
  };

  const handleSyncCustomGrammars = (): void => {
    const synced = syncFormatsWithCustomGrammars(formats, grammarPresets);
    const added = synced.length - formats.length;
    setFormats(synced);
    setNote(
      added > 0
        ? `Added ${added} custom grammar format(s)`
        : "Formats are up to date with custom grammars",
    );
  };

  const addFormat = (): void => {
    const id = `custom-${Date.now()}`;
    const next: FileFormatEntry = {
      id,
      name: "Custom Format",
      mask: "*.custom",
      enabled: true,
      conversion: "none",
    };
    setFormats((prev) => [...prev, next]);
    selectFormatItem(next);
  };

  const removeSelected = (): void => {
    if (!selected || formats.length <= 1) return;
    const next = formats.filter((f) => f.id !== selected.id);
    const targetFmt = next[Math.max(0, selectedIdx - 1)] ?? next[0];
    setFormats(next);
    if (targetFmt) {
      selectFormatItem(targetFmt);
    }
  };

  const moveSelected = (delta: -1 | 1): void => {
    if (selectedIdx < 0) return;
    const target = selectedIdx + delta;
    if (target < 0 || target >= formats.length) return;
    setFormats((prev) => {
      const copy = [...prev];
      const [item] = copy.splice(selectedIdx, 1);
      if (item) copy.splice(target, 0, item);
      return copy;
    });
  };

  const handleCopyToml = (): void => {
    const toml = exportFormatsToToml(formats);
    void navigator.clipboard?.writeText(toml).then(
      () => setNote("Copied autocompare.formats.toml to clipboard"),
      () => setNote("Clipboard unavailable"),
    );
  };

  const persistAndHotReload = async (closeAfterSave: boolean): Promise<void> => {
    setSaving(true);
    try {
      const finalFormats = syncFormatsWithCustomGrammars(formats, grammarPresets);
      setFormats(finalFormats);
      saveFileFormats(finalFormats);
      const toml = exportFormatsToToml(finalFormats);
      const saved = await formatSaveConfig(toml);
      const sorted = [...saved.formats].sort(
        (a, b) => b.priority - a.priority || a.id.localeCompare(b.id),
      );
      setRegisteredConverters(sorted.length > 0 ? sorted : FALLBACK_FORMAT_CONVERTERS);
      if (grammarDirty) {
        const updated = await settingsSet({ grammar_presets: grammarPresets });
        hydrateClientGrammarFromSettings(updated);
        setGrammarDirty(false);
      }
      if (closeAfterSave) {
        onSaved?.(
          `Saved ${finalFormats.length} file formats (${saved.rulesSaved} active in autocompare.formats.toml)`,
        );
        onClose();
      } else {
        setNote(
          `Saved ${saved.rulesSaved} rule(s) to autocompare.formats.toml & hot-reloaded FormatPluginRegistry`,
        );
      }
    } catch (err) {
      setNote(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  return (
    <V2Modal
      open={open}
      title="File Formats"
      subtitle="Configure extension masks, FormatPluginRegistry converters, and GrammarRegistry presets"
      widthClass="max-w-3xl"
      onClose={onClose}
      footer={
        <div className="flex w-full items-center justify-between gap-2">
          <div className="flex flex-wrap items-center gap-2">
            <button
              type="button"
              onClick={() => {
                const defaults = [...DEFAULT_FILE_FORMATS];
                const defaultGrammars = BUILTIN_GRAMMAR_PRESETS.map((b) =>
                  descriptorToSettingsPreset(b),
                );
                setFormats(defaults);
                if (defaults[0]) selectFormatItem(defaults[0]);
                setGrammarPresets(defaultGrammars);
                setGrammarDirty(true);
                setNote("Restored factory default formats & grammars");
              }}
              className="v2-btn"
            >
              Factory Defaults
            </button>
            <button
              type="button"
              data-testid="v2/file-formats-sync-grammars"
              onClick={handleSyncCustomGrammars}
              className="v2-btn"
            >
              <RefreshCw size={11} />
              Sync Grammars
            </button>
            <button type="button" onClick={handleCopyToml} className="v2-btn">
              <Copy size={11} />
              Copy formats.toml
            </button>
            <button
              type="button"
              data-testid="v2/file-formats-save-config"
              disabled={saving}
              onClick={() => void persistAndHotReload(false)}
              className="v2-btn"
            >
              <RefreshCw size={11} className={saving ? "animate-spin" : ""} />
              Save &amp; Hot-Reload
            </button>
            {note ? <span data-testid="v2/file-formats-note" className="text-[11px] text-[var(--v2-accent)]">{note}</span> : null}
          </div>
          <div className="flex items-center gap-2">
            <button type="button" onClick={onClose} className="v2-btn">
              Cancel
            </button>
            <button
              type="button"
              data-testid="v2/file-formats-save"
              disabled={saving}
              onClick={() => void persistAndHotReload(true)}
              className="v2-btn v2-btn-primary"
            >
              {saving ? "Saving…" : "Save"}
            </button>
          </div>
        </div>
      }
    >
      <div
        data-testid="v2/file-formats-modal"
        className="grid h-[450px] grid-cols-[240px_1fr] gap-3 text-[12px]"
      >
        {/* Left List: Name | Mask */}
        <div className="flex min-h-0 flex-col overflow-hidden rounded-xl border border-[var(--v2-border)] bg-[var(--v2-bg)]/70">
          <div className="grid grid-cols-[20px_1fr_76px] border-b border-[var(--v2-border)] px-2 py-1 text-[10.5px] font-semibold text-[var(--v2-fg-muted)]">
            <span />
            <span>Name</span>
            <span>Mask</span>
          </div>
          <div className="min-h-0 flex-1 overflow-y-auto">
            {formats.map((fmt) => {
              const active = fmt.id === selected?.id;
              return (
                <div
                  key={fmt.id}
                  onClick={() => selectFormatItem(fmt)}
                  className={`grid cursor-pointer grid-cols-[20px_1fr_76px] items-center gap-1 px-2 py-1 text-[11.5px] ${
                    active
                      ? "bg-[var(--v2-accent-soft)] text-[var(--v2-accent)] font-medium"
                      : "hover:bg-[var(--v2-btn-hover)]"
                  }`}
                >
                  <input
                    type="checkbox"
                    aria-label={`Enable ${fmt.name}`}
                    checked={fmt.enabled}
                    onClick={(e) => e.stopPropagation()}
                    onChange={(e) =>
                      setFormats((prev) =>
                        prev.map((x) =>
                          x.id === fmt.id ? { ...x, enabled: e.target.checked } : x,
                        ),
                      )
                    }
                    className="accent-[var(--v2-accent)]"
                  />
                  <span className="flex items-center gap-1 truncate">
                    <FileCode size={11} className="shrink-0 opacity-70" />
                    <span className="truncate">{fmt.name}</span>
                  </span>
                  <span className="v2-mono truncate text-[10.5px] text-[var(--v2-fg-muted)]">
                    {fmt.mask}
                  </span>
                </div>
              );
            })}
          </div>
          <div className="flex items-center gap-1 border-t border-[var(--v2-border)] p-1.5">
            <button
              type="button"
              title="Add format"
              onClick={addFormat}
              className="v2-btn h-[22px] px-1.5"
            >
              <Plus size={12} />
            </button>
            <button
              type="button"
              title="Remove format"
              onClick={removeSelected}
              className="v2-btn h-[22px] px-1.5"
            >
              <Minus size={12} />
            </button>
            <button
              type="button"
              title="Move up"
              onClick={() => moveSelected(-1)}
              className="v2-btn h-[22px] px-1.5"
            >
              <ArrowUp size={12} />
            </button>
            <button
              type="button"
              title="Move down"
              onClick={() => moveSelected(1)}
              className="v2-btn h-[22px] px-1.5"
            >
              <ArrowDown size={12} />
            </button>
          </div>
        </div>

        {/* Right Pane: Conversion + Grammar Preset + Live FormatPluginRegistry Preview */}
        {selected ? (
          <div className="flex min-h-0 flex-col gap-2.5 overflow-y-auto rounded-xl border border-[var(--v2-border)] bg-[var(--v2-surface)] p-3.5">
            <div className="grid grid-cols-2 gap-2">
              <label className="block">
                <span className="mb-1 block text-[11px] font-medium text-[var(--v2-fg-muted)]">
                  Format Name
                </span>
                <input
                  type="text"
                  value={selected.name}
                  onChange={(e) => updateSelected({ name: e.target.value })}
                  className="v2-input w-full"
                />
              </label>
              <label className="block">
                <span className="mb-1 block text-[11px] font-medium text-[var(--v2-fg-muted)]">
                  File Mask (semicolon-separated)
                </span>
                <input
                  type="text"
                  value={selected.mask}
                  onChange={(e) => updateSelected({ mask: e.target.value })}
                  className="v2-input v2-mono w-full"
                />
              </label>
            </div>

            <div className="grid grid-cols-2 gap-2">
              <label className="block">
                <span className="mb-1 block text-[11px] font-medium text-[var(--v2-fg-muted)]">
                  Conversion Pipeline
                </span>
                <select
                  value={selected.conversion}
                  onChange={(e) =>
                    updateSelected({ conversion: e.target.value as ConversionKind })
                  }
                  className="v2-input w-full"
                >
                  <option value="none">None (Raw text/bytes)</option>
                  <option value="canonical_json">Canonical JSON (Sorted keys)</option>
                  <option value="normalize_eol">Normalize EOL (CRLF to LF)</option>
                  <option value="external">External Converter (stdin to stdout)</option>
                </select>
              </label>

              <label className="block">
                <span className="mb-1 flex items-center justify-between text-[11px] font-medium text-[var(--v2-fg-muted)]">
                  <span>Grammar Preset</span>
                  {!linkedGrammar ? (
                    <button
                      type="button"
                      onClick={handleCreateLinkedGrammar}
                      className="text-[10.5px] font-semibold text-[var(--v2-accent)] hover:underline"
                    >
                      + Custom Grammar
                    </button>
                  ) : null}
                </span>
                <select
                  data-testid="v2/file-formats-grammar"
                  value={selected.grammarPreset ?? ""}
                  onChange={(e) =>
                    updateSelected({
                      grammarPreset: e.target.value || undefined,
                    })
                  }
                  className="v2-input w-full"
                >
                  <option value="">Auto-detect from file extension</option>
                  {availableGrammars.map((g) => (
                    <option key={g.id} value={g.id}>
                      {g.title} ({g.id})
                    </option>
                  ))}
                </select>
              </label>
            </div>

            {selected.conversion === "external" ? (
              <div className="grid grid-cols-2 gap-2">
                <label className="block">
                  <span className="mb-1 block text-[11px] font-medium text-[var(--v2-fg-muted)]">
                    Loading Executable
                  </span>
                  <input
                    type="text"
                    value={selected.externalProgram ?? ""}
                    onChange={(e) => updateSelected({ externalProgram: e.target.value })}
                    placeholder="e.g. pdftotext"
                    className="v2-input v2-mono w-full"
                  />
                </label>
                <label className="block">
                  <span className="mb-1 block text-[11px] font-medium text-[var(--v2-fg-muted)]">
                    Arguments
                  </span>
                  <input
                    type="text"
                    value={selected.externalArgs ?? ""}
                    onChange={(e) => updateSelected({ externalArgs: e.target.value })}
                    placeholder="e.g. - -"
                    className="v2-input v2-mono w-full"
                  />
                </label>
              </div>
            ) : null}

            {linkedGrammar && linkedGrammar.id !== "default" ? (
              <div
                data-testid="v2/file-formats-grammar-rules"
                className="rounded-lg border border-[var(--v2-border)] bg-[var(--v2-bg)]/60 p-2.5"
              >
                <div className="mb-1.5 flex items-center justify-between">
                  <span className="text-[11px] font-semibold text-[var(--v2-fg)]">
                    Grammar Rules ({linkedGrammar.title})
                  </span>
                  <div className="flex items-center gap-3 text-[10.5px] text-[var(--v2-fg-muted)]">
                    <label className="flex items-center gap-1">
                      <input
                        type="checkbox"
                        checked={linkedGrammar.comments[0]?.nestedBlocks === true}
                        onChange={(e) =>
                          patchLinkedGrammar({ nestedBlocks: e.target.checked })
                        }
                        className="accent-[var(--v2-accent)]"
                      />
                      Nested blocks
                    </label>
                    <label className="flex items-center gap-1">
                      <input
                        type="checkbox"
                        checked={linkedGrammar.ignoreCase}
                        onChange={(e) =>
                          patchLinkedGrammar({ ignoreCase: e.target.checked })
                        }
                        className="accent-[var(--v2-accent)]"
                      />
                      Ignore case
                    </label>
                  </div>
                </div>
                <div className="grid grid-cols-3 gap-1.5">
                  <input
                    type="text"
                    aria-label="Grammar line comment prefix"
                    placeholder="Line (e.g. //)"
                    value={linkedGrammar.comments[0]?.linePrefix ?? ""}
                    onChange={(e) =>
                      patchLinkedGrammar({ lineCommentPrefix: e.target.value })
                    }
                    className="v2-input v2-mono text-[11px]"
                  />
                  <input
                    type="text"
                    aria-label="Grammar block comment start"
                    placeholder="Block start (/*)"
                    value={linkedGrammar.comments[0]?.blockStart ?? ""}
                    onChange={(e) =>
                      patchLinkedGrammar({ blockCommentStart: e.target.value })
                    }
                    className="v2-input v2-mono text-[11px]"
                  />
                  <input
                    type="text"
                    aria-label="Grammar block comment end"
                    placeholder="Block end (*/)"
                    value={linkedGrammar.comments[0]?.blockEnd ?? ""}
                    onChange={(e) =>
                      patchLinkedGrammar({ blockCommentEnd: e.target.value })
                    }
                    className="v2-input v2-mono text-[11px]"
                  />
                </div>
                <input
                  type="text"
                  aria-label="Grammar keywords"
                  placeholder="Keywords (comma-separated, e.g. fn, let, pub)"
                  value={linkedGrammar.keywords.join(", ")}
                  onChange={(e) => patchLinkedGrammar({ keywordsRaw: e.target.value })}
                  className="v2-input v2-mono mt-1.5 w-full text-[11px]"
                />
              </div>
            ) : null}

            <label className="flex items-center gap-2 text-[11.5px] text-[var(--v2-fg)]">
              <input
                type="checkbox"
                checked={selected.disableEditing === true}
                onChange={(e) => updateSelected({ disableEditing: e.target.checked })}
                className="accent-[var(--v2-accent)]"
              />
              Disable inline editing for converted output (read-only safety)
            </label>

            {/* Registered FormatPluginRegistry Providers (format_list IPC) */}
            <div
              data-testid="v2/file-formats-registry-list"
              className="rounded-lg border border-[var(--v2-border)] bg-[var(--v2-bg)]/60 p-2.5"
            >
              <div className="mb-1.5 flex items-center justify-between gap-2">
                <span className="text-[11px] font-semibold text-[var(--v2-fg)]">
                  Registered <code className="v2-mono">FormatPluginRegistry</code> Providers ({registeredConverters.length})
                </span>
                <button
                  type="button"
                  data-testid="v2/file-formats-refresh-registry"
                  disabled={loadingConverters}
                  onClick={() => void refreshConverters(true)}
                  className="v2-btn h-[20px] px-1.5 text-[10px]"
                >
                  <RefreshCw size={10} />
                  {loadingConverters ? "Refreshing…" : "Refresh"}
                </button>
              </div>
              <div className="flex flex-col gap-1">
                {registeredConverters.map((conv) => (
                  <div
                    key={conv.id}
                    data-testid={`v2/file-formats-provider-${conv.id}`}
                    className="flex flex-wrap items-center justify-between gap-1.5 rounded border border-[var(--v2-border)] bg-[var(--v2-surface)] px-2 py-1 text-[10.5px]"
                  >
                    <div className="flex items-center gap-1.5">
                      <span className="font-medium text-[var(--v2-fg)]">{conv.name}</span>
                      <span className="v2-mono text-[var(--v2-fg-muted)]">({conv.id})</span>
                      <span className="v2-mono rounded bg-[var(--v2-accent-soft)] px-1 py-0.5 text-[9.5px] text-[var(--v2-accent)]">
                        {conv.kind}
                      </span>
                    </div>
                    <div className="v2-mono flex items-center gap-1.5 text-[10px] text-[var(--v2-fg-muted)]">
                      <span>
                        {conv.extensions.length > 0
                          ? conv.extensions.map((ext) => `*.${ext.replace(/^\./, "")}`).join("; ")
                          : "*.*"}
                      </span>
                      {conv.grammarPreset ? <span>· grammar:{conv.grammarPreset}</span> : null}
                      <span>· {conv.readOnly ? "Read-Only" : "Editable"}</span>
                      <span>· prio:{conv.priority}</span>
                    </div>
                  </div>
                ))}
              </div>
            </div>

            {/* Live format_convert Preview Panel */}
            <div
              data-testid="v2/file-formats-preview-panel"
              className="rounded-lg border border-[var(--v2-border)] bg-[var(--v2-bg)]/60 p-2.5"
            >
              <div className="mb-1.5 flex flex-wrap items-center justify-between gap-2">
                <span className="text-[11px] font-semibold text-[var(--v2-fg)]">
                  Live <code className="v2-mono">format_convert</code> Preview
                </span>
                <div className="flex items-center gap-1.5">
                  {previewConverted !== null ? (
                    <span
                      data-testid="v2/file-formats-preview-status"
                      className={`rounded px-1.5 py-0.5 text-[10px] font-medium ${
                        previewConverted
                          ? "bg-[var(--v2-accent-soft)] text-[var(--v2-accent)]"
                          : "bg-[var(--v2-surface)] text-[var(--v2-fg-muted)]"
                      }`}
                    >
                      {previewConverted ? "Converted" : "Pass-through"}
                    </span>
                  ) : null}
                  <input
                    type="text"
                    aria-label="Preview virtual file path"
                    data-testid="v2/file-formats-preview-path"
                    value={previewPath}
                    onChange={(e) => setPreviewPath(e.target.value)}
                    placeholder="sample.json"
                    className="v2-input v2-mono h-[22px] w-32 px-1.5 text-[10.5px]"
                  />
                  <button
                    type="button"
                    data-testid="v2/file-formats-preview-run"
                    disabled={previewRunning}
                    onClick={() => void handleRunPreview()}
                    className="v2-btn v2-btn-primary h-[22px] px-2 text-[10.5px]"
                  >
                    <Play size={10} />
                    {previewRunning ? "Running…" : "Convert"}
                  </button>
                </div>
              </div>

              <div className="grid grid-cols-2 gap-2">
                <textarea
                  aria-label="Preview sample input"
                  data-testid="v2/file-formats-preview-input"
                  rows={3}
                  value={previewInput}
                  onChange={(e) => setPreviewInput(e.target.value)}
                  className="v2-input v2-mono w-full resize-none p-1.5 text-[10.5px] leading-snug"
                />
                <textarea
                  aria-label="Preview converted output"
                  data-testid="v2/file-formats-preview-output"
                  readOnly
                  rows={3}
                  value={previewOutput ?? ""}
                  placeholder="Click Convert to preview FormatPluginRegistry output…"
                  className="v2-input v2-mono w-full resize-none bg-[var(--v2-surface)] p-1.5 text-[10.5px] leading-snug text-[var(--v2-fg-secondary)]"
                />
              </div>
            </div>

            <p className="mt-auto text-[11px] text-[var(--v2-fg-muted)]">
              Declarative rules export to <code className="v2-mono">autocompare.formats.toml</code> and sync with <code className="v2-mono">FormatPluginRegistry</code> &amp; <code className="v2-mono">GrammarRegistry</code>.
            </p>
          </div>
        ) : null}
      </div>
    </V2Modal>
  );
}
