import { invoke } from "./client";

export interface ScriptStepLog {
  readonly line: number;
  readonly command: string;
  readonly status: "ok" | "error" | "skipped";
  readonly message: string;
}

export interface ScriptRunReport {
  readonly ok: boolean;
  readonly stepsExecuted: number;
  readonly dryRun: boolean;
  readonly elapsedMs: number;
  readonly logs: readonly ScriptStepLog[];
  readonly outputs: readonly string[];
}

export async function scriptRun(
  script: string,
  dryRun = false,
): Promise<ScriptRunReport> {
  return invoke<ScriptRunReport>("script_run", {
    script,
    dry_run: dryRun,
    dryRun,
  });
}
