import React, { useEffect, useMemo, useState } from "react";
import { Code2, Download, ExternalLink, Plus, RefreshCw, RotateCcw, Trash2 } from "lucide-react";
import {
  BUILTIN_GRAMMAR_PRESETS,
  descriptorToSettingsPreset,
  getGrammarPreset,
  hydrateClientGrammarFromSettings,
  listGrammarPresets,
  parseCommaOrSpaceList,
  removeCustomGrammarPresetFromList,
  upsertCustomGrammarPresetInList,
  type GrammarPluginDescriptor,
  type SettingsGrammarPresetLike,
} from "../../ipc/grammars";
import { settingsGet, settingsSet } from "../../ipc/session";
import type { AppSettings } from "../../ipc/session";
import { checkForAppUpdates, type UpdateCheckReport } from "../../ipc/updater.ts";
import { openExternalLink } from "../utils/externalLinks.ts";
import { loadDemoModePref, saveDemoModePref } from "../utils/homePrefs";
import { loadKeymapPreset, normalizeKeymapPreset, saveKeymapPreset } from "../utils/keymap";
import type { KeymapPreset } from "../utils/keymap";
import {
  isRestoreLastSessionEnabled,
  loadFileWatchMode,
  saveFileWatchMode,
  setRestoreLastSessionEnabled,
} from "../utils/sessionPrefs";
import type { FileWatchMode } from "../utils/sessionPrefs";
import { APP_VERSION } from "../version.ts";
import V2Modal from "./V2Modal";

export interface V2SettingsModalProps {
  readonly open: boolean;
  readonly theme: "light" | "dark";
  readonly onThemeChange: (theme: "light" | "dark") => void;
  readonly demoMode?: boolean;
  readonly onDemoModeChange?: (enabled: boolean) => void;
  readonly onClose: () => void;
}

export default function V2SettingsModal({
  open,
  theme,
  onThemeChange,
  demoMode,
  onDemoModeChange,
  onClose,
}: V2SettingsModalProps): React.JSX.Element {
  const [settings, setSettings] = useState<AppSettings | null>(null);
  const [fontSize, setFontSize] = useState(12);
  const [tabSize, setTabSize] = useState(4);
  const [loadDefaults, setLoadDefaults] = useState<boolean>(() => demoMode ?? loadDemoModePref());
  const [keymap, setKeymap] = useState<KeymapPreset>(() => loadKeymapPreset());
  const [fileWatchMode, setFileWatchMode] = useState<FileWatchMode>(() => loadFileWatchMode());
  const [showLineNos, setShowLineNos] = useState(true);
  const [autoSave, setAutoSave] = useState(false);
  const [restoreOnStartup, setRestoreOnStartup] = useState(() => isRestoreLastSessionEnabled());

  // GrammarRegistry preset selector & custom comment/keyword editor state
  const [grammarPresetName, setGrammarPresetName] = useState<string>("default");
  const [grammarPresets, setGrammarPresets] = useState<SettingsGrammarPresetLike[]>(() =>
    listGrammarPresets().map(descriptorToSettingsPreset),
  );
  const [registryList, setRegistryList] = useState<GrammarPluginDescriptor[]>(() =>
    listGrammarPresets(),
  );
  const [editorOpen, setEditorOpen] = useState(false);
  const [draftId, setDraftId] = useState("");
  const [draftExts, setDraftExts] = useState("");
  const [draftLineComment, setDraftLineComment] = useState("");
  const [draftBlockStart, setDraftBlockStart] = useState("");
  const [draftBlockEnd, setDraftBlockEnd] = useState("");
  const [draftNestedBlocks, setDraftNestedBlocks] = useState(false);
  const [draftIgnoreCase, setDraftIgnoreCase] = useState(false);
  const [draftKeywords, setDraftKeywords] = useState("");
  const [grammarNote, setGrammarNote] = useState<string | null>(null);

  const [saving, setSaving] = useState(false);
  const [checkingUpdate, setCheckingUpdate] = useState(false);
  const [updateReport, setUpdateReport] = useState<UpdateCheckReport | null>(null);
  const [updateNote, setUpdateNote] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);

  const populateEditorFromDescriptor = (desc: GrammarPluginDescriptor | undefined): void => {
    if (!desc || desc.id === "default") {
      setDraftId("");
      setDraftExts("");
      setDraftLineComment("//");
      setDraftBlockStart("/*");
      setDraftBlockEnd("*/");
      setDraftNestedBlocks(false);
      setDraftIgnoreCase(false);
      setDraftKeywords("");
      return;
    }
    const primary = desc.comments[0];
    setDraftId(desc.id);
    setDraftExts(desc.extensions.join(", "));
    setDraftLineComment(primary?.linePrefix ?? "");
    setDraftBlockStart(primary?.blockStart ?? "");
    setDraftBlockEnd(primary?.blockEnd ?? "");
    setDraftNestedBlocks(Boolean(primary?.nestedBlocks));
    setDraftIgnoreCase(desc.ignoreCase);
    setDraftKeywords(desc.keywords.join(", "));
  };

  useEffect(() => {
    if (!open) return;
    setNote(null);
    setUpdateNote(null);
    setUpdateReport(null);
    setCheckingUpdate(false);
    setGrammarNote(null);
    setEditorOpen(false);
    setFileWatchMode(loadFileWatchMode());
    setRestoreOnStartup(isRestoreLastSessionEnabled());
    void (async () => {
      try {
        const s = await settingsGet();
        setSettings(s);
        if (typeof s.font_size === "number") setFontSize(s.font_size);
        if (typeof s.tab_size === "number") setTabSize(s.tab_size);
        if (typeof s.keymap === "string") setKeymap(normalizeKeymapPreset(s.keymap));
        if (typeof s.show_line_numbers === "boolean") setShowLineNos(s.show_line_numbers);
        if (typeof s.auto_save === "boolean") setAutoSave(s.auto_save);
        const hydrated = hydrateClientGrammarFromSettings(s);
        setRegistryList(hydrated);
        const activeName = s.grammar_preset_name || "default";
        setGrammarPresetName(activeName);
        const seededPresets =
          s.grammar_presets && s.grammar_presets.length > 0
            ? [...s.grammar_presets]
            : hydrated.map(descriptorToSettingsPreset);
        setGrammarPresets(seededPresets);
        populateEditorFromDescriptor(getGrammarPreset(activeName));
      } catch {
        setRegistryList(listGrammarPresets());
      }
    })();
  }, [open]);

  const activeGrammarDesc = useMemo(
    () => registryList.find((d) => d.id === grammarPresetName) ?? getGrammarPreset(grammarPresetName),
    [registryList, grammarPresetName],
  );

  const isBuiltinDraftId = useMemo(
    () => BUILTIN_GRAMMAR_PRESETS.some((b) => b.id === draftId.trim().toLowerCase()),
    [draftId],
  );

  const handleSelectGrammar = (nextId: string): void => {
    setGrammarPresetName(nextId);
    setGrammarNote(null);
    if (editorOpen && nextId !== "default") {
      populateEditorFromDescriptor(getGrammarPreset(nextId));
    }
  };

  const handleStartNewPreset = (): void => {
    setEditorOpen(true);
    setGrammarNote(null);
    populateEditorFromDescriptor(undefined);
  };

  const handleOpenEditCurrent = (): void => {
    setEditorOpen((prev) => {
      const next = !prev;
      if (next) {
        const target =
          grammarPresetName !== "default"
            ? getGrammarPreset(grammarPresetName)
            : getGrammarPreset("rust");
        populateEditorFromDescriptor(target);
      }
      return next;
    });
    setGrammarNote(null);
  };

  const buildPresetsWithPendingDraft = (): {
    presets: SettingsGrammarPresetLike[];
    selectedName: string;
  } => {
    if (!editorOpen || !draftId.trim()) {
      return { presets: grammarPresets, selectedName: grammarPresetName };
    }
    const nextPresets = upsertCustomGrammarPresetInList(grammarPresets, {
      id: draftId,
      extensions: parseCommaOrSpaceList(draftExts, true),
      lineCommentPrefix: draftLineComment.trim() || null,
      blockCommentStart: draftBlockStart.trim() || null,
      blockCommentEnd: draftBlockEnd.trim() || null,
      nestedBlocks: draftNestedBlocks,
      ignoreCase: draftIgnoreCase,
      keywords: parseCommaOrSpaceList(draftKeywords, false),
    });
    return { presets: nextPresets, selectedName: draftId.trim().toLowerCase() };
  };

  const handleApplyDraftPreset = (): void => {
    setNote(null);
    try {
      const { presets: nextPresets, selectedName } = buildPresetsWithPendingDraft();
      if (selectedName === grammarPresetName && !draftId.trim()) {
        setNote("Enter a preset ID (for example: lua or zig).");
        return;
      }
      setGrammarPresets(nextPresets);
      setGrammarPresetName(selectedName);
      const refreshed = hydrateClientGrammarFromSettings({ grammar_presets: nextPresets });
      setRegistryList(refreshed);
      setGrammarNote(`Updated preset '${selectedName}' in GrammarRegistry`);
    } catch (e) {
      setNote(e instanceof Error ? e.message : String(e));
    }
  };

  const handleRemoveOrResetPreset = (): void => {
    const targetId = draftId.trim().toLowerCase();
    if (!targetId || targetId === "default") return;
    const nextPresets = removeCustomGrammarPresetFromList(grammarPresets, targetId);
    setGrammarPresets(nextPresets);
    const refreshed = hydrateClientGrammarFromSettings({ grammar_presets: nextPresets });
    setRegistryList(refreshed);
    if (!isBuiltinDraftId && grammarPresetName === targetId) {
      setGrammarPresetName("default");
    }
    populateEditorFromDescriptor(getGrammarPreset(isBuiltinDraftId ? targetId : "default"));
    setGrammarNote(
      isBuiltinDraftId
        ? `Restored built-in defaults for '${targetId}'`
        : `Removed custom preset '${targetId}'`,
    );
  };

  const handleCheckUpdates = (): void => {
    setCheckingUpdate(true);
    setUpdateNote(null);
    setUpdateReport(null);
    void (async () => {
      try {
        const rep = await checkForAppUpdates();
        setUpdateReport(rep);
        if (rep.updateAvailable) {
          setUpdateNote(
            `AutoCompare v${rep.latestVersion} is available for ${rep.platform}${rep.sha256 ? ` (SHA-256: ${rep.sha256.slice(0, 12)}…)` : ""}.`,
          );
        } else {
          setUpdateNote(`You're up to date on AutoCompare v${rep.currentVersion} (latest: v${rep.latestVersion}).`);
        }
      } catch (e) {
        const msg = e instanceof Error ? e.message : String(e);
        setUpdateNote(`Update check failed: ${msg}`);
      } finally {
        setCheckingUpdate(false);
      }
    })();
  };

  const handleSave = async (): Promise<void> => {
    setSaving(true);
    setNote(null);
    try {
      const { presets: finalPresets, selectedName } = buildPresetsWithPendingDraft();
      setRestoreLastSessionEnabled(restoreOnStartup);
      saveDemoModePref(loadDefaults);
      onDemoModeChange?.(loadDefaults);
      saveKeymapPreset(keymap);
      saveFileWatchMode(fileWatchMode);
      const updated = await settingsSet({
        theme,
        keymap,
        grammar_preset_name: selectedName,
        grammar_presets: finalPresets,
        font_size: fontSize,
        tab_size: tabSize,
        show_line_numbers: showLineNos,
        auto_save: autoSave,
      });
      hydrateClientGrammarFromSettings(updated);
      document.documentElement.style.setProperty("--v2-code-font-size", `${fontSize}px`);
      onClose();
    } catch (e) {
      setNote(e instanceof Error ? e.message : String(e));
    } finally {
      setSaving(false);
    }
  };

  return (
    <V2Modal
      open={open}
      title="Preferences"
      subtitle="Persisted via Rust settings_set IPC & GrammarRegistry"
      widthClass="max-w-lg"
      onClose={onClose}
      footer={
        <>
          <button type="button" onClick={onClose} className="v2-btn">
            Cancel
          </button>
          <button
            type="button"
            disabled={saving}
            onClick={() => void handleSave()}
            className="v2-btn v2-btn-primary"
          >
            {saving ? "Saving…" : "Save Preferences"}
          </button>
        </>
      }
    >
      <div className="space-y-3.5 text-[12px]">
        <div className="flex items-center justify-between">
          <span className="font-medium text-[var(--v2-fg)]">Appearance</span>
          <div className="inline-flex rounded-xl border border-[var(--v2-border)] bg-[var(--v2-bg)] p-0.5">
            {(["light", "dark"] as const).map((t) => (
              <button
                key={t}
                type="button"
                onClick={() => onThemeChange(t)}
                className={`h-7 rounded-lg px-3 text-[11.5px] font-medium capitalize transition-colors ${
                  theme === t
                    ? "bg-[var(--v2-accent-fill)] text-[var(--v2-accent-fg)] shadow-sm"
                    : "text-[var(--v2-fg-muted)] hover:text-[var(--v2-fg)]"
                }`}
              >
                {t}
              </button>
            ))}
          </div>
        </div>

        <div className="flex items-center justify-between gap-3">
          <span className="font-medium text-[var(--v2-fg)]">Keymap Preset</span>
          <select
            aria-label="Keymap Preset"
            value={keymap}
            onChange={(e) => setKeymap(normalizeKeymapPreset(e.target.value))}
            className="v2-input h-[26px] w-52 px-2 text-[11.5px]"
          >
            <option value="default">Default (AutoCompare)</option>
            <option value="bc">Beyond Compare (F7/Shift+F7)</option>
            <option value="vim">Vim (j/k, /, l/h)</option>
            <option value="emacs">Emacs (Ctrl+N/P, Ctrl+S)</option>
          </select>
        </div>

        {/* GrammarRegistry Preset Selector + Custom Comment/Keyword Editor */}
        <div className="rounded-xl border border-[var(--v2-border)] bg-[var(--v2-surface-subtle)] p-2.5 space-y-2.5">
          <div className="flex items-center justify-between gap-2">
            <div className="flex items-center gap-1.5">
              <Code2 size={13} className="text-[var(--v2-accent)]" />
              <span className="font-medium text-[var(--v2-fg)]">Grammar Preset</span>
            </div>
            <div className="flex items-center gap-1.5">
              <select
                aria-label="Default Grammar Preset"
                data-testid="v2/settings-grammar-select"
                value={grammarPresetName}
                onChange={(e) => handleSelectGrammar(e.target.value)}
                className="v2-input h-[26px] w-44 px-2 text-[11.5px]"
              >
                <option value="default">Auto-detect (by extension)</option>
                {registryList
                  .filter((d) => d.id !== "default")
                  .map((d) => (
                    <option key={d.id} value={d.id}>
                      {d.title} ({d.extensions.length > 0 ? `.${d.extensions[0]}` : d.id})
                    </option>
                  ))}
              </select>
              <button
                type="button"
                data-testid="v2/settings-grammar-edit"
                onClick={handleOpenEditCurrent}
                className="v2-btn h-[26px] px-2 text-[11px]"
              >
                {editorOpen ? "Hide" : "Customize"}
              </button>
              <button
                type="button"
                data-testid="v2/settings-grammar-new"
                title="Create custom comment & keyword preset"
                onClick={handleStartNewPreset}
                className="v2-btn h-[26px] px-2 text-[11px]"
              >
                <Plus size={11} />
                New
              </button>
            </div>
          </div>

          {activeGrammarDesc && activeGrammarDesc.id !== "default" ? (
            <div className="v2-mono flex flex-wrap items-center gap-2 text-[10.5px] text-[var(--v2-fg-muted)]">
              <span>
                exts:{" "}
                {activeGrammarDesc.extensions.length > 0
                  ? activeGrammarDesc.extensions.map((e) => `.${e}`).join(", ")
                  : "none"}
              </span>
              <span>·</span>
              <span>
                comments:{" "}
                {[
                  activeGrammarDesc.comments[0]?.linePrefix,
                  activeGrammarDesc.comments[0]?.blockStart &&
                  activeGrammarDesc.comments[0]?.blockEnd
                    ? `${activeGrammarDesc.comments[0].blockStart}…${activeGrammarDesc.comments[0].blockEnd}`
                    : null,
                ]
                  .filter(Boolean)
                  .join(" ") || "none"}
              </span>
              <span>·</span>
              <span>{activeGrammarDesc.keywords.length} keywords</span>
            </div>
          ) : null}

          {editorOpen ? (
            <div className="space-y-2 border-t border-[var(--v2-border-subtle)] pt-2.5">
              <div className="grid grid-cols-2 gap-2">
                <div>
                  <span className="mb-1 block text-[10.5px] text-[var(--v2-fg-muted)]">
                    Preset ID (e.g. lua, zig)
                  </span>
                  <input
                    type="text"
                    aria-label="Grammar Preset ID"
                    data-testid="v2/settings-grammar-id"
                    value={draftId}
                    onChange={(e) => setDraftId(e.target.value)}
                    placeholder="lua"
                    className="v2-input v2-mono h-[24px] w-full text-[11px]"
                  />
                </div>
                <div>
                  <span className="mb-1 block text-[10.5px] text-[var(--v2-fg-muted)]">
                    Extensions (comma-separated)
                  </span>
                  <input
                    type="text"
                    aria-label="Grammar Extensions"
                    data-testid="v2/settings-grammar-exts"
                    value={draftExts}
                    onChange={(e) => setDraftExts(e.target.value)}
                    placeholder="lua, luau"
                    className="v2-input v2-mono h-[24px] w-full text-[11px]"
                  />
                </div>
              </div>

              <div className="grid grid-cols-3 gap-2">
                <div>
                  <span className="mb-1 block text-[10.5px] text-[var(--v2-fg-muted)]">
                    Line Comment
                  </span>
                  <input
                    type="text"
                    aria-label="Line Comment Prefix"
                    data-testid="v2/settings-grammar-line-comment"
                    value={draftLineComment}
                    onChange={(e) => setDraftLineComment(e.target.value)}
                    placeholder="-- or //"
                    className="v2-input v2-mono h-[24px] w-full text-[11px]"
                  />
                </div>
                <div>
                  <span className="mb-1 block text-[10.5px] text-[var(--v2-fg-muted)]">
                    Block Start
                  </span>
                  <input
                    type="text"
                    aria-label="Block Comment Start"
                    data-testid="v2/settings-grammar-block-start"
                    value={draftBlockStart}
                    onChange={(e) => setDraftBlockStart(e.target.value)}
                    placeholder="/* or --[["
                    className="v2-input v2-mono h-[24px] w-full text-[11px]"
                  />
                </div>
                <div>
                  <span className="mb-1 block text-[10.5px] text-[var(--v2-fg-muted)]">
                    Block End
                  </span>
                  <input
                    type="text"
                    aria-label="Block Comment End"
                    data-testid="v2/settings-grammar-block-end"
                    value={draftBlockEnd}
                    onChange={(e) => setDraftBlockEnd(e.target.value)}
                    placeholder="*/ or ]]"
                    className="v2-input v2-mono h-[24px] w-full text-[11px]"
                  />
                </div>
              </div>

              <div>
                <span className="mb-1 block text-[10.5px] text-[var(--v2-fg-muted)]">
                  Keywords (comma or space separated)
                </span>
                <input
                  type="text"
                  aria-label="Grammar Keywords"
                  data-testid="v2/settings-grammar-keywords"
                  value={draftKeywords}
                  onChange={(e) => setDraftKeywords(e.target.value)}
                  placeholder="local, function, then, end, return"
                  className="v2-input v2-mono h-[24px] w-full text-[11px]"
                />
              </div>

              <div className="flex items-center justify-between gap-2 pt-0.5">
                <div className="flex items-center gap-3 text-[11px]">
                  <label className="flex cursor-pointer items-center gap-1.5">
                    <input
                      type="checkbox"
                      checked={draftNestedBlocks}
                      onChange={(e) => setDraftNestedBlocks(e.target.checked)}
                      className="accent-[var(--v2-accent)]"
                    />
                    <span>Nested blocks</span>
                  </label>
                  <label className="flex cursor-pointer items-center gap-1.5">
                    <input
                      type="checkbox"
                      checked={draftIgnoreCase}
                      onChange={(e) => setDraftIgnoreCase(e.target.checked)}
                      className="accent-[var(--v2-accent)]"
                    />
                    <span>Ignore keyword case</span>
                  </label>
                </div>

                <div className="flex items-center gap-1.5">
                  {draftId.trim() && draftId.trim().toLowerCase() !== "default" ? (
                    <button
                      type="button"
                      data-testid="v2/settings-grammar-remove"
                      onClick={handleRemoveOrResetPreset}
                      className="v2-btn h-[22px] px-2 text-[10.5px]"
                    >
                      {isBuiltinDraftId ? <RotateCcw size={10} /> : <Trash2 size={10} />}
                      {isBuiltinDraftId ? "Reset" : "Delete"}
                    </button>
                  ) : null}
                  <button
                    type="button"
                    data-testid="v2/settings-grammar-apply"
                    onClick={handleApplyDraftPreset}
                    className="v2-btn v2-btn-primary h-[22px] px-2.5 text-[10.5px]"
                  >
                    Apply Preset
                  </button>
                </div>
              </div>
            </div>
          ) : null}

          {grammarNote ? (
            <p className="text-[10.5px] text-[var(--v2-accent)]">{grammarNote}</p>
          ) : null}
        </div>

        <div className="flex items-center justify-between gap-3">
          <span className="font-medium text-[var(--v2-fg)]">External File Changes</span>
          <div className="inline-flex rounded-xl border border-[var(--v2-border)] bg-[var(--v2-bg)] p-0.5">
            {(
              [
                ["prompt", "Prompt"],
                ["auto", "Auto-reload"],
                ["off", "Off"],
              ] as const
            ).map(([m, label]) => (
              <button
                key={m}
                type="button"
                onClick={() => setFileWatchMode(m)}
                className={`h-7 rounded-lg px-2.5 text-[11px] font-medium transition-colors ${
                  fileWatchMode === m
                    ? "bg-[var(--v2-accent-fill)] text-[var(--v2-accent-fg)] shadow-sm"
                    : "text-[var(--v2-fg-muted)] hover:text-[var(--v2-fg)]"
                }`}
              >
                {label}
              </button>
            ))}
          </div>
        </div>

        <div className="grid grid-cols-2 gap-3">
          <div>
            <span className="mb-1 block text-[11px] text-[var(--v2-fg-muted)]">
              Code Font Size (px)
            </span>
            <input
              type="number"
              aria-label="Code Font Size (px)"
              min={10}
              max={18}
              value={fontSize}
              onChange={(e) => setFontSize(Number(e.target.value) || 12)}
              className="v2-input v2-mono w-full"
            />
          </div>
          <div>
            <span className="mb-1 block text-[11px] text-[var(--v2-fg-muted)]">Tab Width</span>
            <input
              type="number"
              aria-label="Tab Width"
              min={2}
              max={8}
              value={tabSize}
              onChange={(e) => setTabSize(Number(e.target.value) || 4)}
              className="v2-input v2-mono w-full"
            />
          </div>
        </div>

        <label className="flex cursor-pointer items-center gap-2">
          <input
            type="checkbox"
            checked={showLineNos}
            onChange={(e) => setShowLineNos(e.target.checked)}
            className="accent-[var(--v2-accent)]"
          />
          <span>Show line numbers by default</span>
        </label>

        <label className="flex cursor-pointer items-center gap-2">
          <input
            type="checkbox"
            checked={autoSave}
            onChange={(e) => setAutoSave(e.target.checked)}
            className="accent-[var(--v2-accent)]"
          />
          <span>Auto-save edited panes</span>
        </label>

        <label className="flex cursor-pointer items-center gap-2">
          <input
            type="checkbox"
            checked={restoreOnStartup}
            onChange={(e) => setRestoreOnStartup(e.target.checked)}
            className="accent-[var(--v2-accent)]"
          />
          <span>Restore last comparison tab on startup</span>
        </label>

        <label className="flex cursor-pointer items-center gap-2">
          <input
            type="checkbox"
            checked={loadDefaults}
            onChange={(e) => setLoadDefaults(e.target.checked)}
            className="accent-[var(--v2-accent)]"
          />
          <span>Load sessions with defaults</span>
        </label>

        <div className="flex items-center justify-between rounded-xl border border-[var(--v2-border)] bg-[var(--v2-bg)] px-3 py-2.5">
          <div className="text-[11px] text-[var(--v2-fg-muted)]">
            Grammar:{" "}
            <strong className="text-[var(--v2-fg)]">
              {grammarPresetName || settings?.grammar_preset_name || "default"}
            </strong>{" "}
            · <span>{registryList.length} presets</span> · <span>v{APP_VERSION}</span>
          </div>
          <button
            type="button"
            data-testid="v2/settings-check-updates"
            disabled={checkingUpdate}
            onClick={handleCheckUpdates}
            className="v2-btn h-[21px] px-2 text-[10.5px]"
          >
            <RefreshCw size={10} className={checkingUpdate ? "animate-spin" : ""} />
            {checkingUpdate ? "Checking…" : "Check for Updates"}
          </button>
        </div>

        {updateNote ? (
          <div
            data-testid="v2/settings-update-status"
            className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-[var(--v2-border-subtle)] bg-[var(--v2-surface-subtle)] px-2.5 py-2 text-[11px] text-[var(--v2-fg-secondary)]"
          >
            <span>{updateNote}</span>
            {updateReport?.updateAvailable ? (
              <div className="flex items-center gap-1.5">
                {updateReport.downloadUrl ? (
                  <a
                    href={updateReport.downloadUrl}
                    target="_blank"
                    rel="noopener noreferrer"
                    data-testid="v2/settings-download-update"
                    onClick={(e) => {
                      openExternalLink(updateReport.downloadUrl, e);
                    }}
                    className="v2-btn v2-btn-primary inline-flex h-[22px] items-center gap-1 px-2 text-[10.5px]"
                  >
                    <Download size={10.5} />
                    Download v{updateReport.latestVersion}
                  </a>
                ) : null}
                <a
                  href={updateReport.releaseUrl}
                  target="_blank"
                  rel="noopener noreferrer"
                  onClick={(e) => {
                    openExternalLink(updateReport.releaseUrl, e);
                  }}
                  className="v2-btn inline-flex h-[22px] items-center gap-1 px-2 text-[10.5px]"
                >
                  <ExternalLink size={10} />
                  Release Notes
                </a>
              </div>
            ) : null}
          </div>
        ) : null}

        {note ? (
          <p className="text-[11px]" style={{ color: "var(--v2-del-fg)" }}>
            {note}
          </p>
        ) : null}
      </div>
    </V2Modal>
  );
}
