import type { V2Tab } from "../types";

export const HOME_TAB: V2Tab = {
  id: "home",
  kind: "home",
  title: "Home",
  leftPath: "",
  rightPath: "",
};

export function isClosableTab(tab: Pick<V2Tab, "id">): boolean {
  return tab.id !== HOME_TAB.id;
}

export function createHomeTab(id: string): V2Tab {
  return {
    id,
    kind: "home",
    title: "New Tab",
    leftPath: "",
    rightPath: "",
    dirty: false,
  };
}

export function openTabInList(
  tabs: readonly V2Tab[],
  activeId: string,
  nextTab: V2Tab,
): { readonly tabs: V2Tab[]; readonly activeId: string } {
  const activeIdx = tabs.findIndex((t) => t.id === activeId);
  const active = activeIdx >= 0 ? tabs[activeIdx] : undefined;
  if (
    nextTab.kind !== "home" &&
    active !== undefined &&
    active.kind === "home" &&
    active.id !== HOME_TAB.id
  ) {
    const updated = tabs.slice();
    updated[activeIdx] = nextTab;
    return { tabs: updated, activeId: nextTab.id };
  }
  return { tabs: [...tabs, nextTab], activeId: nextTab.id };
}

export function closeTabInList(
  tabs: readonly V2Tab[],
  activeId: string,
  closeId: string,
): { readonly tabs: V2Tab[]; readonly activeId: string } {
  if (closeId === HOME_TAB.id) {
    return { tabs: [...tabs], activeId };
  }
  const idx = tabs.findIndex((t) => t.id === closeId);
  if (idx === -1) {
    return { tabs: [...tabs], activeId };
  }
  const next = tabs.filter((t) => t.id !== closeId);
  if (activeId === closeId) {
    const fallback = next[Math.max(0, idx - 1)] ?? HOME_TAB;
    return { tabs: next, activeId: fallback.id };
  }
  return { tabs: next, activeId };
}

export function togglePinTabInList(
  tabs: readonly V2Tab[],
  tabId: string,
): V2Tab[] {
  if (tabId === HOME_TAB.id) {
    return [...tabs];
  }
  const target = tabs.find((t) => t.id === tabId);
  if (!target) {
    return [...tabs];
  }
  const nextPinned = !target.pinned;
  const updatedTarget: V2Tab = { ...target, pinned: nextPinned };
  const home = tabs.filter((t) => t.id === HOME_TAB.id);
  const pinned = tabs.filter((t) => t.id !== HOME_TAB.id && t.id !== tabId && t.pinned);
  const unpinned = tabs.filter((t) => t.id !== HOME_TAB.id && t.id !== tabId && !t.pinned);
  return nextPinned
    ? [...home, ...pinned, updatedTarget, ...unpinned]
    : [...home, ...pinned, updatedTarget, ...unpinned];
}

export function closeTabsToRightInList(
  tabs: readonly V2Tab[],
  activeId: string,
  anchorId: string,
): { readonly tabs: V2Tab[]; readonly activeId: string } {
  const anchorIdx = tabs.findIndex((t) => t.id === anchorId);
  if (anchorIdx === -1) {
    return { tabs: [...tabs], activeId };
  }
  const next = tabs.filter(
    (t, idx) => idx <= anchorIdx || t.id === HOME_TAB.id || Boolean(t.pinned),
  );
  const stillActive = next.some((t) => t.id === activeId);
  return {
    tabs: next,
    activeId: stillActive ? activeId : (next[anchorIdx]?.id ?? next[next.length - 1]?.id ?? HOME_TAB.id),
  };
}

export function closeAllTabsInList(
  tabs: readonly V2Tab[],
  activeId: string,
): { readonly tabs: V2Tab[]; readonly activeId: string } {
  const next = tabs.filter((t) => t.id === HOME_TAB.id || Boolean(t.pinned));
  const stillActive = next.some((t) => t.id === activeId);
  return {
    tabs: next,
    activeId: stillActive ? activeId : (next[next.length - 1]?.id ?? HOME_TAB.id),
  };
}
