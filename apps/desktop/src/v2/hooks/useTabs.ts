import { useCallback, useEffect, useRef, useState } from "react";
import type React from "react";
import { sessionSave } from "../../ipc/session";
import type { SessionKind, V2Tab } from "../types";
import { getComparator, inferComparatorForPaths } from "../plugins/registry";
import { inferDropKind } from "../utils/dropKind";
import { PREFS_HYDRATED_EVENT } from "../utils/prefsStoreBridge";
import {
  isRestoreLastSessionEnabled,
  loadLastSessionSnapshot,
  recordRecentSession,
  saveLastSessionSnapshot,
} from "../utils/sessionPrefs";

import {
  HOME_TAB,
  closeAllTabsInList,
  closeTabInList,
  closeTabsToRightInList,
  createHomeTab,
  isClosableTab,
  openTabInList,
  togglePinTabInList,
} from "../utils/tabModel";

export {
  HOME_TAB,
  closeAllTabsInList,
  closeTabsToRightInList,
  inferDropKind,
  isClosableTab,
  togglePinTabInList,
};

export interface UseTabsOptions {
  readonly onResetCommands: () => void;
}

export function useTabs({ onResetCommands }: UseTabsOptions) {
  const [tabs, setTabs] = useState<V2Tab[]>(() => {
    if (isRestoreLastSessionEnabled()) {
      const snap = loadLastSessionSnapshot();
      if (snap) {
        return [
          HOME_TAB,
          {
            id: `restored-${snap.kind}`,
            kind: snap.kind,
            title: snap.title,
            leftPath: snap.leftPath,
            rightPath: snap.rightPath,
            dirty: false,
          },
        ];
      }
    }
    return [HOME_TAB];
  });
  const [activeId, setActiveId] = useState<string>(() => {
    if (isRestoreLastSessionEnabled()) {
      const snap = loadLastSessionSnapshot();
      if (snap) return `restored-${snap.kind}`;
    }
    return "home";
  });
  const [saveToast, setSaveToast] = useState<string | null>(null);
  const toastTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const showToast = useCallback((message: string, durationMs = 2200): void => {
    setSaveToast(message);
    if (toastTimerRef.current !== null) clearTimeout(toastTimerRef.current);
    toastTimerRef.current = setTimeout(() => {
      setSaveToast(null);
      toastTimerRef.current = null;
    }, durationMs);
  }, []);

  const activeTab = tabs.find((t) => t.id === activeId) ?? HOME_TAB;
  const activeTabRef = useRef<V2Tab>(activeTab);
  activeTabRef.current = activeTab;

  useEffect(() => {
    const onHydrated = (): void => {
      setTabs((prev) => {
        if (prev.length > 1 || !isRestoreLastSessionEnabled()) return prev;
        const snap = loadLastSessionSnapshot();
        if (!snap) return prev;
        const restoredId = `restored-${snap.kind}`;
        setActiveId(restoredId);
        return [
          HOME_TAB,
          {
            id: restoredId,
            kind: snap.kind,
            title: snap.title,
            leftPath: snap.leftPath,
            rightPath: snap.rightPath,
            dirty: false,
          },
        ];
      });
    };
    window.addEventListener(PREFS_HYDRATED_EVENT, onHydrated);
    return () => window.removeEventListener(PREFS_HYDRATED_EVENT, onHydrated);
  }, []);

  useEffect(() => {
    if (activeTab.kind !== "home") {
      saveLastSessionSnapshot({
        kind: activeTab.kind,
        leftPath: activeTab.leftPath,
        rightPath: activeTab.rightPath,
        title: activeTab.title,
      });
    }
  }, [activeTab.kind, activeTab.leftPath, activeTab.rightPath, activeTab.title]);

  const openNewHomeTab = useCallback((): void => {
    const id = `home-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`;
    const next = createHomeTab(id);
    const curActiveId = activeTabRef.current.id;
    setTabs((prev) => openTabInList(prev, curActiveId, next).tabs);
    setActiveId(id);
    onResetCommands();
  }, [onResetCommands]);

  const openSession = useCallback(
    (kind: SessionKind, left = "", right = "", customTitle?: string): void => {
      if (kind === "home") {
        setActiveId(HOME_TAB.id);
        return;
      }
      const id = `${kind}-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`;
      const kindLabel =
        getComparator(kind)?.title ??
        `${kind[0].toUpperCase()}${kind.slice(1)} Compare`;
      const baseTitle =
        customTitle ??
        (left && right
          ? `${left.split("/").pop() ?? left} ↔ ${right.split("/").pop() ?? right}`
          : left
            ? `${left.split("/").pop() ?? left} ↔ …`
            : right
              ? `… ↔ ${right.split("/").pop() ?? right}`
              : kindLabel);
      const next: V2Tab = {
        id,
        kind,
        title: baseTitle,
        leftPath: left,
        rightPath: right,
        dirty: false,
      };
      const curActiveId = activeTabRef.current.id;
      setTabs((prev) => openTabInList(prev, curActiveId, next).tabs);
      setActiveId(id);
      if (kind !== "home" && left.trim() && right.trim()) {
        recordRecentSession({
          kind,
          leftPath: left.trim(),
          rightPath: right.trim(),
          title: baseTitle,
        });
      }
      onResetCommands();
    },
    [onResetCommands],
  );

  const closeTab = useCallback(
    (id: string, e?: React.MouseEvent): void => {
      e?.stopPropagation();
      if (id === HOME_TAB.id) return;
      const curActiveId = activeTabRef.current.id;
      setTabs((prev) => {
        const res = closeTabInList(prev, curActiveId, id);
        if (res.activeId !== curActiveId) {
          setActiveId(res.activeId);
        }
        return res.tabs;
      });
    },
    [],
  );

  const togglePinTab = useCallback((id: string): void => {
    setTabs((prev) => togglePinTabInList(prev, id));
  }, []);

  const closeTabsToRight = useCallback((anchorId: string): void => {
    const curActiveId = activeTabRef.current.id;
    setTabs((prev) => {
      const res = closeTabsToRightInList(prev, curActiveId, anchorId);
      if (res.activeId !== curActiveId) {
        setActiveId(res.activeId);
      }
      return res.tabs;
    });
  }, []);

  const closeAllTabs = useCallback((): void => {
    const curActiveId = activeTabRef.current.id;
    setTabs((prev) => {
      const res = closeAllTabsInList(prev, curActiveId);
      if (res.activeId !== curActiveId) {
        setActiveId(res.activeId);
      }
      return res.tabs;
    });
  }, []);

  const updateActivePaths = useCallback(
    (left: string, right: string): void => {
      const lt = left.trim();
      const rt = right.trim();
      const cur = activeTabRef.current;
      const title =
        lt && rt
          ? `${lt.split("/").pop() ?? lt} ↔ ${rt.split("/").pop() ?? rt}`
          : lt
            ? `${lt.split("/").pop() ?? lt} ↔ …`
            : rt
              ? `… ↔ ${rt.split("/").pop() ?? rt}`
              : cur.title;
      setTabs((prev) =>
        prev.map((t) => {
          if (t.id !== activeId) return t;
          return { ...t, leftPath: lt, rightPath: rt, title };
        }),
      );
      if (cur.kind !== "home" && lt && rt) {
        recordRecentSession({
          kind: cur.kind,
          leftPath: lt,
          rightPath: rt,
          title,
        });
      }
    },
    [activeId],
  );

  const updateActiveDirty = useCallback(
    (dirty: boolean): void => {
      setTabs((prev) => prev.map((t) => (t.id === activeId ? { ...t, dirty } : t)));
    },
    [activeId],
  );

  const handleSaveWorkspaceSession = useCallback(async (): Promise<void> => {
    const tab = activeTabRef.current;
    if (tab.kind === "home") return;
    try {
      await sessionSave({
        schema_version: 1,
        name: tab.title,
        locked: false,
        active_tab_index: 0,
        tabs: [
          {
            id: tab.id,
            title: tab.title,
            session_type: tab.kind,
            left_path: tab.leftPath || null,
            right_path: tab.rightPath || null,
            base_path: null,
            output_path: null,
            read_only: false,
            locked: false,
            options: {},
          },
        ],
      });
      showToast("Session saved");
    } catch {
      showToast("Could not save session");
    }
  }, [showToast]);

  const handleDroppedPaths = useCallback(
    (paths: readonly string[], side: "left" | "right"): void => {
      const clean = paths.map((p) => p.trim()).filter((p) => p.length > 0);
      if (clean.length === 0) return;

      const cur = activeTabRef.current;
      if (clean.length >= 2) {
        const kind = cur.kind === "home" ? inferComparatorForPaths(clean) : cur.kind;
        if (cur.kind === "home") {
          openSession(kind, clean[0], clean[1]);
        } else {
          updateActivePaths(clean[0], clean[1]);
        }
        showToast(`Loaded 2 paths (${kind})`);
        return;
      }

      const dropped = clean[0];
      if (cur.kind === "home") {
        const kind = inferComparatorForPaths([dropped]);
        openSession(kind, side === "left" ? dropped : "", side === "right" ? dropped : "");
      } else {
        const nextL = side === "left" ? dropped : cur.leftPath;
        const nextR = side === "right" ? dropped : cur.rightPath;
        updateActivePaths(nextL, nextR);
      }
      showToast(`Dropped onto ${side} pane`, 1800);
    },
    [openSession, updateActivePaths, showToast],
  );

  return {
    tabs,
    activeId,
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
  };
}
