import React, { useEffect, useState } from "react";
import { Download, ExternalLink, Heart, RefreshCw } from "lucide-react";
import appLogo from "../../assets/logo.png";
import { checkForAppUpdates, type UpdateCheckReport } from "../../ipc/updater.ts";
import { GITHUB_REPO_URL, openExternalLink } from "../utils/externalLinks.ts";
import V2Modal from "./V2Modal";

export interface V2AboutModalProps {
  readonly open: boolean;
  readonly version: string;
  readonly pluginCount: number;
  readonly onClose: () => void;
}

export default function V2AboutModal({
  open,
  version,
  pluginCount,
  onClose,
}: V2AboutModalProps): React.JSX.Element {
  const [checking, setChecking] = useState(false);
  const [report, setReport] = useState<UpdateCheckReport | null>(null);
  const [statusMsg, setStatusMsg] = useState<string | null>(null);

  useEffect(() => {
    if (!open) return;
    setChecking(false);
    setReport(null);
    setStatusMsg(null);
  }, [open]);

  const handleCheck = (): void => {
    setChecking(true);
    setStatusMsg(null);
    setReport(null);
    void (async () => {
      try {
        const rep = await checkForAppUpdates();
        setReport(rep);
        setStatusMsg(
          rep.updateAvailable
            ? `v${rep.latestVersion} available for ${rep.platform}`
            : `Up to date (v${rep.currentVersion})`,
        );
      } catch (e) {
        setStatusMsg(`Update check failed: ${e instanceof Error ? e.message : String(e)}`);
      } finally {
        setChecking(false);
      }
    })();
  };

  return (
    <V2Modal
      open={open}
      title="About AutoCompare"
      subtitle={`Version ${version}`}
      widthClass="max-w-md"
      onClose={onClose}
      footer={
        <button
          type="button"
          data-testid="v2/about-close"
          onClick={onClose}
          className="v2-btn v2-btn-primary"
        >
          Close
        </button>
      }
    >
      <div data-testid="v2/about-modal" className="flex flex-col items-center gap-3 py-2 text-center">
        <img
          src={appLogo}
          alt="AutoCompare logo"
          className="h-14 w-14 rounded-2xl border border-[var(--v2-border)] shadow-sm"
        />
        <div>
          <h3 className="text-[15px] font-semibold tracking-tight text-[var(--v2-fg)]">
            AutoCompare
          </h3>
          <p className="mt-0.5 text-[11.5px] text-[var(--v2-fg-muted)]">
            v{version} · MIT License · {pluginCount} comparator plugins
          </p>
        </div>
        <p className="max-w-sm text-[12px] leading-[18px] text-[var(--v2-fg-secondary)]">
          Fast, native-speed diff, merge, and folder synchronization for text, tables, binary hex,
          structured data, and media.
        </p>
        <div className="mt-1 flex flex-wrap items-center justify-center gap-2">
          <button
            type="button"
            data-testid="v2/about-check-updates"
            disabled={checking}
            onClick={handleCheck}
            className="v2-btn inline-flex items-center gap-1.5"
          >
            <RefreshCw size={13} className={checking ? "animate-spin" : ""} />
            {checking ? "Checking…" : "Check for Updates"}
          </button>
          <a
            href={GITHUB_REPO_URL}
            target="_blank"
            rel="noopener noreferrer"
            onClick={(e) => {
              openExternalLink(GITHUB_REPO_URL, e);
            }}
            className="v2-btn inline-flex items-center gap-1.5"
          >
            <ExternalLink size={13} />
            GitHub Repository
          </a>
          <a
            href={GITHUB_REPO_URL}
            target="_blank"
            rel="noopener noreferrer"
            onClick={(e) => {
              openExternalLink(GITHUB_REPO_URL, e);
            }}
            className="v2-btn inline-flex items-center gap-1.5"
          >
            <Heart size={13} className="text-rose-500" />
            Support on GitHub
          </a>
        </div>
        {statusMsg ? (
          <div
            data-testid="v2/about-update-status"
            className="flex flex-wrap items-center justify-center gap-2 rounded-lg border border-[var(--v2-border-subtle)] bg-[var(--v2-surface-subtle)] px-3 py-1.5 text-[11.5px] text-[var(--v2-fg-secondary)]"
          >
            <span>{statusMsg}</span>
            {report?.updateAvailable && report.downloadUrl ? (
              <a
                href={report.downloadUrl}
                target="_blank"
                rel="noopener noreferrer"
                onClick={(e) => {
                  openExternalLink(report.downloadUrl, e);
                }}
                className="v2-btn v2-btn-primary inline-flex h-[22px] items-center gap-1 px-2 text-[10.5px]"
              >
                <Download size={10.5} />
                Download v{report.latestVersion}
              </a>
            ) : null}
          </div>
        ) : null}
      </div>
    </V2Modal>
  );
}
