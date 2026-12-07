import type { InlineSpanDto, TextRowDto, TextRowKind } from "../../ipc/text.ts";

export interface InMemoryDiffOptions {
  readonly ignoreCase?: boolean;
  readonly ignoreWhitespace?: boolean;
}

function normalizeLine(line: string, opts?: InMemoryDiffOptions): string {
  let s = line;
  if (opts?.ignoreWhitespace) {
    s = s.replace(/\s+/g, " ").trim();
  }
  if (opts?.ignoreCase) {
    s = s.toLowerCase();
  }
  return s;
}

/**
 * Compute inline character-level diff spans between two lines by stripping
 * common prefix and common suffix. Fast O(min(L, R)) and exact for most edits.
 */
function computeInlineSpans(left: string, right: string): InlineSpanDto[] {
  if (left === right) return [];
  const minLen = Math.min(left.length, right.length);
  let prefix = 0;
  while (prefix < minLen && left.charCodeAt(prefix) === right.charCodeAt(prefix)) {
    prefix += 1;
  }
  let suffix = 0;
  while (
    suffix < minLen - prefix &&
    left.charCodeAt(left.length - 1 - suffix) === right.charCodeAt(right.length - 1 - suffix)
  ) {
    suffix += 1;
  }
  const lEnd = left.length - suffix;
  const rEnd = right.length - suffix;
  if (lEnd <= prefix && rEnd <= prefix) return [];
  return [{ aStart: prefix, aEnd: lEnd, bStart: prefix, bEnd: rEnd }];
}

type EditOp =
  | { readonly type: "equal"; readonly l: number; readonly r: number }
  | { readonly type: "delete"; readonly l: number }
  | { readonly type: "insert"; readonly r: number };

/**
 * Myers O(ND) shortest edit script on normalized line keys.
 * Falls back to positional pairing if edit distance exceeds `maxD` so
 * huge divergent files stay 60fps responsive in the UI thread.
 */
function myersDiff(
  a: readonly string[],
  b: readonly string[],
  maxD = 2000,
): EditOp[] {
  const n = a.length;
  const m = b.length;
  if (n === 0) {
    return Array.from({ length: m }, (_, r) => ({ type: "insert" as const, r }));
  }
  if (m === 0) {
    return Array.from({ length: n }, (_, l) => ({ type: "delete" as const, l }));
  }

  const limit = Math.min(n + m, maxD);
  const offset = limit;
  let v = new Int32Array(2 * limit + 1);
  const trace: Int32Array[] = [];

  for (let d = 0; d <= limit; d += 1) {
    trace.push(v.slice());
    const nextV = v.slice();
    for (let k = -d; k <= d; k += 2) {
      let x: number;
      if (k === -d || (k !== d && v[k - 1 + offset] < v[k + 1 + offset])) {
        x = v[k + 1 + offset];
      } else {
        x = v[k - 1 + offset] + 1;
      }
      let y = x - k;
      while (x < n && y < m && a[x] === b[y]) {
        x += 1;
        y += 1;
      }
      nextV[k + offset] = x;
      if (x >= n && y >= m) {
        // Backtrack shortest edit script
        const ops: EditOp[] = [];
        let bx = n;
        let by = m;
        for (let step = d; step > 0; step -= 1) {
          const prevV = trace[step];
          const curK = bx - by;
          let prevK: number;
          if (
            curK === -step ||
            (curK !== step && prevV[curK - 1 + offset] < prevV[curK + 1 + offset])
          ) {
            prevK = curK + 1;
          } else {
            prevK = curK - 1;
          }
          const prevX = prevV[prevK + offset];
          const prevY = prevX - prevK;
          while (bx > prevX && by > prevY) {
            bx -= 1;
            by -= 1;
            ops.push({ type: "equal", l: bx, r: by });
          }
          if (bx === prevX) {
            by -= 1;
            ops.push({ type: "insert", r: by });
          } else {
            bx -= 1;
            ops.push({ type: "delete", l: bx });
          }
        }
        while (bx > 0 && by > 0) {
          bx -= 1;
          by -= 1;
          ops.push({ type: "equal", l: bx, r: by });
        }
        ops.reverse();
        return ops;
      }
    }
    v = nextV;
  }

  // Fallback for huge divergent edit distances (> maxD): fast positional diff
  const ops: EditOp[] = [];
  const common = Math.min(n, m);
  for (let i = 0; i < common; i += 1) {
    if (a[i] === b[i]) {
      ops.push({ type: "equal", l: i, r: i });
    } else {
      ops.push({ type: "delete", l: i });
      ops.push({ type: "insert", r: i });
    }
  }
  for (let i = common; i < n; i += 1) ops.push({ type: "delete", l: i });
  for (let i = common; i < m; i += 1) ops.push({ type: "insert", r: i });
  return ops;
}

/**
 * Pure, instant in-memory line + inline diff engine returning the exact
 * `TextRowDto[]` shape used by `V2TextCompare`.
 */
export function computeInMemoryDiffRows(
  leftLines: readonly string[],
  rightLines: readonly string[],
  opts?: InMemoryDiffOptions,
): TextRowDto[] {
  const n = leftLines.length;
  const m = rightLines.length;
  if (n === 0 && m === 0) return [];

  const normL = leftLines.map((l) => normalizeLine(l, opts));
  const normR = rightLines.map((r) => normalizeLine(r, opts));

  // Fast O(min(N, M)) common prefix & suffix trim
  let prefix = 0;
  const minLen = Math.min(n, m);
  while (prefix < minLen && normL[prefix] === normR[prefix]) {
    prefix += 1;
  }
  let suffix = 0;
  while (
    suffix < minLen - prefix &&
    normL[n - 1 - suffix] === normR[m - 1 - suffix]
  ) {
    suffix += 1;
  }

  const rows: TextRowDto[] = [];
  let rowIdx = 0;

  for (let i = 0; i < prefix; i += 1) {
    rows.push({
      index: rowIdx++,
      kind: "equal",
      left: leftLines[i],
      right: rightLines[i],
      inline: [],
    });
  }

  const midL = normL.slice(prefix, n - suffix);
  const midR = normR.slice(prefix, m - suffix);
  const ops = myersDiff(midL, midR);

  let i = 0;
  while (i < ops.length) {
    const op = ops[i];
    if (op.type === "equal") {
      rows.push({
        index: rowIdx++,
        kind: "equal",
        left: leftLines[prefix + op.l],
        right: rightLines[prefix + op.r],
        inline: [],
      });
      i += 1;
      continue;
    }

    // Group contiguous deletes & inserts so paired lines render as "changed"
    const dels: number[] = [];
    const ins: number[] = [];
    while (i < ops.length && ops[i].type !== "equal") {
      const cur = ops[i];
      if (cur.type === "delete") dels.push(prefix + cur.l);
      else if (cur.type === "insert") ins.push(prefix + cur.r);
      i += 1;
    }
    const paired = Math.min(dels.length, ins.length);
    for (let p = 0; p < paired; p += 1) {
      const lText = leftLines[dels[p]];
      const rText = rightLines[ins[p]];
      rows.push({
        index: rowIdx++,
        kind: "changed",
        left: lText,
        right: rText,
        inline: computeInlineSpans(lText, rText),
      });
    }
    for (let d = paired; d < dels.length; d += 1) {
      rows.push({
        index: rowIdx++,
        kind: "leftOnly",
        left: leftLines[dels[d]],
        right: null,
        inline: [],
      });
    }
    for (let aIdx = paired; aIdx < ins.length; aIdx += 1) {
      rows.push({
        index: rowIdx++,
        kind: "rightOnly",
        left: null,
        right: rightLines[ins[aIdx]],
        inline: [],
      });
    }
  }

  for (let s = 0; s < suffix; s += 1) {
    const li = n - suffix + s;
    const ri = m - suffix + s;
    rows.push({
      index: rowIdx++,
      kind: "equal",
      left: leftLines[li],
      right: rightLines[ri],
      inline: [],
    });
  }

  return rows;
}

/**
 * Map 0-based line indices on each side to their diff status for live
 * notepad line-backdrop highlighting.
 */
export function computeLineDiffStatuses(rows: readonly TextRowDto[]): {
  readonly left: Map<number, TextRowKind>;
  readonly right: Map<number, TextRowKind>;
} {
  const left = new Map<number, TextRowKind>();
  const right = new Map<number, TextRowKind>();
  let lIdx = 0;
  let rIdx = 0;
  for (const r of rows) {
    if (r.left !== null) {
      left.set(lIdx, r.kind);
      lIdx += 1;
    }
    if (r.right !== null) {
      right.set(rIdx, r.kind);
      rIdx += 1;
    }
  }
  return { left, right };
}
