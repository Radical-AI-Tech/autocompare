import React, { Suspense, lazy, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { CircleHelp, Command, Download, ExternalLink, Home, Moon, Pin, PinOff, Plus, Settings, Sun, X } from "lucide-react";
import V2CommandPalette, { type PaletteCommand } from "./components/V2CommandPalette";
import V2MenuBar from "./components/V2MenuBar";
import V2Toolbar from "./components/V2Toolbar";
import { isClosableTab, useTabs } from "./hooks/useTabs";
import { useV2Shortcuts } from "./hooks/useV2Shortcuts";
import V2Home from "./views/V2Home";
import { invoke } from "../ipc/client";
import {
  BUILTIN_GRAMMAR_PRESETS,
  descriptorToSettingsPreset,
  hydrateClientGrammarFromSettings,
  syncGrammarPresetsFromBackend,
} from "../ipc/grammars";
import { settingsGet, settingsSet } from "../ipc/session";
import { formatSaveConfig } from "../ipc/vfsAndFormats";
import { computeNativeMenuEnabledMap, type PaneOrientation } from "./menus/menuSchema";
import { registerBuiltinComparators } from "./plugins/builtins";
import { getComparator, listComparators } from "./plugins/registry";
import {
  DEFAULT_FILE_FORMATS,
  DEFAULT_VFS_PROFILES,
  exportFormatsToToml,
  exportSettingsBundleJson,
  loadFileFormats,
  loadVfsProfiles,
  parseSettingsBundleJson,
  saveFileFormats,
  saveVfsProfiles,
  syncFormatsWithCustomGrammars,
} from "./utils/formatsAndProfiles";
import { GITHUB_REPO_URL, openExternalLink } from "./utils/externalLinks.ts";
import { loadDemoModePref } from "./utils/homePrefs";
import { PREFS_HYDRATED_EVENT, hydratePrefsFromBackend } from "./utils/prefsStoreBridge";
import type { V2StatusInfo, V2ViewCommands } from "./types";
import { APP_VERSION } from "./version.ts";

// Register all built-in + litmus comparator plugins into the Comparator Seam
registerBuiltinComparators();

const V2Modal = lazy(() => import("./components/V2Modal"));
const V2ConfirmModal = lazy(() => import("./components/V2ConfirmModal"));
const V2SessionManagerModal = lazy(() => import("./components/V2SessionManagerModal"));
const V2SettingsModal = lazy(() => import("./components/V2SettingsModal"));
const V2FileFormatsModal = lazy(() => import("./components/V2FileFormatsModal"));
const V2ProfilesModal = lazy(() => import("./components/V2ProfilesModal"));
const V2ReportExportModal = lazy(() => import("./components/V2ReportExportModal"));
const V2ScriptRunnerModal = lazy(() => import("./components/V2ScriptRunnerModal"));
const V2ShortcutHelpModal = lazy(() => import("./components/V2ShortcutHelpModal"));
const V2AboutModal = lazy(() => import("./components/V2AboutModal"));

interface ViewErrorBoundaryState {
  readonly error: string | null;
}

class V2ViewErrorBoundary extends React.Component<
  { readonly resetKey: string; readonly viewName: string; readonly onGoHome?: () => void; readonly children: React.ReactNode },
  ViewErrorBoundaryState
> {
  state: ViewErrorBoundaryState = { error: null };

  static getDerivedStateFromError(err: unknown): ViewErrorBoundaryState {
    return { error: err instanceof Error ? err.message : String(err) };
  }

  componentDidUpdate(prevProps: { readonly resetKey: string }): void {
    if (prevProps.resetKey !== this.props.resetKey && this.state.error !== null) {
      this.setState({ error: null });
    }
  }

  render(): React.ReactNode {
    if (this.state.error !== null) {
      return (
        <div
          data-testid="v2/error-banner"
          className="flex h-full flex-col items-center justify-center gap-2 bg-[var(--v2-surface)] p-6 text-center"
        >
          <p className="text-[13px] font-semibold text-[var(--v2-del-fg)]">
            {this.props.viewName} view crashed
          </p>
          <p className="v2-mono max-w-lg text-[11.5px] text-[var(--v2-fg-muted)]">
            {this.state.error}
          </p>
          <div className="mt-1 flex items-center gap-2">
            <button
              type="button"
              onClick={() => this.setState({ error: null })}
              className="v2-btn v2-btn-primary"
            >
              Reload View
            </button>
            {this.props.onGoHome ? (
              <button
                type="button"
                onClick={() => {
                  this.setState({ error: null });
                  this.props.onGoHome?.();
                }}
                className="v2-btn"
              >
                Return Home
              </button>
            ) : null}
          </div>
        </div>
      );
    }
    return this.props.children;
  }
}

function ViewLoadingFallback(): React.JSX.Element {
  return (
    <div className="flex h-full items-center justify-center bg-[var(--v2-surface)] text-[12px] text-[var(--v2-fg-muted)]">
      Loading view…
    </div>
  );
}

export default function V2App(): React.JSX.Element {
  const [theme, setTheme] = useState<"light" | "dark">(() =>
    typeof window !== "undefined" && window.matchMedia("(prefers-color-scheme: dark)").matches
      ? "dark"
      : "light",
  );
  const [demoMode, setDemoMode] = useState<boolean>(() => loadDemoModePref());
  const [layoutDensity, setLayoutDensity] = useState<"standard" | "compact">("standard");
  const [paneOrientation, setPaneOrientation] = useState<PaneOrientation>("side-by-side");
  const [commands, setCommands] = useState<V2ViewCommands>({});
  const [status, setStatus] = useState<V2StatusInfo>({ left: "", center: "", right: "" });
  const [sessionManagerOpen, setSessionManagerOpen] = useState(false);
  const [sessionRefresh, setSessionRefresh] = useState(0);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [fileFormatsOpen, setFileFormatsOpen] = useState(false);
  const [profilesOpen, setProfilesOpen] = useState(false);
  const [showToolbar, setShowToolbar] = useState(true);
  const [exportOpen, setExportOpen] = useState(false);
  const [scriptRunnerOpen, setScriptRunnerOpen] = useState(false);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  const [aboutOpen, setAboutOpen] = useState(false);
  const [tabContextMenu, setTabContextMenu] = useState<{
    readonly tabId: string;
    readonly x: number;
    readonly y: number;
  } | null>(null);

  useEffect(() => {
    if (!tabContextMenu) return;
    const onPointerDown = (e: MouseEvent): void => {
      const target = e.target as HTMLElement | null;
      if (target?.closest?.('[data-testid="v2/tab-context-menu"]')) return;
      setTabContextMenu(null);
    };
    const onKeyDown = (e: KeyboardEvent): void => {
      if (e.key === "Escape") setTabContextMenu(null);
    };
    const onBlur = (): void => setTabContextMenu(null);
    window.addEventListener("mousedown", onPointerDown);
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("blur", onBlur);
    return () => {
      window.removeEventListener("mousedown", onPointerDown);
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("blur", onBlur);
    };
  }, [tabContextMenu]);
  const [restoreDefaultsConfirmOpen, setRestoreDefaultsConfirmOpen] = useState(false);
  const [pendingCloseTabId, setPendingCloseTabId] = useState<string | null>(null);
  const importInputRef = useRef<HTMLInputElement | null>(null);

  const resetCommands = useCallback(() => setCommands({}), []);

  const {
    tabs,
    setActiveId,
    activeTab,
    activeTabRef,
    saveToast,
    showToast,
    openNewHomeTab,
    openSession,
    closeTab,
    togglePinTab,
    closeTabsToRight,
    closeAllTabs,
    updateActivePaths,
    updateActiveDirty,
    handleSaveWorkspaceSession,
    handleDroppedPaths,
  } = useTabs({ onResetCommands: resetCommands });

  const commandsRef = useRef<V2ViewCommands>(commands);
  commandsRef.current = commands;

  useEffect(() => {
    document.documentElement.dataset.theme = theme;
  }, [theme]);

  useEffect(() => {
    document.documentElement.dataset.layout = layoutDensity;
  }, [layoutDensity]);

  useEffect(() => {
    void hydratePrefsFromBackend()
      .then(() => {
        setDemoMode(loadDemoModePref());
      })
      .catch(() => undefined);
    void syncGrammarPresetsFromBackend()
      .then(() => settingsGet())
      .then((s) => {
        hydrateClientGrammarFromSettings(s);
      })
      .catch(() => undefined);
  }, []);

  useEffect(() => {
    const onHydrated = (): void => {
      setDemoMode(loadDemoModePref());
    };
    window.addEventListener(PREFS_HYDRATED_EVENT, onHydrated);
    return () => window.removeEventListener(PREFS_HYDRATED_EVENT, onHydrated);
  }, []);

  const toggleTheme = useCallback(
    () => setTheme((t) => (t === "dark" ? "light" : "dark")),
    [],
  );

  const toggleLayout = useCallback(() => {
    setLayoutDensity((d) => {
      const next = d === "standard" ? "compact" : "standard";
      showToast(`Layout: ${next}`, 1800);
      return next;
    });
  }, [showToast]);

  const togglePalette = useCallback(() => setPaletteOpen((v) => !v), []);
  const toggleShortcuts = useCallback(() => setShortcutsOpen((v) => !v), []);
  const openSettings = useCallback(() => setSettingsOpen(true), []);
  const openFileFormats = useCallback(() => setFileFormatsOpen(true), []);
  const openProfiles = useCallback(() => setProfilesOpen(true), []);
  const toggleToolbar = useCallback(() => setShowToolbar((v) => !v), []);

  const handleExportSettings = useCallback(() => {
    void (async () => {
      try {
        let grammarPresetName: string | undefined;
        let grammarPresets = undefined;
        try {
          const s = await settingsGet();
          grammarPresetName = s.grammar_preset_name;
          grammarPresets = s.grammar_presets;
        } catch {
          // Continue with formats & profiles if settings store is unreachable
        }
        const formats = grammarPresets
          ? syncFormatsWithCustomGrammars(loadFileFormats(), grammarPresets)
          : loadFileFormats();
        const json = exportSettingsBundleJson(formats, loadVfsProfiles(), {
          grammarPresetName,
          grammarPresets,
        });
        const blob = new Blob([json], { type: "application/json" });
        const url = URL.createObjectURL(blob);
        try {
          const a = document.createElement("a");
          a.href = url;
          a.download = "autocompare-settings.json";
          a.click();
        } finally {
          setTimeout(() => {
            try {
              URL.revokeObjectURL(url);
            } catch {
              // Best-effort object URL revocation
            }
          }, 1000);
        }
        showToast("Exported autocompare-settings.json", 2200);
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        showToast(`Failed to export settings: ${msg}`, 2600);
      }
    })();
  }, [showToast]);

  const handleImportSettings = useCallback(() => {
    importInputRef.current?.click();
  }, []);

  const handleRestoreDefaults = useCallback(() => {
    setRestoreDefaultsConfirmOpen(true);
  }, []);

  const confirmRestoreDefaults = useCallback(() => {
    setRestoreDefaultsConfirmOpen(false);
    saveFileFormats(DEFAULT_FILE_FORMATS);
    saveVfsProfiles(DEFAULT_VFS_PROFILES);
    void formatSaveConfig(exportFormatsToToml(DEFAULT_FILE_FORMATS)).catch(() => undefined);
    const defaultGrammars = BUILTIN_GRAMMAR_PRESETS.map((b) =>
      descriptorToSettingsPreset(b),
    );
    hydrateClientGrammarFromSettings({ grammar_presets: defaultGrammars });
    void settingsSet({
      grammar_preset_name: "default",
      grammar_presets: defaultGrammars,
    }).catch(() => undefined);
    showToast("Restored factory default formats, profiles & grammars", 2200);
  }, [showToast]);

  const requestCloseTab = useCallback(
    (id: string, e?: React.MouseEvent): void => {
      e?.stopPropagation();
      const target = tabs.find((t) => t.id === id);
      if (target?.dirty) {
        setPendingCloseTabId(id);
        return;
      }
      closeTab(id);
    },
    [tabs, closeTab],
  );

  const dispatchMenuCommand = useCallback(
    (command: string): void => {
      const cmds = commandsRef.current;
      const cur = activeTabRef.current;
      switch (command) {
        case "app_about":
          setAboutOpen(true);
          break;
        case "settings_open":
          openSettings();
          break;
        case "file_formats_open":
          openFileFormats();
          break;
        case "profiles_open":
          openProfiles();
          break;
        case "cli_install_hint": {
          const cmd = "cargo install --path crates/cli";
          void navigator.clipboard?.writeText(cmd).catch(() => undefined);
          showToast(`Copied CLI install command: ${cmd}`, 2600);
          break;
        }
        case "session_new":
          openNewHomeTab();
          break;
        case "session_load":
          setSessionManagerOpen(true);
          break;
        case "tab_close":
          if (isClosableTab(cur)) requestCloseTab(cur.id);
          break;
        case "file_save":
          cmds.saveFile?.();
          break;
        case "session_save":
          if (cur.kind !== "home") void handleSaveWorkspaceSession();
          break;
        case "session_rules":
          cmds.openRules?.();
          break;
        case "text_copy_left":
          cmds.copySelected?.();
          break;
        case "text_copy_right":
          (cmds.copySelectedRight ?? cmds.copySelected)?.();
          break;
        case "sides_swap":
          cmds.swapSides?.();
          break;
        case "session_reload":
          cmds.reload?.();
          break;
        case "report_export_open":
          if (cur.kind !== "home") setExportOpen(true);
          break;
        case "diff_next":
          cmds.nextSection?.();
          break;
        case "diff_prev":
          cmds.prevSection?.();
          break;
        case "session_find":
          cmds.openFind?.();
          break;
        case "palette_toggle":
          togglePalette();
          break;
        case "filter_all":
          cmds.setFilterMode?.("all");
          break;
        case "filter_diffs":
          cmds.setFilterMode?.("diffs");
          break;
        case "filter_same":
          cmds.setFilterMode?.("same");
          break;
        case "minor_toggle":
          cmds.toggleMinor?.();
          break;
        case "context_toggle":
          cmds.toggleContext?.();
          break;
        case "pane_side_by_side":
          setPaneOrientation("side-by-side");
          showToast("Layout: Side-by-Side", 1800);
          break;
        case "pane_over_under":
          setPaneOrientation("over-under");
          showToast("Layout: Over-Under", 1800);
          break;
        case "toolbar_toggle":
          toggleToolbar();
          break;
        case "layout_toggle":
          toggleLayout();
          break;
        case "theme_toggle":
          toggleTheme();
          break;
        case "fullscreen_toggle":
          if (document.fullscreenElement) {
            void document.exitFullscreen().catch(() => undefined);
          } else {
            void document.documentElement.requestFullscreen?.().catch(() => undefined);
          }
          break;
        case "settings_export":
          handleExportSettings();
          break;
        case "settings_import":
          handleImportSettings();
          break;
        case "settings_restore_defaults":
          handleRestoreDefaults();
          break;
        case "shortcuts_open":
          toggleShortcuts();
          break;
        case "text_compare":
          openSession("text");
          break;
        case "folder_compare":
          openSession("folder");
          break;
        case "hex_compare":
          openSession("hex");
          break;
        case "table_compare":
          openSession("table");
          break;
        case "picture_compare":
          openSession("media");
          break;
        case "sync_plan":
          openSession("sync");
          break;
        case "merge_compare":
          openSession("merge");
          break;
      }
    },
    [
      activeTabRef,
      handleExportSettings,
      handleImportSettings,
      handleRestoreDefaults,
      handleSaveWorkspaceSession,
      openFileFormats,
      openNewHomeTab,
      openProfiles,
      openSession,
      openSettings,
      requestCloseTab,
      showToast,
      toggleLayout,
      togglePalette,
      toggleShortcuts,
      toggleTheme,
      toggleToolbar,
    ],
  );

  // Subscribe to native Tauri OS menu events so native menu.rs and V2MenuBar share one dispatcher
  useEffect(() => {
    let unlisten: (() => void) | null = null;
    let cancelled = false;
    void import("@tauri-apps/api/event")
      .then((mod) =>
        mod.listen<{ id?: string; command?: string }>("menu-event", (ev) => {
          const cmd = ev.payload?.command;
          if (cmd) dispatchMenuCommand(cmd);
        }),
      )
      .then((fn) => {
        if (cancelled) fn();
        else unlisten = fn;
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, [dispatchMenuCommand]);

  // Push active ViewId + capability enabled states to native Tauri menu.rs
  useEffect(() => {
    const enabledMap = computeNativeMenuEnabledMap({
      activeViewId: activeTab.kind,
      commands,
    });
    void invoke("sync_menu_states", { enabledMap }).catch(() => undefined);
  }, [activeTab.kind, commands]);

  const { dropOverlay, setDropOverlay } = useV2Shortcuts({
    activeTabRef,
    commandsRef,
    openSession,
    closeTab: requestCloseTab,
    onSaveSession: handleSaveWorkspaceSession,
    onDroppedPaths: handleDroppedPaths,
    onTogglePalette: togglePalette,
    onToggleShortcuts: toggleShortcuts,
    onOpenNewSession: openNewHomeTab,
    onOpenSettings: openSettings,
    onToggleTheme: toggleTheme,
    onToggleLayout: toggleLayout,
  });

  const paletteCommands = useMemo<PaletteCommand[]>(() => {
    const list: PaletteCommand[] = [
      ...listComparators().map((plugin) => ({
        id: `new-${plugin.id}`,
        category: "Compare",
        label: plugin.paletteLabel ?? `New ${plugin.title}`,
        shortcut: plugin.shortcut,
        run: () => openSession(plugin.id),
      })),
      { id: "go-home", category: "Navigate", label: "Go to Home", run: () => setActiveId("home") },
      { id: "toggle-theme", category: "View", label: `Switch to ${theme === "dark" ? "Light" : "Dark"} Mode`, run: toggleTheme },
      { id: "open-shortcuts", category: "Help", label: "Keyboard Shortcuts Cheat Sheet", shortcut: "⌘/", run: toggleShortcuts },
      { id: "open-settings", category: "App", label: "Open Preferences", shortcut: "⌘,", run: openSettings },
      { id: "open-formats", category: "Tools", label: "Manage File Formats…", run: openFileFormats },
      { id: "open-profiles", category: "Tools", label: "Manage VFS Profiles…", run: openProfiles },
      { id: "run-script", category: "Tools", label: "Run Automation Script (BCScript)…", run: () => setScriptRunnerOpen(true) },
    ];
    if (activeTab.kind !== "home") {
      list.push(
        ...(commands.saveFile
          ? [{ id: "save-file", category: "File", label: "Save File", shortcut: "⌘S", run: () => commandsRef.current.saveFile?.() }]
          : []),
        { id: "save-sess", category: "Session", label: "Save Active Session", shortcut: "⇧⌘S", run: () => void handleSaveWorkspaceSession() },
        { id: "export-rep", category: "Report", label: "Export HTML / Markdown / JSON Report", run: () => setExportOpen(true) },
      );
      if (commands.swapSides) {
        list.push({ id: "swap", category: "Action", label: "Swap Left & Right Sides", run: () => commands.swapSides?.() });
      }
      if (commands.reload) {
        list.push({ id: "reload", category: "Action", label: "Reload Comparison", run: () => commands.reload?.() });
      }
    }
    return list;
  }, [activeTab.kind, theme, openSession, setActiveId, toggleTheme, toggleShortcuts, openSettings, openFileFormats, openProfiles, handleSaveWorkspaceSession, commands]);

  return (
    <div
      data-testid="v2/shell"
      className="relative flex h-screen w-screen flex-col overflow-hidden bg-[var(--v2-bg)] text-[var(--v2-fg)]"
      onDragOver={(e) => {
        e.preventDefault();
        setDropOverlay(e.clientX >= window.innerWidth / 2 ? "right" : "left");
      }}
      onDragLeave={(e) => {
        if (e.currentTarget === e.target) setDropOverlay(null);
      }}
      onDrop={(e) => {
        e.preventDefault();
        setDropOverlay(null);
        const side = e.clientX >= window.innerWidth / 2 ? "right" : "left";
        const files = Array.from(e.dataTransfer?.files ?? []).map(
          (f) => (f as File & { path?: string }).path || f.name,
        );
        if (files.length > 0) handleDroppedPaths(files, side);
      }}
    >
      {/* 0. Schema-Driven Application Menu Bar (in sync with native src-tauri/src/menu.rs) */}
      <V2MenuBar
        activeTab={activeTab}
        commands={commands}
        showToolbar={showToolbar}
        layoutDensity={layoutDensity}
        paneOrientation={paneOrientation}
        theme={theme}
        onCommand={dispatchMenuCommand}
        onOpenSessionKind={openSession}
      />
      <input
        ref={importInputRef}
        type="file"
        accept="application/json,.json"
        className="hidden"
        onChange={(e) => {
          const file = e.target.files?.[0];
          if (!file) return;
          void (async () => {
            try {
              const text = await file.text();
              const parsed = parseSettingsBundleJson(text);
              if (!parsed) {
                showToast("Invalid settings bundle JSON", 2400);
                return;
              }
              const syncedFormats = parsed.grammarPresets
                ? syncFormatsWithCustomGrammars(parsed.fileFormats, parsed.grammarPresets)
                : parsed.fileFormats;
              saveFileFormats(syncedFormats);
              saveVfsProfiles(parsed.vfsProfiles);
              void formatSaveConfig(exportFormatsToToml(syncedFormats)).catch(() => undefined);
              if (parsed.grammarPresets !== undefined || parsed.grammarPresetName !== undefined) {
                const patch: Record<string, unknown> = {};
                if (parsed.grammarPresetName !== undefined) {
                  patch.grammar_preset_name = parsed.grammarPresetName;
                }
                if (parsed.grammarPresets !== undefined) {
                  patch.grammar_presets = parsed.grammarPresets;
                  hydrateClientGrammarFromSettings({
                    grammar_presets: parsed.grammarPresets,
                  });
                }
                try {
                  const updated = await settingsSet(patch);
                  hydrateClientGrammarFromSettings(updated);
                } catch {
                  // Client registry already hydrated above
                }
              }
              const grammarSuffix = parsed.grammarPresets
                ? `, ${parsed.grammarPresets.length} grammars`
                : "";
              showToast(
                `Imported ${syncedFormats.length} formats, ${parsed.vfsProfiles.length} profiles${grammarSuffix}`,
                2400,
              );
            } catch (err) {
              const msg = err instanceof Error ? err.message : String(err);
              showToast(`Failed to import settings: ${msg}`, 2600);
            }
          })();
          e.target.value = "";
        }}
      />

      {/* 1. Modern Tab Strip & Utility Bar */}
      <header
        data-testid="v2/tabbar"
        className="v2-tab-strip flex h-[40px] shrink-0 items-end justify-between px-2.5"
      >
        <div className="flex min-w-0 flex-1 items-end gap-1">
          <div className="v2-tab-scroll flex min-w-0 items-end gap-1 overflow-x-auto pt-[7px]">
            <div
              data-testid="v2/tablist"
              role="group"
              aria-label="Open comparison tabs"
              className="flex items-end gap-1"
            >
            {tabs.map((tab) => {
              const isActive = tab.id === activeTab.id;
              const hasClose = isClosableTab(tab);
              const showInlineClose = hasClose && !tab.pinned;
              const comp = tab.kind !== "home" ? getComparator(tab.kind) : undefined;
              const TabIcon = tab.kind === "home" ? Home : comp?.icon;
              return (
                <div
                  key={tab.id}
                  onContextMenu={(e) => {
                    e.preventDefault();
                    e.stopPropagation();
                    const x = Math.max(8, Math.min(e.clientX, window.innerWidth - 216));
                    const y = Math.max(8, Math.min(e.clientY, window.innerHeight - 176));
                    setTabContextMenu({ tabId: tab.id, x, y });
                  }}
                  className={`v2-tab group ${isActive ? "v2-tab-active" : "v2-tab-inactive"}`}
                >
                  <button
                    type="button"
                    data-testid={`v2/tab-${tab.id}`}
                    aria-current={isActive ? "page" : undefined}
                    onClick={() => {
                      setActiveId(tab.id);
                      if (tab.kind === "home") setCommands({});
                    }}
                    className={`flex h-full min-w-0 flex-1 cursor-pointer items-center gap-1.5 text-[12px] select-none outline-none ${
                      isActive ? "font-semibold" : "font-medium"
                    } ${showInlineClose ? "pl-2.5 pr-1" : "px-3"}`}
                  >
                    {TabIcon ? (
                      <TabIcon
                        size={13}
                        strokeWidth={isActive ? 2.1 : 1.85}
                        className="shrink-0 transition-opacity"
                        style={
                          comp?.accent
                            ? { color: comp.accent, opacity: isActive ? 1 : 0.72 }
                            : { opacity: isActive ? 0.95 : 0.65 }
                        }
                      />
                    ) : null}
                    <span className="truncate">{tab.title}</span>
                    {tab.pinned ? (
                      <Pin
                        size={10.5}
                        strokeWidth={2.2}
                        aria-label="Pinned tab"
                        className="shrink-0 text-[var(--v2-accent)] opacity-80"
                      />
                    ) : null}
                    {tab.dirty ? (
                      <span
                        title="Unsaved changes"
                        className="h-1.5 w-1.5 shrink-0 rounded-full bg-[var(--v2-amber-bright)]"
                      />
                    ) : null}
                  </button>
                  {showInlineClose ? (
                    <button
                      type="button"
                      aria-label={`Close ${tab.title}`}
                      onClick={(e) => requestCloseTab(tab.id, e)}
                      className="v2-tab-close"
                    >
                      <X size={11} strokeWidth={2.1} />
                    </button>
                  ) : null}
                </div>
              );
            })}
            </div>
          </div>

          <button
            type="button"
            data-testid="v2/new-tab"
            title="New tab"
            aria-label="New tab"
            onClick={openNewHomeTab}
            className="v2-tab-new"
          >
            <Plus size={14} strokeWidth={2} />
          </button>
        </div>

        <div className="ml-2 flex shrink-0 items-center gap-1.5 self-center">
          {saveToast ? (
            <span
              data-testid="v2/toast"
              className="rounded-full bg-[var(--v2-accent-soft)] px-2.5 py-0.5 text-[11px] font-medium text-[var(--v2-accent)]"
            >
              {saveToast}
            </span>
          ) : null}
          {activeTab.kind !== "home" ? (
            <>
              <button
                type="button"
                data-testid="v2/export-report"
                title="Export comparison report"
                onClick={() => setExportOpen(true)}
                className="v2-btn h-[26px] text-[11px]"
              >
                <Download size={11.5} />
                Export
              </button>
              <button
                type="button"
                data-testid="v2/save-session"
                title="Save Session (Cmd+Shift+S)"
                onClick={() => void handleSaveWorkspaceSession()}
                className="v2-btn h-[26px] text-[11px]"
              >
                Save Session
              </button>
            </>
          ) : null}
          <button
            type="button"
            data-testid="v2/open-palette"
            title="Command Palette (Cmd+K)"
            onClick={() => setPaletteOpen(true)}
            className="v2-mono inline-flex h-7 items-center gap-1 rounded-full border border-[var(--v2-border)] bg-[var(--v2-surface)] px-2.5 text-[11px] text-[var(--v2-fg-secondary)] shadow-sm transition-colors hover:border-[var(--v2-border-strong)] hover:text-[var(--v2-fg)]"
          >
            <Command size={11} />
            <span>K</span>
          </button>
          <button
            type="button"
            data-testid="v2/open-shortcuts"
            title="Keyboard Shortcuts (? or Cmd+/)"
            aria-label="Keyboard Shortcuts"
            onClick={toggleShortcuts}
            className="inline-flex h-7 w-7 items-center justify-center rounded-full border border-[var(--v2-border)] bg-[var(--v2-surface)] text-[var(--v2-fg-muted)] shadow-sm transition-colors hover:border-[var(--v2-border-strong)] hover:text-[var(--v2-fg)]"
          >
            <CircleHelp size={14} />
          </button>
          <button
            type="button"
            data-testid="v2/open-settings"
            title="Preferences (Cmd+,)"
            aria-label="Preferences"
            onClick={openSettings}
            className="inline-flex h-7 w-7 items-center justify-center rounded-full border border-[var(--v2-border)] bg-[var(--v2-surface)] text-[var(--v2-fg-muted)] shadow-sm transition-colors hover:border-[var(--v2-border-strong)] hover:text-[var(--v2-fg)]"
          >
            <Settings size={14} />
          </button>
          <button
            type="button"
            data-testid="v2/toggle-theme"
            title={theme === "dark" ? "Switch to Light Mode" : "Switch to Dark Mode"}
            aria-label="Toggle theme"
            onClick={toggleTheme}
            className="inline-flex h-7 w-7 items-center justify-center rounded-full border border-[var(--v2-border)] bg-[var(--v2-surface)] text-[var(--v2-fg-muted)] shadow-sm transition-colors hover:border-[var(--v2-border-strong)] hover:text-[var(--v2-fg)]"
          >
            {theme === "dark" ? <Sun size={14} /> : <Moon size={14} />}
          </button>
        </div>
      </header>

      {tabContextMenu
        ? (() => {
            const targetIdx = tabs.findIndex((t) => t.id === tabContextMenu.tabId);
            const targetTab = targetIdx >= 0 ? tabs[targetIdx] : null;
            if (!targetTab) return null;
            const canPinOrClose = isClosableTab(targetTab);
            const hasClosableToRight = tabs.some(
              (t, idx) => idx > targetIdx && isClosableTab(t) && !t.pinned,
            );
            const hasClosableAny = tabs.some((t) => isClosableTab(t) && !t.pinned);
            const menuItemCls =
              "flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-left text-[12px] font-medium transition-colors";
            return (
              <div
                role="menu"
                aria-label="Tab actions"
                data-testid="v2/tab-context-menu"
                style={{ left: tabContextMenu.x, top: tabContextMenu.y }}
                className="fixed z-50 min-w-[196px] rounded-xl border border-[var(--v2-border-strong)] bg-[var(--v2-surface)] p-1 text-[var(--v2-fg)] shadow-xl select-none"
              >
                <button
                  type="button"
                  role="menuitem"
                  data-testid="v2/tab-menu-pin"
                  disabled={!canPinOrClose}
                  onClick={() => {
                    togglePinTab(targetTab.id);
                    setTabContextMenu(null);
                  }}
                  className={`${menuItemCls} ${
                    canPinOrClose
                      ? "cursor-pointer hover:bg-[var(--v2-surface-subtle)]"
                      : "cursor-not-allowed text-[var(--v2-fg-muted)] opacity-50"
                  }`}
                >
                  {targetTab.pinned ? (
                    <PinOff size={13} strokeWidth={1.9} className="shrink-0 text-[var(--v2-fg-muted)]" />
                  ) : (
                    <Pin size={13} strokeWidth={1.9} className="shrink-0 text-[var(--v2-fg-muted)]" />
                  )}
                  <span>{targetTab.pinned ? "Unpin Tab" : "Pin Tab"}</span>
                </button>
                <div className="my-1 h-px bg-[var(--v2-border-subtle)]" />
                <button
                  type="button"
                  role="menuitem"
                  data-testid="v2/tab-menu-close"
                  disabled={!canPinOrClose}
                  onClick={() => {
                    setTabContextMenu(null);
                    requestCloseTab(targetTab.id);
                  }}
                  className={`${menuItemCls} ${
                    canPinOrClose
                      ? "cursor-pointer hover:bg-[var(--v2-surface-subtle)]"
                      : "cursor-not-allowed text-[var(--v2-fg-muted)] opacity-50"
                  }`}
                >
                  <X size={13} strokeWidth={1.9} className="shrink-0 text-[var(--v2-fg-muted)]" />
                  <span>Close</span>
                </button>
                <button
                  type="button"
                  role="menuitem"
                  data-testid="v2/tab-menu-close-right"
                  disabled={!hasClosableToRight}
                  onClick={() => {
                    closeTabsToRight(targetTab.id);
                    setTabContextMenu(null);
                  }}
                  className={`${menuItemCls} pl-[27px] ${
                    hasClosableToRight
                      ? "cursor-pointer hover:bg-[var(--v2-surface-subtle)]"
                      : "cursor-not-allowed text-[var(--v2-fg-muted)] opacity-50"
                  }`}
                >
                  <span>Close Tabs to the Right</span>
                </button>
                <button
                  type="button"
                  role="menuitem"
                  data-testid="v2/tab-menu-close-all"
                  disabled={!hasClosableAny}
                  onClick={() => {
                    closeAllTabs();
                    setTabContextMenu(null);
                  }}
                  className={`${menuItemCls} pl-[27px] ${
                    hasClosableAny
                      ? "cursor-pointer hover:bg-[var(--v2-surface-subtle)]"
                      : "cursor-not-allowed text-[var(--v2-fg-muted)] opacity-50"
                  }`}
                >
                  <span>Close All Tabs</span>
                </button>
              </div>
            );
          })()
        : null}

      {/* 2. Context-Aware Unified Top Toolbar (Hidden on Home or when toggled off via View -> Toolbar) */}
      {activeTab.kind !== "home" && showToolbar ? (
        <V2Toolbar
          commands={commands}
          onGoHome={() => setActiveId("home")}
          onOpenSessions={() => setSessionManagerOpen(true)}
        />
      ) : null}

      {/* 3. Main Content Surface (Lazy-loaded Native v2 Views) */}
      <div className="relative min-h-0 flex-1 overflow-hidden">
        <V2ViewErrorBoundary resetKey={activeTab.id} viewName={activeTab.title} onGoHome={() => setActiveId("home")}>
          <Suspense fallback={<ViewLoadingFallback />}>
            {activeTab.kind === "home" ? (
              <V2Home
                key={activeTab.id}
                demoMode={demoMode}
                onNewSession={openSession}
                onOpenSessionManager={() => setSessionManagerOpen(true)}
                onOpenCommandPalette={togglePalette}
                openComparisonsCount={tabs.filter((t) => t.kind !== "home").length}
                refreshSignal={sessionRefresh}
              />
            ) : (() => {
              const plugin = getComparator(activeTab.kind);
              if (!plugin) {
                return (
                  <div className="flex h-full items-center justify-center text-[12px] text-[var(--v2-fg-muted)]">
                    Unknown comparator plugin: {activeTab.kind}
                  </div>
                );
              }
              const ActiveView = plugin.component;
              return (
                <ActiveView
                  key={activeTab.id}
                  leftPath={activeTab.leftPath}
                  rightPath={activeTab.rightPath}
                  paneOrientation={paneOrientation}
                  onPathsChange={updateActivePaths}
                  onDirtyChange={updateActiveDirty}
                  onOpenSession={openSession}
                  onRegisterCommands={setCommands}
                  onStatusChange={setStatus}
                />
              );
            })()}
          </Suspense>
        </V2ViewErrorBoundary>

        {/* Native Drag-and-Drop Overlay Indicator (scoped to comparison surface) */}
        {dropOverlay !== null ? (
          <div
            data-testid="v2/drop-overlay"
            className="pointer-events-none absolute inset-0 z-40 grid grid-cols-2 gap-3 bg-black/15 p-6 backdrop-blur-[1px]"
          >
            <div
              className={`flex items-center justify-center rounded-xl border-2 border-dashed text-[14px] font-semibold transition ${
                dropOverlay === "left" || dropOverlay === "both"
                  ? "border-[var(--v2-accent)] bg-[var(--v2-accent-soft)] text-[var(--v2-accent)]"
                  : "border-[var(--v2-border)] bg-[var(--v2-surface)]/70 text-[var(--v2-fg-muted)]"
              }`}
            >
              Drop onto Left Pane
            </div>
            <div
              className={`flex items-center justify-center rounded-xl border-2 border-dashed text-[14px] font-semibold transition ${
                dropOverlay === "right" || dropOverlay === "both"
                  ? "border-[var(--v2-accent)] bg-[var(--v2-accent-soft)] text-[var(--v2-accent)]"
                  : "border-[var(--v2-border)] bg-[var(--v2-surface)]/70 text-[var(--v2-fg-muted)]"
              }`}
            >
              Drop onto Right Pane
            </div>
          </div>
        ) : null}
      </div>

      {/* 4. Spotlight-Inspired 3-Zone Status Bar */}
      <footer
        data-testid="v2/statusbar"
        className="v2-mono grid h-7 shrink-0 grid-cols-3 items-center border-t border-[var(--v2-border)] bg-[var(--v2-surface)] px-4 text-[11px] text-[var(--v2-fg-muted)]"
      >
        <div className="flex min-w-0 items-center gap-2 truncate">
          {activeTab.kind === "home" ? (
            <>
              <span className="h-1.5 w-1.5 shrink-0 rounded-full bg-emerald-600" />
              <span>Ready</span>
            </>
          ) : (
            <span className="truncate">{status.left || "Ready"}</span>
          )}
        </div>
        <div className="flex min-w-0 items-center justify-center truncate">
          {activeTab.kind === "home" ? (
            <span>{listComparators().length} plugins enabled</span>
          ) : (
            <span className="truncate">{status.center}</span>
          )}
        </div>
        <div className="flex min-w-0 items-center justify-end gap-2 truncate">
          {activeTab.kind === "home" ? (
            <a
              href={GITHUB_REPO_URL}
              target="_blank"
              rel="noopener noreferrer"
              data-testid="v2/github-repo-link"
              title="Open AutoCompare on GitHub (Radical-AI-Tech/autocompare)"
              onClick={(e) => {
                openExternalLink(GITHUB_REPO_URL, e);
              }}
              className="inline-flex items-center gap-1 rounded-md bg-[var(--v2-accent-soft)] px-2 py-0.5 font-medium text-[var(--v2-accent)] transition-opacity hover:underline hover:opacity-90"
            >
              <span>Free &amp; Open Source</span>
              <ExternalLink size={10.5} strokeWidth={2.1} aria-hidden="true" />
            </a>
          ) : (
            <span className="truncate">{status.right || "Ready"}</span>
          )}
        </div>
      </footer>

      {/* Lazy-Loaded Modals */}
      <Suspense fallback={null}>
        {sessionManagerOpen ? (
          <V2SessionManagerModal
            open={sessionManagerOpen}
            onClose={() => setSessionManagerOpen(false)}
            onOpenSession={openSession}
            onSessionsChanged={() => setSessionRefresh((n) => n + 1)}
          />
        ) : null}
        {pendingCloseTabId !== null ? (
          <V2Modal
            open={true}
            title="Unsaved Changes"
            subtitle="This comparison tab has unsaved edits."
            widthClass="max-w-sm"
            onClose={() => setPendingCloseTabId(null)}
            footer={
              <>
                <button
                  type="button"
                  onClick={() => setPendingCloseTabId(null)}
                  className="v2-btn"
                >
                  Cancel
                </button>
                <button
                  type="button"
                  onClick={() => {
                    const id = pendingCloseTabId;
                    setPendingCloseTabId(null);
                    closeTab(id);
                  }}
                  className="v2-btn v2-btn-primary"
                >
                  Discard & Close
                </button>
              </>
            }
          >
            <p className="text-[12px] text-[var(--v2-fg-secondary)]">
              Closing this tab will discard unsaved text edits. Save the modified file side first if you want to keep your changes.
            </p>
          </V2Modal>
        ) : null}
        {settingsOpen ? (
          <V2SettingsModal
            open={settingsOpen}
            theme={theme}
            onThemeChange={setTheme}
            demoMode={demoMode}
            onDemoModeChange={setDemoMode}
            onClose={() => setSettingsOpen(false)}
          />
        ) : null}
        {fileFormatsOpen ? (
          <V2FileFormatsModal
            open={fileFormatsOpen}
            onClose={() => setFileFormatsOpen(false)}
            onSaved={(msg) => showToast(msg, 2200)}
          />
        ) : null}
        {profilesOpen ? (
          <V2ProfilesModal
            open={profilesOpen}
            onClose={() => setProfilesOpen(false)}
            onSaved={(msg) => showToast(msg, 2200)}
          />
        ) : null}
        {exportOpen ? (
          <V2ReportExportModal
            open={exportOpen}
            tab={activeTab}
            onClose={() => setExportOpen(false)}
          />
        ) : null}
        {scriptRunnerOpen ? (
          <V2ScriptRunnerModal
            open={scriptRunnerOpen}
            initialLeft={activeTab.leftPath}
            initialRight={activeTab.rightPath}
            onClose={() => setScriptRunnerOpen(false)}
          />
        ) : null}
        {paletteOpen ? (
          <V2CommandPalette
            open={paletteOpen}
            commands={paletteCommands}
            onClose={() => setPaletteOpen(false)}
          />
        ) : null}
        {shortcutsOpen ? (
          <V2ShortcutHelpModal
            open={shortcutsOpen}
            onClose={() => setShortcutsOpen(false)}
          />
        ) : null}
        {aboutOpen ? (
          <V2AboutModal
            open={aboutOpen}
            version={APP_VERSION}
            pluginCount={listComparators().length}
            onClose={() => setAboutOpen(false)}
          />
        ) : null}
        {restoreDefaultsConfirmOpen ? (
          <V2ConfirmModal
            open={restoreDefaultsConfirmOpen}
            title="Restore Factory Defaults"
            subtitle="Reset File Formats and VFS Profiles"
            message="Restore factory default File Formats and VFS Profiles? Any custom format rules or profiles will be overwritten."
            confirmLabel="Restore Defaults"
            destructive
            onConfirm={confirmRestoreDefaults}
            onCancel={() => setRestoreDefaultsConfirmOpen(false)}
          />
        ) : null}
      </Suspense>
    </div>
  );
}
