/**
 * Table (CSV) compare IPC surface.
 *
 * Wave 1b. Rust mirrors live in
 * `src-tauri/src/commands/table.rs` (all `serde` `camelCase`).
 * Wrappers follow the `src/ipc/client.ts` pattern: arg keys must match
 * the Rust parameter names exactly (`session`, `start_row`, `limit`,
 * `start_col`, `col_limit`, `query`, `by_key`).
 */

import { invoke } from "./client.ts";

/**
 * Per-side file metadata (byte length + modification timestamp).
 * Optional-tolerant for fixtures and older payloads.
 */
export interface TableFileMeta {
  readonly bytes: number;
  readonly mtimeUnix: number | null;
}

/** Rust mirror: `commands::table::TableSummary`. */
export interface TableSummary {
  readonly sessionId: string;
  readonly leftRows: number;
  readonly rightRows: number;
  readonly leftCols: number;
  readonly rightCols: number;
  readonly equal: boolean;
  readonly byKey: boolean;
  /** Total difference rows over the FULL tables (wave-69). */
  readonly diffRows: number;
  /** Effective key columns; empty means positional comparison. */
  readonly keyColumns: readonly number[];
  readonly leftMeta?: TableFileMeta | null;
  readonly rightMeta?: TableFileMeta | null;
  /** Sheet names when left file is an Excel `.xlsx` workbook. */
  readonly leftSheets?: readonly string[];
  /** Sheet names when right file is an Excel `.xlsx` workbook. */
  readonly rightSheets?: readonly string[];
  /** Active compared sheet name when either side is an `.xlsx` workbook. */
  readonly activeSheet?: string | null;
}

/** Rust mirror: `commands::table::TablePage`. */
export interface TablePage {
  readonly sessionId: string;
  readonly startRow: number;
  readonly limit: number;
  readonly startCol: number;
  readonly colLimit: number;
  readonly headerL: readonly string[];
  readonly headerR: readonly string[];
  readonly rowsL: readonly (readonly string[])[];
  readonly rowsR: readonly (readonly string[])[];
  readonly totalRowsL: number;
  readonly totalRowsR: number;
  readonly totalCols: number;
  readonly truncated: boolean;
}

/** Rust mirror: `commands::table::TableHit`. */
export interface TableHit {
  readonly side: "left" | "right";
  readonly row: number;
  readonly col: number;
  readonly value: string;
}

/**
 * Ignore flags for [`tableCompare`] (both default `false` = exact cell
 * match).
 *
 * Wave-164: optional `opts` extend the wire backward-compatibly (mirrors
 * the `textCompare` options pattern). Omitted (or both `false`) keeps
 * the legacy 4-field wire byte-identical. Passing a flag sends both
 * camelCase and snake_case spellings, matching the Rust command which
 * accepts either; the backend applies them to every cell comparison
 * (positional + key mode).
 *
 * Wave-C2c: optional `delimiter` (single-char string; omitted/empty =
 * `,`) plus numeric tolerance under three spellings
 * (`numericTolerance` / `numeric_tolerance` / `epsilon`, first `Some`
 * wins on the Rust side). A set tolerance lets near-equal numbers
 * compare equal; unset keeps the legacy wire byte-identical.
 */
export interface TableIgnoreOptions {
  readonly ignoreCase?: boolean;
  readonly ignoreSpace?: boolean;
  // snake_case spellings:
  readonly ignore_case?: boolean;
  readonly ignore_space?: boolean;
  // Wave-C2c engine-ready table options:
  readonly delimiter?: string;
  readonly numericTolerance?: number;
  readonly numeric_tolerance?: number;
  readonly epsilon?: number;
  /** Optional Excel `.xlsx` sheet name to compare. */
  readonly sheet?: string;
}

function tablePicOptsWire(opts: TableIgnoreOptions): {
  delimiter: string | null;
  numericTolerance: number | null;
  numeric_tolerance: number | null;
  epsilon: number | null;
} {
  const rawDelim = typeof opts.delimiter === "string" ? opts.delimiter : "";
  const pickNum = (v: unknown): number | null =>
    typeof v === "number" && Number.isFinite(v) ? v : null;
  // First Some wins on the Rust side; mirror that here so the last
  // request hook shows exactly what the backend will honor.
  const tol =
    pickNum(opts.numericTolerance) ?? pickNum(opts.numeric_tolerance) ?? pickNum(opts.epsilon);
  return {
    delimiter: rawDelim === "" ? null : rawDelim,
    numericTolerance: tol,
    numeric_tolerance: tol,
    epsilon: tol,
  };
}

export function tableCompare(
  left: string,
  right: string,
  byKey: boolean,
  keyColumns?: readonly number[],
  opts?: TableIgnoreOptions,
): Promise<TableSummary> {
  // Wave-164: optional `opts` carry ignore flags (case/space). Omitted
  // (or both `false`) keeps the legacy 4-field wire byte-identical.
  const cs = opts?.ignoreCase === true || opts?.ignore_case === true;
  const ws = opts?.ignoreSpace === true || opts?.ignore_space === true;
  // Wave-C2c: delimiter + numeric tolerance ride the same optional
  // `opts` (engine-ready, still omitted when unset).
  const pic = opts === undefined ? null : tablePicOptsWire(opts);
  const hasPic =
    pic !== null && (pic.delimiter !== null || pic.numericTolerance !== null);
  const sheet = typeof opts?.sheet === "string" && opts.sheet.trim().length > 0 ? opts.sheet.trim() : null;
  if (typeof window !== "undefined") {
    (window as unknown as Record<string, unknown>)["__TABLE_IGNORE_LAST__"] = {
      ignoreCase: cs,
      ignoreSpace: ws,
    };
    (window as unknown as Record<string, unknown>)["__TABLE_PICOPTS_LAST__"] = {
      delimiter: pic?.delimiter ?? null,
      numericTolerance: pic?.numericTolerance ?? null,
    };
  }
  const cols = keyColumns === undefined ? [] : [...keyColumns];
  if (!cs && !ws && !hasPic && sheet === null) {
    return invoke<TableSummary>("table_compare", {
      left,
      right,
      byKey,
      by_key: byKey,
      keyColumns: cols,
      key_columns: cols,
    });
  }
  return invoke<TableSummary>("table_compare", {
    left,
    right,
    byKey,
    by_key: byKey,
    keyColumns: cols,
    key_columns: cols,
    ignoreCase: cs,
    ignore_case: cs,
    ignoreSpace: ws,
    ignore_space: ws,
    ...(hasPic
      ? {
          delimiter: pic.delimiter,
          numericTolerance: pic.numericTolerance,
          numeric_tolerance: pic.numeric_tolerance,
          epsilon: pic.epsilon,
        }
      : {}),
    ...(sheet !== null ? { sheet } : {}),
  });
}

/** Serves one bounded cell window over both session tables. */
export function tableGetPage(
  session: string,
  startRow: number,
  limit: number,
  startCol: number,
  colLimit: number,
): Promise<TablePage> {
  return invoke<TablePage>("table_get_page", {
    session,
    startRow,
    start_row: startRow,
    limit,
    startCol,
    start_col: startCol,
    colLimit,
    col_limit: colLimit,
  });
}

/** Substring-searches both session tables (≤100 hits, left first). */
export function tableFind(session: string, query: string): Promise<TableHit[]> {
  return invoke<TableHit[]>("table_find", { session, query });
}

/** Rust mirror: `commands::table::TableEditReceipt`. */
export interface TableEditReceipt {
  readonly sessionId: string;
  readonly side: "left" | "right";
  readonly row: number;
  readonly col: number;
  readonly value: string;
}

/** Rust mirror: `commands::table::TableSaveReceipt`. */
export interface TableSaveReceipt {
  readonly sessionId: string;
  readonly side: "left" | "right";
  readonly path: string;
  readonly rowsWritten: number;
  readonly bytesWritten: number;
}

/** Mutates one cached cell on `"left"` or `"right"`. */
export function tableApplyEdit(
  session: string,
  side: "left" | "right",
  row: number,
  col: number,
  value: string,
): Promise<TableEditReceipt> {
  return invoke<TableEditReceipt>("table_apply_edit", {
    session,
    side,
    row,
    col,
    value,
  });
}

/** Serializes one table side back to disk as RFC-4180 CSV. */
export function tableSaveSide(
  session: string,
  side: "left" | "right",
  path: string,
): Promise<TableSaveReceipt> {
  return invoke<TableSaveReceipt>("table_save_side", {
    session,
    side,
    path,
  });
}

export const TABLE_DEMO_CANDIDATES: readonly (readonly [string, string])[] = [
  ["tools/parity-harness/fixtures/tab_left.csv", "tools/parity-harness/fixtures/tab_right.csv"],
  ["../../tools/parity-harness/fixtures/tab_left.csv", "../../tools/parity-harness/fixtures/tab_right.csv"],
  [
    "../../../tools/parity-harness/fixtures/tab_left.csv",
    "../../../tools/parity-harness/fixtures/tab_right.csv",
  ],
];

export interface TableDemoCompare {
  readonly left: string;
  readonly right: string;
  readonly summary: TableSummary;
}

export async function tableCompareDemo(
  byKey: boolean,
  keyColumns?: readonly number[],
  opts?: TableIgnoreOptions,
  pairs: readonly (readonly [string, string])[] = TABLE_DEMO_CANDIDATES,
  compareFn: typeof tableCompare = tableCompare,
): Promise<TableDemoCompare> {
  let lastError: unknown = new Error("Table demo fixtures could not be loaded.");
  for (const [left, right] of pairs) {
    try {
      const summary = await compareFn(left, right, byKey, keyColumns, opts);
      if (summary && typeof summary.sessionId === "string" && summary.sessionId.length > 0) {
        return { left, right, summary };
      }
    } catch (err) {
      lastError = err;
    }
  }
  throw lastError instanceof Error ? lastError : new Error(String(lastError));
}
