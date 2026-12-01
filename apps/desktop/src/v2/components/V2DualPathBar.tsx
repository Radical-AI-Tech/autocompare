import React, { useEffect, useState } from "react";
import { FolderOpen, History, RefreshCw, Save } from "lucide-react";
import { browsePath } from "../utils/dialog";

const PATH_HISTORY_STORAGE_KEY = "autocompare:v2:pathHistory:v1";
const MAX_HISTORY_PER_SIDE = 10;

interface PathHistoryState {
  readonly left: readonly string[];
  readonly right: readonly string[];
}

function loadPathHistory(): PathHistoryState {
  try {
    if (typeof window === "undefined" || !window.localStorage) {
      return { left: [], right: [] };
    }
    const raw = window.localStorage.getItem(PATH_HISTORY_STORAGE_KEY);
    if (!raw) return { left: [], right: [] };
    const parsed = JSON.parse(raw) as Partial<PathHistoryState>;
    return {
      left: Array.isArray(parsed.left) ? parsed.left.filter((x): x is string => typeof x === "string") : [],
      right: Array.isArray(parsed.right) ? parsed.right.filter((x): x is string => typeof x === "string") : [],
    };
  } catch {
    return { left: [], right: [] };
  }
}

export function recordPathHistory(
  prev: PathHistoryState,
  side: "left" | "right",
  path: string,
): PathHistoryState {
  const trimmed = path.trim();
  if (!trimmed) return prev;
  const list = prev[side];
  const next = [trimmed, ...list.filter((p) => p !== trimmed)].slice(0, MAX_HISTORY_PER_SIDE);
  const updated: PathHistoryState = side === "left" ? { ...prev, left: next } : { ...prev, right: next };
  try {
    if (typeof window !== "undefined" && window.localStorage) {
      window.localStorage.setItem(PATH_HISTORY_STORAGE_KEY, JSON.stringify(updated));
    }
  } catch {
    // ignore storage quota errors
  }
  return updated;
}

export interface V2DualPathBarProps {
  readonly leftValue: string;
  readonly rightValue: string;
  readonly onLeftChange: (value: string) => void;
  readonly onRightChange: (value: string) => void;
  readonly onSubmit: (left: string, right: string) => void;
  readonly leftPlaceholder?: string;
  readonly rightPlaceholder?: string;
  readonly directory?: boolean;
  readonly splitPct?: number;
  readonly onSaveSide?: (side: "left" | "right") => void;
  readonly onRefresh?: () => void;
  readonly onBrowseUnavailable?: () => void;
  readonly leftMeta?: React.ReactNode;
  readonly rightMeta?: React.ReactNode;
}

/**
 * Shared dual-pane path header for all 2-side AutoCompare v2 views.
 * Includes per-side recent path history, refresh, browse, and optional save.
 */
export default function V2DualPathBar({
  leftValue,
  rightValue,
  onLeftChange,
  onRightChange,
  onSubmit,
  leftPlaceholder = "Left path…",
  rightPlaceholder = "Right path…",
  directory = false,
  splitPct = 50,
  onSaveSide,
  onRefresh,
  onBrowseUnavailable,
  leftMeta,
  rightMeta,
}: V2DualPathBarProps): React.JSX.Element {
  const [history, setHistory] = useState<PathHistoryState>(() => loadPathHistory());
  const [openHistorySide, setOpenHistorySide] = useState<"left" | "right" | null>(null);

  useEffect(() => {
    if (!openHistorySide) return;
    const close = (): void => setOpenHistorySide(null);
    window.addEventListener("click", close);
    return () => window.removeEventListener("click", close);
  }, [openHistorySide]);

  const submitPaths = (l: string, r: string): void => {
    const lt = l.trim();
    const rt = r.trim();
    setHistory((prev) => {
      let next = prev;
      if (lt) next = recordPathHistory(next, "left", lt);
      if (rt) next = recordPathHistory(next, "right", rt);
      return next;
    });
    onSubmit(lt, rt);
  };

  const handleBrowse = async (side: "left" | "right"): Promise<void> => {
    const picked = await browsePath(directory);
    if (!picked) {
      if (
        typeof window !== "undefined" &&
        !("__TAURI_INTERNALS__" in window) &&
        !("__TAURI__" in window)
      ) {
        onBrowseUnavailable?.();
      }
      return;
    }
    const nextL = side === "left" ? picked : leftValue;
    const nextR = side === "right" ? picked : rightValue;
    if (side === "left") onLeftChange(picked);
    else onRightChange(picked);
    submitPaths(nextL, nextR);
  };

  return (
    <form
      onSubmit={(e) => {
        e.preventDefault();
        submitPaths(leftValue, rightValue);
      }}
      style={{ gridTemplateColumns: `${splitPct}fr ${100 - splitPct}fr` }}
      className="grid shrink-0 border-b border-[var(--v2-border)] bg-[var(--v2-surface)]"
    >
      {(["left", "right"] as const).map((side) => {
        const val = side === "left" ? leftValue : rightValue;
        const setVal = side === "left" ? onLeftChange : onRightChange;
        const placeholder = side === "left" ? leftPlaceholder : rightPlaceholder;
        const meta = side === "left" ? leftMeta : rightMeta;
        const sideHistory = history[side];
        return (
          <div
            key={side}
            className={`relative flex flex-col gap-1.5 px-3 py-2 ${
              side === "left" ? "border-r border-[var(--v2-border)]" : ""
            }`}
          >
            <div className="flex items-center gap-1.5">
              <span
                aria-hidden="true"
                className="v2-mono inline-flex h-6 w-6 shrink-0 items-center justify-center rounded-lg bg-[var(--v2-surface-subtle)] text-[10.5px] font-semibold uppercase text-[var(--v2-fg-muted)]"
              >
                {side === "left" ? "L" : "R"}
              </span>
              <input
                type="text"
                data-testid={`v2/path-${side}`}
                value={val}
                onChange={(e) => setVal(e.target.value)}
                placeholder={placeholder}
                className="v2-mono h-7 min-w-0 flex-1 rounded-xl border border-[var(--v2-border)] bg-[var(--v2-bg)] px-2.5 text-[11.5px] text-[var(--v2-fg)] outline-none transition-colors placeholder:text-[var(--v2-fg-muted)] focus:border-[var(--v2-accent)] focus:bg-[var(--v2-surface)] focus:ring-2 focus:ring-[var(--v2-accent-ring)]"
              />
              <button
                type="button"
                data-testid={`v2/path-history-${side}`}
                title={`Recent ${side} paths`}
                aria-label={`Recent ${side} paths`}
                onClick={(e) => {
                  e.stopPropagation();
                  setOpenHistorySide((cur) => (cur === side ? null : side));
                }}
                className="inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-lg border border-[var(--v2-border)] bg-[var(--v2-surface)] text-[var(--v2-fg-secondary)] shadow-sm transition-colors hover:border-[var(--v2-border-strong)] hover:bg-[var(--v2-surface-subtle)] hover:text-[var(--v2-fg)]"
              >
                <History size={13} />
              </button>
              {onRefresh ? (
                <button
                  type="button"
                  data-testid={`v2/path-refresh-${side}`}
                  title={`Refresh ${side} pane`}
                  aria-label={`Refresh ${side} pane`}
                  onClick={() => onRefresh()}
                  className="inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-lg border border-[var(--v2-border)] bg-[var(--v2-surface)] text-[var(--v2-fg-secondary)] shadow-sm transition-colors hover:border-[var(--v2-border-strong)] hover:bg-[var(--v2-surface-subtle)] hover:text-[var(--v2-fg)]"
                >
                  <RefreshCw size={12.5} />
                </button>
              ) : null}
              <button
                type="button"
                title={`Browse ${side} ${directory ? "folder" : "file"}`}
                aria-label={`Browse ${side} ${directory ? "folder" : "file"}`}
                onClick={() => void handleBrowse(side)}
                className="inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-lg border border-[var(--v2-border)] bg-[var(--v2-surface)] text-[var(--v2-fg-secondary)] shadow-sm transition-colors hover:border-[var(--v2-border-strong)] hover:bg-[var(--v2-surface-subtle)] hover:text-[var(--v2-fg)]"
              >
                <FolderOpen size={13.5} />
              </button>
              {onSaveSide ? (
                <button
                  type="button"
                  title={`Save ${side} file`}
                  aria-label={`Save ${side} file`}
                  onClick={() => onSaveSide(side)}
                  className="inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-lg border border-[var(--v2-border)] bg-[var(--v2-surface)] text-[var(--v2-fg-secondary)] shadow-sm transition-colors hover:border-[var(--v2-border-strong)] hover:bg-[var(--v2-surface-subtle)] hover:text-[var(--v2-fg)]"
                >
                  <Save size={13.5} />
                </button>
              ) : null}
            </div>

            {openHistorySide === side ? (
              <div
                data-testid={`v2/path-history-menu-${side}`}
                onClick={(e) => e.stopPropagation()}
                className="absolute left-10 right-3 top-10 z-40 max-h-48 overflow-y-auto rounded-xl border border-[var(--v2-border)] bg-[var(--v2-surface)] py-1 shadow-lg"
              >
                {sideHistory.length === 0 ? (
                  <div className="px-3 py-1.5 text-[11px] text-[var(--v2-fg-muted)]">
                    No recent {side} paths yet
                  </div>
                ) : (
                  sideHistory.map((item) => (
                    <button
                      key={item}
                      type="button"
                      onClick={() => {
                        setOpenHistorySide(null);
                        setVal(item);
                        submitPaths(side === "left" ? item : leftValue, side === "right" ? item : rightValue);
                      }}
                      className="v2-mono block w-full truncate px-3 py-1.5 text-left text-[11px] text-[var(--v2-fg)] hover:bg-[var(--v2-accent-soft)]"
                    >
                      {item}
                    </button>
                  ))
                )}
              </div>
            ) : null}

            {meta ? (
              <div className="v2-mono flex flex-wrap items-center gap-3 pl-7 text-[10.5px] text-[var(--v2-fg-muted)]">
                {meta}
              </div>
            ) : null}
          </div>
        );
      })}
      <button type="submit" className="sr-only" tabIndex={-1}>
        Compare paths
      </button>
    </form>
  );
}
