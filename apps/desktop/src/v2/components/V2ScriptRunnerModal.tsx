import React, { useState } from "react";
import { Play, Terminal } from "lucide-react";
import { scriptRun } from "../../ipc/script";
import type { ScriptRunReport } from "../../ipc/script";
import V2Modal from "./V2Modal";

export interface V2ScriptRunnerModalProps {
  readonly open: boolean;
  readonly onClose: () => void;
  readonly initialLeft?: string;
  readonly initialRight?: string;
}

const DEFAULT_SCRIPT_TEMPLATE = (left: string, right: string): string =>
  `# AutoCompare Automation Script (BCScript-compatible)
load "${left || "tools/parity-harness/fixtures/t_left.txt"}" "${right || "tools/parity-harness/fixtures/t_right.txt"}"
criteria ignore-space
compare
# text-report output-to:/tmp/autocompare-report.md
# sync mirror dry-run
`;

export default function V2ScriptRunnerModal({
  open,
  onClose,
  initialLeft = "",
  initialRight = "",
}: V2ScriptRunnerModalProps): React.JSX.Element | null {
  const [script, setScript] = useState(() => DEFAULT_SCRIPT_TEMPLATE(initialLeft, initialRight));
  const [dryRun, setDryRun] = useState(true);
  const [running, setRunning] = useState(false);
  const [report, setReport] = useState<ScriptRunReport | null>(null);
  const [error, setError] = useState<string | null>(null);

  const handleRun = async (): Promise<void> => {
    setRunning(true);
    setError(null);
    try {
      const res = await scriptRun(script, dryRun);
      setReport(res);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setRunning(false);
    }
  };

  return (
    <V2Modal
      open={open}
      title="Run Automation Script"
      subtitle="BCScript-compatible batch runner (load, filter, criteria, compare, sync, text-report, folder-report)"
      onClose={onClose}
      widthClass="max-w-2xl"
    >
      <div data-testid="v2/script-runner-modal" className="space-y-3 p-4">
        <div className="flex items-center justify-between gap-2 text-[11.5px] text-[var(--v2-fg-secondary)]">
          <span className="inline-flex items-center gap-1.5 font-medium">
            <Terminal size={13} /> Script Commands
          </span>
          <label className="inline-flex cursor-pointer items-center gap-1.5 select-none">
            <input
              type="checkbox"
              checked={dryRun}
              onChange={(e) => setDryRun(e.target.checked)}
              className="accent-[var(--v2-accent)]"
            />
            <span>Dry-run (preview only, no writes)</span>
          </label>
        </div>

        <textarea
          data-testid="v2/script-editor"
          aria-label="Automation script source"
          value={script}
          onChange={(e) => setScript(e.target.value)}
          rows={8}
          spellCheck={false}
          className="v2-mono w-full rounded-xl border border-[var(--v2-border)] bg-[var(--v2-bg)] p-3 text-[12px] leading-relaxed text-[var(--v2-fg)] outline-none focus:border-[var(--v2-accent)] focus:ring-2 focus:ring-[var(--v2-accent-ring)]"
        />

        {error ? (
          <div className="rounded-lg border border-[var(--v2-del-fg)]/30 bg-[var(--v2-del-bg)] px-3 py-2 text-[12px] text-[var(--v2-del-fg)]">
            {error}
          </div>
        ) : null}

        {report ? (
          <div
            data-testid="v2/script-output"
            className="overflow-hidden rounded-xl border border-[var(--v2-border)] bg-[var(--v2-surface-subtle)]"
          >
            <div className="flex items-center justify-between border-b border-[var(--v2-border-subtle)] px-3 py-1.5 text-[11px] font-semibold">
              <span
                style={{
                  color: report.ok ? "var(--v2-ins-fg)" : "var(--v2-del-fg)",
                }}
              >
                {report.ok ? "Completed" : "Failed"} · {report.stepsExecuted} steps · {report.elapsedMs}ms
                {report.dryRun ? " (dry-run)" : ""}
              </span>
              {report.outputs.length > 0 ? (
                <span className="v2-mono text-[10.5px] text-[var(--v2-fg-muted)]">
                  {report.outputs.length} output{report.outputs.length === 1 ? "" : "s"}
                </span>
              ) : null}
            </div>
            <div className="v2-mono max-h-[180px] overflow-y-auto p-2 text-[11px] leading-5">
              {report.logs.map((entry, i) => (
                <div key={`${entry.line}-${i}`} className="flex items-start gap-2 px-1 py-0.5">
                  <span className="w-7 shrink-0 text-right text-[var(--v2-fg-muted)]">L{entry.line}</span>
                  <span
                    className="w-12 shrink-0 font-semibold uppercase"
                    style={{
                      color:
                        entry.status === "ok"
                          ? "var(--v2-ins-fg)"
                          : entry.status === "error"
                            ? "var(--v2-del-fg)"
                            : "var(--v2-chg-fg)",
                    }}
                  >
                    {entry.status}
                  </span>
                  <span className="min-w-0 flex-1 break-all text-[var(--v2-fg)]">{entry.message}</span>
                </div>
              ))}
            </div>
          </div>
        ) : null}

        <div className="flex items-center justify-end gap-2 pt-1">
          <button type="button" onClick={onClose} className="v2-btn h-8 px-3 text-[12px]">
            Close
          </button>
          <button
            type="button"
            data-testid="v2/script-run-btn"
            disabled={running || !script.trim()}
            onClick={() => void handleRun()}
            className="inline-flex h-8 items-center gap-1.5 rounded-lg bg-[var(--v2-accent-fill)] px-3.5 text-[12px] font-medium text-white shadow-sm transition-opacity hover:opacity-95 disabled:opacity-50"
          >
            <Play size={12.5} />
            {running ? "Running…" : dryRun ? "Preview Script" : "Run Script"}
          </button>
        </div>
      </div>
    </V2Modal>
  );
}
