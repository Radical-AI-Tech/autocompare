import React, { useCallback, useEffect, useMemo, useRef } from "react";
import type { TextRowKind, TextSide } from "../../../ipc/text";

export interface NotepadSelectionRange {
  readonly start: number;
  readonly end: number;
  readonly direction?: "forward" | "backward";
}

export interface NotepadExitContext {
  readonly scrollTop: number;
  readonly restoreCaret?: {
    readonly side: TextSide;
    readonly lineIdx: number;
    readonly col: number;
  } | null;
}

export interface V2TextNotepadPaneProps {
  readonly leftText: string;
  readonly rightText: string;
  readonly leftStatuses: ReadonlyMap<number, TextRowKind>;
  readonly rightStatuses: ReadonlyMap<number, TextRowKind>;
  readonly splitPct: number;
  readonly dragging: boolean;
  readonly autoFocusSide?: TextSide | null;
  readonly autoSelectAll?: boolean;
  readonly autoSelection?: NotepadSelectionRange | null;
  readonly initialScrollTop?: number;
  readonly focusNonce?: number;
  /** Allow automatic idle/post-cut return to Aligned Diff (false when both sides are blank scratchpad). */
  readonly allowAutoReturn?: boolean;
  readonly onLeftChange: (next: string) => void;
  readonly onRightChange: (next: string) => void;
  readonly onExitNotepad?: (ctx?: NotepadExitContext) => void;
  readonly onStartDrag: (e: React.MouseEvent) => void;
  readonly onResetSplit: () => void;
}

function offsetToLineCol(text: string, offset: number): { lineIdx: number; col: number } {
  const clamped = Math.max(0, Math.min(text.length, offset));
  let lineIdx = 0;
  let lastNewline = -1;
  for (let i = 0; i < clamped; i += 1) {
    if (text.charCodeAt(i) === 10) {
      lineIdx += 1;
      lastNewline = i;
    }
  }
  return { lineIdx, col: clamped - lastNewline - 1 };
}

function lineBgForStatus(kind: TextRowKind | undefined, side: TextSide): string | undefined {
  if (!kind || kind === "equal") return undefined;
  if (kind === "changed") return "var(--v2-chg-bg)";
  if (kind === "leftOnly" && side === "left") return "var(--v2-del-bg)";
  if (kind === "rightOnly" && side === "right") return "var(--v2-ins-bg)";
  return undefined;
}

function gutterAccentForStatus(kind: TextRowKind | undefined, side: TextSide): string {
  if (!kind || kind === "equal") return "transparent";
  if (kind === "changed") return "var(--v2-ruler-chg)";
  if (kind === "leftOnly" && side === "left") return "var(--v2-ruler-del)";
  if (kind === "rightOnly" && side === "right") return "var(--v2-ruler-ins)";
  return "transparent";
}

interface SingleNotepadSideProps {
  readonly side: TextSide;
  readonly value: string;
  readonly statuses: ReadonlyMap<number, TextRowKind>;
  readonly placeholder: string;
  readonly shouldAutoFocus: boolean;
  readonly shouldSelectAll: boolean;
  readonly autoSelection: NotepadSelectionRange | null;
  readonly initialScrollTop: number;
  readonly focusNonce: number;
  readonly onChange: (next: string) => void;
  readonly onCutEvent: (side: TextSide) => void;
  readonly onActivity: (side: TextSide, isSelectionCollapsed: boolean) => void;
  readonly onEscapeExit: (side: TextSide) => void;
  readonly onScrollSync?: (scrollTop: number) => void;
  readonly externalScrollTopRef?: React.MutableRefObject<HTMLTextAreaElement | null>;
}

function SingleNotepadSide({
  side,
  value,
  statuses,
  placeholder,
  shouldAutoFocus,
  shouldSelectAll,
  autoSelection,
  initialScrollTop,
  focusNonce,
  onChange,
  onCutEvent,
  onActivity,
  onEscapeExit,
  onScrollSync,
  externalScrollTopRef,
}: SingleNotepadSideProps): React.JSX.Element {
  const textareaRef = useRef<HTMLTextAreaElement | null>(null);
  const gutterRef = useRef<HTMLDivElement | null>(null);
  const backdropRef = useRef<HTMLDivElement | null>(null);

  const lines = useMemo(() => (value.length === 0 ? [""] : value.split("\n")), [value]);

  useEffect(() => {
    const el = textareaRef.current;
    if (!el) return;
    if (initialScrollTop > 0) {
      el.scrollTop = initialScrollTop;
      if (gutterRef.current) gutterRef.current.scrollTop = initialScrollTop;
      if (backdropRef.current) backdropRef.current.scrollTop = initialScrollTop;
    }
    if (!shouldAutoFocus) return;
    el.focus({ preventScroll: true });
    if (shouldSelectAll) {
      el.select();
    } else if (autoSelection) {
      const start = Math.max(0, Math.min(el.value.length, autoSelection.start));
      const end = Math.max(0, Math.min(el.value.length, autoSelection.end));
      el.setSelectionRange(start, end, autoSelection.direction ?? "forward");
    }
  }, [shouldAutoFocus, shouldSelectAll, autoSelection, initialScrollTop, focusNonce]);

  const handleScroll = (e: React.UIEvent<HTMLTextAreaElement>): void => {
    const top = e.currentTarget.scrollTop;
    const left = e.currentTarget.scrollLeft;
    if (gutterRef.current) gutterRef.current.scrollTop = top;
    if (backdropRef.current) {
      backdropRef.current.scrollTop = top;
      backdropRef.current.scrollLeft = left;
    }
    onScrollSync?.(top);
  };

  const handleKeyDown = (e: React.KeyboardEvent<HTMLTextAreaElement>): void => {
    const mod = e.metaKey || e.ctrlKey;
    if (mod && !e.shiftKey && !e.altKey && e.key.toLowerCase() === "a") {
      e.preventDefault();
      e.currentTarget.select();
      onActivity(side, false);
      return;
    }
    if (e.key === "Escape") {
      e.preventDefault();
      e.currentTarget.blur();
      onEscapeExit(side);
      return;
    }
    if (e.key === "Tab" && !mod && !e.altKey) {
      e.preventDefault();
      const el = e.currentTarget;
      const start = el.selectionStart ?? 0;
      const end = el.selectionEnd ?? start;
      const next = `${value.slice(0, start)}  ${value.slice(end)}`;
      onChange(next);
      onActivity(side, true);
      requestAnimationFrame(() => {
        el.setSelectionRange(start + 2, start + 2);
      });
    }
  };

  return (
    <div className="relative flex h-full min-h-0 min-w-0 flex-1 overflow-hidden bg-[var(--v2-surface)]">
      {/* Pixel-matched 64px Gutter (22px action rail + 42px line number) matching V2TextDiffRow */}
      <div
        ref={gutterRef}
        aria-hidden="true"
        className="v2-mono w-[64px] shrink-0 overflow-hidden border-r border-[var(--v2-border-subtle)] bg-[var(--v2-surface-subtle)] py-0 text-right text-[11px] leading-[21px] text-[var(--v2-fg-muted)] select-none"
      >
        {lines.map((_, idx) => {
          const accent = gutterAccentForStatus(statuses.get(idx), side);
          return (
            <div
              key={idx}
              style={{ borderLeftColor: accent }}
              className="h-[21px] border-l-2 pr-2"
            >
              {idx + 1}
            </div>
          );
        })}
      </div>

      {/* Editor Area: Pixel-matched py-0 px-2 Live Diff Backdrop + Native Transparent Textarea */}
      <div className="relative min-h-0 min-w-0 flex-1 overflow-hidden">
        <div
          ref={backdropRef}
          aria-hidden="true"
          className="v2-mono pointer-events-none absolute inset-0 overflow-hidden py-0 text-[12px] leading-[21px]"
        >
          {lines.map((line, idx) => {
            const bg = lineBgForStatus(statuses.get(idx), side);
            return (
              <div
                key={idx}
                style={bg ? { backgroundColor: bg } : undefined}
                className="h-[21px] whitespace-pre px-2 text-transparent"
              >
                {line.length > 0 ? line : " "}
              </div>
            );
          })}
        </div>

        <textarea
          ref={(el) => {
            textareaRef.current = el;
            if (externalScrollTopRef) externalScrollTopRef.current = el;
          }}
          data-testid={`v2/text-notepad-${side}`}
          aria-label={side === "left" ? "Left text editor" : "Right text editor"}
          value={value}
          onChange={(e) => {
            onChange(e.target.value);
            const el = e.currentTarget;
            onActivity(side, (el.selectionStart ?? 0) === (el.selectionEnd ?? 0));
          }}
          onSelect={(e) => {
            const el = e.currentTarget;
            onActivity(side, (el.selectionStart ?? 0) === (el.selectionEnd ?? 0));
          }}
          onCut={() => onCutEvent(side)}
          onScroll={handleScroll}
          onKeyDown={handleKeyDown}
          placeholder={placeholder}
          spellCheck={false}
          wrap="off"
          className="v2-mono v2-bare-input relative z-10 h-full w-full resize-none overflow-auto bg-transparent px-2 py-0 text-[12px] leading-[21px] text-[var(--v2-fg)] placeholder:text-[var(--v2-fg-muted)]/70"
        />
      </div>
    </div>
  );
}

/**
 * Pixel-locked side-by-side Notepad editor panes matching V2TextDiffRow's
 * exact 64px gutter, 6px splitter, and 21px line metrics so seamless
 * auto-switching between Notepad and Aligned Diff happens with zero visual shift.
 */
export default function V2TextNotepadPane({
  leftText,
  rightText,
  leftStatuses,
  rightStatuses,
  splitPct,
  dragging,
  autoFocusSide = null,
  autoSelectAll = false,
  autoSelection = null,
  initialScrollTop = 0,
  focusNonce = 0,
  allowAutoReturn = true,
  onLeftChange,
  onRightChange,
  onExitNotepad,
  onStartDrag,
  onResetSplit,
}: V2TextNotepadPaneProps): React.JSX.Element {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const leftAreaRef = useRef<HTMLTextAreaElement | null>(null);
  const rightAreaRef = useRef<HTMLTextAreaElement | null>(null);
  const syncingRef = useRef(false);
  const autoReturnTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const exitingRef = useRef(false);

  const cancelAutoReturn = useCallback((): void => {
    if (autoReturnTimerRef.current !== null) {
      clearTimeout(autoReturnTimerRef.current);
      autoReturnTimerRef.current = null;
    }
  }, []);

  useEffect(() => () => cancelAutoReturn(), [cancelAutoReturn]);

  const buildExitContext = useCallback(
    (side: TextSide | null, includeCaret: boolean): NotepadExitContext => {
      const area = side === "right" ? rightAreaRef.current : leftAreaRef.current;
      const scrollTop = area?.scrollTop ?? leftAreaRef.current?.scrollTop ?? 0;
      if (!includeCaret || !side || !area) {
        return { scrollTop, restoreCaret: null };
      }
      const pos = offsetToLineCol(area.value, area.selectionStart ?? 0);
      return {
        scrollTop,
        restoreCaret: { side, lineIdx: pos.lineIdx, col: pos.col },
      };
    },
    [],
  );

  const scheduleAutoReturn = useCallback(
    (side: TextSide, delayMs: number): void => {
      cancelAutoReturn();
      if (!allowAutoReturn || !onExitNotepad) return;
      autoReturnTimerRef.current = setTimeout(() => {
        autoReturnTimerRef.current = null;
        if (exitingRef.current) return;
        const area = side === "right" ? rightAreaRef.current : leftAreaRef.current;
        if (!area) return;
        // Never interrupt while user holds an active multi-char selection
        if ((area.selectionStart ?? 0) !== (area.selectionEnd ?? 0)) return;
        exitingRef.current = true;
        onExitNotepad(buildExitContext(side, true));
      }, delayMs);
    },
    [allowAutoReturn, onExitNotepad, cancelAutoReturn, buildExitContext],
  );

  const handleCutEvent = useCallback(
    (side: TextSide): void => {
      // Quick post-cut return (280ms) once the cut completes and selection collapses
      scheduleAutoReturn(side, 280);
    },
    [scheduleAutoReturn],
  );

  const handleActivity = useCallback(
    (side: TextSide, isSelectionCollapsed: boolean): void => {
      if (!isSelectionCollapsed) {
        cancelAutoReturn();
        return;
      }
      // Return quickly (650ms) after an edit pause when selection is collapsed
      if (leftText.length > 0 || rightText.length > 0) {
        scheduleAutoReturn(side, 650);
      }
    },
    [cancelAutoReturn, scheduleAutoReturn, leftText.length, rightText.length],
  );

  const handleEscapeExit = useCallback(
    (side: TextSide): void => {
      cancelAutoReturn();
      if (exitingRef.current) return;
      exitingRef.current = true;
      onExitNotepad?.(buildExitContext(side, false));
    },
    [cancelAutoReturn, onExitNotepad, buildExitContext],
  );

  const syncScroll = (target: HTMLTextAreaElement | null, scrollTop: number): void => {
    if (syncingRef.current || !target) return;
    syncingRef.current = true;
    target.scrollTop = scrollTop;
    requestAnimationFrame(() => {
      syncingRef.current = false;
    });
  };

  const handleContainerBlur = (e: React.FocusEvent<HTMLDivElement>): void => {
    const nextFocus = e.relatedTarget as Node | null;
    if (nextFocus && containerRef.current?.contains(nextFocus)) return;
    cancelAutoReturn();
    if (exitingRef.current) return;
    if (leftText.length > 0 || rightText.length > 0) {
      exitingRef.current = true;
      onExitNotepad?.(buildExitContext(null, false));
    }
  };

  return (
    <div
      ref={containerRef}
      data-testid="v2/text-notepad-pane"
      onBlur={handleContainerBlur}
      style={{ gridTemplateColumns: `minmax(0, ${splitPct}fr) 6px minmax(0, ${100 - splitPct}fr)` }}
      className="grid h-full min-h-0 flex-1 overflow-hidden bg-[var(--v2-surface)]"
    >
      <SingleNotepadSide
        side="left"
        value={leftText}
        statuses={leftStatuses}
        placeholder="Type or paste left text here…"
        shouldAutoFocus={autoFocusSide === "left"}
        shouldSelectAll={autoFocusSide === "left" && autoSelectAll}
        autoSelection={autoFocusSide === "left" ? autoSelection : null}
        initialScrollTop={initialScrollTop}
        focusNonce={focusNonce}
        onChange={onLeftChange}
        onCutEvent={handleCutEvent}
        onActivity={handleActivity}
        onEscapeExit={handleEscapeExit}
        onScrollSync={(top) => syncScroll(rightAreaRef.current, top)}
        externalScrollTopRef={leftAreaRef}
      />
      <div
        role="separator"
        aria-orientation="vertical"
        title="Drag to resize panes (double-click to reset 50/50)"
        onMouseDown={onStartDrag}
        onDoubleClick={onResetSplit}
        className="group relative cursor-col-resize bg-[var(--v2-surface-subtle)]"
      >
        <span
          className={`absolute inset-y-0 left-1/2 -translate-x-1/2 transition-colors ${
            dragging
              ? "w-[2px] bg-[var(--v2-accent)]"
              : "w-px bg-[var(--v2-splitter)] group-hover:w-[2px] group-hover:bg-[var(--v2-accent)]"
          }`}
        />
      </div>
      <SingleNotepadSide
        side="right"
        value={rightText}
        statuses={rightStatuses}
        placeholder="Type or paste right text here…"
        shouldAutoFocus={autoFocusSide === "right"}
        shouldSelectAll={autoFocusSide === "right" && autoSelectAll}
        autoSelection={autoFocusSide === "right" ? autoSelection : null}
        initialScrollTop={initialScrollTop}
        focusNonce={focusNonce}
        onChange={onRightChange}
        onCutEvent={handleCutEvent}
        onActivity={handleActivity}
        onEscapeExit={handleEscapeExit}
        onScrollSync={(top) => syncScroll(leftAreaRef.current, top)}
        externalScrollTopRef={rightAreaRef}
      />
    </div>
  );
}
