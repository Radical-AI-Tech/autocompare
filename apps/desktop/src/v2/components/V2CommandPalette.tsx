import React, { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { CornerDownLeft, Search, X } from "lucide-react";

export interface PaletteCommand {
  readonly id: string;
  readonly label: string;
  readonly category: string;
  readonly shortcut?: string;
  readonly run: () => void;
}

export interface V2CommandPaletteProps {
  readonly open: boolean;
  readonly commands: readonly PaletteCommand[];
  readonly onClose: () => void;
}

function scoreCommand(cmd: PaletteCommand, tokens: readonly string[], fullQuery: string): number {
  const labelLower = cmd.label.toLowerCase();
  const catLower = cmd.category.toLowerCase();
  const combined = `${labelLower} ${catLower}`;
  for (const t of tokens) {
    if (!combined.includes(t)) return -1;
  }
  if (labelLower === fullQuery) return 100;
  if (labelLower.startsWith(fullQuery)) return 80;
  if (labelLower.includes(fullQuery)) return 60;
  return 40;
}

function renderHighlighted(text: string, tokens: readonly string[], selected: boolean): React.ReactNode {
  if (tokens.length === 0) return text;
  const escaped = tokens
    .filter((t) => t.length > 0)
    .map((t) => t.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
  if (escaped.length === 0) return text;
  const re = new RegExp(`(${escaped.join("|")})`, "ig");
  const parts = text.split(re);
  if (parts.length <= 1) return text;
  return parts.map((part, i) => {
    if (i % 2 === 1) {
      return (
        <mark
          key={i}
          className={`rounded-[3px] px-0.5 font-semibold ${
            selected
              ? "bg-white/25 text-white"
              : "bg-[var(--v2-accent-soft)] text-[var(--v2-accent)]"
          }`}
        >
          {part}
        </mark>
      );
    }
    return <React.Fragment key={i}>{part}</React.Fragment>;
  });
}

/**
 * Raycast / Zed-style Cmd+K Command Palette for AutoCompare v2.
 */
export default function V2CommandPalette({
  open,
  commands,
  onClose,
}: V2CommandPaletteProps): React.JSX.Element | null {
  const [query, setQuery] = useState("");
  const [idx, setIdx] = useState(0);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const listRef = useRef<HTMLDivElement | null>(null);
  const previousFocusRef = useRef<HTMLElement | null>(null);
  const lastMousePosRef = useRef<{ x: number; y: number } | null>(null);

  useLayoutEffect(() => {
    if (open) {
      previousFocusRef.current =
        document.activeElement instanceof HTMLElement ? document.activeElement : null;
      setQuery("");
      setIdx(0);
      lastMousePosRef.current = null;
      inputRef.current?.focus({ preventScroll: true });
    }
  }, [open]);

  const queryTokens = useMemo(
    () =>
      query
        .trim()
        .toLowerCase()
        .split(/\s+/)
        .filter((t) => t.length > 0),
    [query],
  );

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (queryTokens.length === 0) return commands;
    return commands
      .map((cmd, order) => ({ cmd, order, score: scoreCommand(cmd, queryTokens, q) }))
      .filter((x) => x.score >= 0)
      .sort((a, b) => b.score - a.score || a.order - b.order)
      .map((x) => x.cmd);
  }, [commands, query, queryTokens]);

  useEffect(() => {
    if (!open || !listRef.current) return;
    const activeEl = listRef.current.querySelector<HTMLElement>(`[data-palette-idx="${idx}"]`);
    activeEl?.scrollIntoView({ block: "nearest" });
  }, [open, idx, filtered.length]);

  if (!open) return null;

  const closeAndRestoreFocus = (): void => {
    onClose();
    const prev = previousFocusRef.current;
    previousFocusRef.current = null;
    if (prev && prev.isConnected) {
      requestAnimationFrame(() => prev.focus({ preventScroll: true }));
    }
  };

  const execute = (cmd: PaletteCommand | undefined): void => {
    if (!cmd) return;
    previousFocusRef.current = null;
    onClose();
    cmd.run();
  };

  return (
    <div
      role="dialog"
      data-testid="v2/command-palette"
      aria-modal="true"
      aria-label="Command palette"
      className="fixed inset-0 z-50 flex select-none items-start justify-center bg-black/40 pt-[14vh] backdrop-blur-[2px]"
      onClick={closeAndRestoreFocus}
    >
      <div
        style={{ boxShadow: "var(--v2-shadow-spotlight)" }}
        className="w-full max-w-xl overflow-hidden rounded-2xl border border-[var(--v2-border-strong)] bg-[var(--v2-surface)]"
        onClick={(e) => e.stopPropagation()}
      >
        {/* Search Input Header */}
        <div className="flex items-center gap-3 border-b border-[var(--v2-border-subtle)] px-4 py-3">
          <Search size={16} className="shrink-0 text-[var(--v2-accent)]" />
          <input
            ref={inputRef}
            type="text"
            autoComplete="off"
            autoCorrect="off"
            spellCheck={false}
            value={query}
            onChange={(e) => {
              setQuery(e.target.value);
              setIdx(0);
            }}
            onKeyDown={(e) => {
              const mod = e.metaKey || e.ctrlKey;
              if (mod && !e.shiftKey && !e.altKey && e.key.toLowerCase() === "a") {
                e.preventDefault();
                e.currentTarget.select();
                return;
              }
              if (e.key === "Escape") {
                e.preventDefault();
                closeAndRestoreFocus();
              } else if (e.key === "ArrowDown" || (e.key === "Tab" && !e.shiftKey)) {
                e.preventDefault();
                setIdx((i) => (filtered.length > 0 ? (i + 1) % filtered.length : 0));
              } else if (e.key === "ArrowUp" || (e.key === "Tab" && e.shiftKey)) {
                e.preventDefault();
                setIdx((i) => (filtered.length > 0 ? (i - 1 + filtered.length) % filtered.length : 0));
              } else if (e.key === "PageDown") {
                e.preventDefault();
                setIdx((i) => (filtered.length > 0 ? Math.min(filtered.length - 1, i + 8) : 0));
              } else if (e.key === "PageUp") {
                e.preventDefault();
                setIdx((i) => (filtered.length > 0 ? Math.max(0, i - 8) : 0));
              } else if (e.key === "Home" && mod) {
                e.preventDefault();
                setIdx(0);
              } else if (e.key === "End" && mod) {
                e.preventDefault();
                setIdx(Math.max(0, filtered.length - 1));
              } else if (e.key === "Enter") {
                e.preventDefault();
                execute(filtered[idx]);
              }
            }}
            placeholder="Type a command or comparison mode…"
            className="v2-bare-input w-full select-text bg-transparent text-[14px] text-[var(--v2-fg)] outline-none placeholder:text-[var(--v2-fg-muted)]"
          />
          {query.length > 0 ? (
            <button
              type="button"
              aria-label="Clear search"
              onClick={() => {
                setQuery("");
                setIdx(0);
                inputRef.current?.focus({ preventScroll: true });
              }}
              className="inline-flex h-5 w-5 shrink-0 items-center justify-center rounded-md text-[var(--v2-fg-muted)] hover:bg-[var(--v2-surface-subtle)] hover:text-[var(--v2-fg)]"
            >
              <X size={13} />
            </button>
          ) : null}
          <kbd className="v2-mono shrink-0 rounded-md border border-[var(--v2-border)] bg-[var(--v2-bg)] px-1.5 py-0.5 text-[10px] text-[var(--v2-fg-muted)]">
            Esc
          </kbd>
        </div>

        {/* Fixed-Height Results List (8 * 38px rows + 16px vertical padding = 320px, zero half-row clipping) */}
        <div ref={listRef} className="h-[320px] overflow-y-auto px-2 py-2">
          {filtered.length === 0 ? (
            <div className="flex h-full flex-col items-center justify-center gap-1 text-center">
              <p className="text-[12.5px] font-medium text-[var(--v2-fg-secondary)]">
                No matching commands
              </p>
              <p className="text-[11px] text-[var(--v2-fg-muted)]">
                Try searching for a view, action, or shortcut.
              </p>
            </div>
          ) : (
            filtered.map((cmd, i) => {
              const selected = i === idx;
              return (
                <button
                  key={cmd.id}
                  type="button"
                  data-palette-idx={i}
                  onMouseMove={(e) => {
                    const last = lastMousePosRef.current;
                    if (last && last.x === e.clientX && last.y === e.clientY) return;
                    lastMousePosRef.current = { x: e.clientX, y: e.clientY };
                    if (idx !== i) setIdx(i);
                  }}
                  onClick={() => execute(cmd)}
                  className={`flex h-[38px] w-full items-center justify-between rounded-xl px-3 text-left text-[12.5px] ${
                    selected
                      ? "bg-[var(--v2-accent-fill)] text-white"
                      : "text-[var(--v2-fg)] hover:bg-[var(--v2-surface-subtle)]"
                  }`}
                >
                  <div className="flex min-w-0 items-center gap-2.5">
                    <span
                      className={`w-[62px] shrink-0 truncate text-[10.5px] font-medium ${
                        selected ? "text-white/80" : "text-[var(--v2-fg-muted)]"
                      }`}
                    >
                      {cmd.category}
                    </span>
                    <span className="truncate font-medium">
                      {renderHighlighted(cmd.label, queryTokens, selected)}
                    </span>
                  </div>
                  <div className="flex shrink-0 items-center gap-2">
                    {cmd.shortcut ? (
                      <kbd
                        className={`v2-mono rounded-md px-1.5 py-0.5 text-[10px] ${
                          selected
                            ? "bg-white/20 text-white"
                            : "border border-[var(--v2-border)] bg-[var(--v2-bg)] text-[var(--v2-fg-muted)]"
                        }`}
                      >
                        {cmd.shortcut}
                      </kbd>
                    ) : selected ? (
                      <CornerDownLeft size={12} className="text-white/80" />
                    ) : null}
                  </div>
                </button>
              );
            })
          )}
        </div>

        {/* Footer Hints */}
        <div className="flex items-center justify-between border-t border-[var(--v2-border-subtle)] bg-[var(--v2-surface-subtle)]/70 px-4 py-2 text-[11px] text-[var(--v2-fg-muted)]">
          <span className="v2-mono">
            {filtered.length} {filtered.length === 1 ? "command" : "commands"}
          </span>
          <span className="flex items-center gap-3">
            <span>↑↓ Navigate</span>
            <span>↵ Run</span>
            <span>Esc Close</span>
          </span>
        </div>
      </div>
    </div>
  );
}
