#!/bin/zsh
# gate-run.sh [--trace-assert] [--trace-dir PATH] [--trace-op OP] [--trace-min-pct N] [--trace-only] <apps-desktop-dir> <port> [spec...]
# Runs tsc + vite build + Playwright WebKit against the living v2 E2E suite.
# ODD Phase 10: --trace-assert also fails the gate when a flow's traces are
# incomplete (exactly one root span, no orphaned parent refs, every span
# status ok|error — see docs/OBSERVABILITY_DRIVEN_DEVELOPMENT.md section 7).
# --trace-only skips tsc/vite/playwright and runs just the trace assertion
# (demo/CI against a seeded $AUTOCOMPARE_TELEMETRY_DIR or --trace-dir).
set -e
TRACE_ASSERT=0
TRACE_ONLY=0
TRACE_DIR=""
TRACE_OP=""
TRACE_MIN_PCT=100
while [[ $# -gt 0 ]]; do
  case "$1" in
    --trace-assert) TRACE_ASSERT=1; shift ;;
    --trace-only) TRACE_ONLY=1; TRACE_ASSERT=1; shift ;;
    --trace-dir) TRACE_DIR="$2"; shift 2 ;;
    --trace-op) TRACE_OP="$2"; shift 2 ;;
    --trace-min-pct) TRACE_MIN_PCT="$2"; shift 2 ;;
    --) shift; break ;;
    -*) echo "gate-run.sh: unknown flag $1" >&2; exit 2 ;;
    *) break ;;
  esac
done

trace_assert() {
  # $1 = telemetry root, $2 = op filter (may be empty), $3 = min completeness pct
  TRACE_ASSERT_DIR="$1" TRACE_ASSERT_OP="$2" TRACE_ASSERT_MIN_PCT="$3" python3 - <<'PYEOF'
import json
import os
import sys

root = os.environ.get("TRACE_ASSERT_DIR", "")
op_filter = os.environ.get("TRACE_ASSERT_OP", "")
try:
    min_pct = float(os.environ.get("TRACE_ASSERT_MIN_PCT", "100"))
except ValueError:
    print("TRACE_ASSERT_FAIL: bad --trace-min-pct", file=sys.stderr)
    sys.exit(2)

if not root:
    root = os.environ.get("AUTOCOMPARE_TELEMETRY_DIR", "")
if not root:
    print("TRACE_ASSERT_FAIL: no telemetry dir (pass --trace-dir or set AUTOCOMPARE_TELEMETRY_DIR)", file=sys.stderr)
    sys.exit(1)
if not os.path.isdir(root):
    print(f"TRACE_ASSERT_FAIL: telemetry dir missing: {root}", file=sys.stderr)
    sys.exit(1)

records = []
for dirpath, _dirnames, filenames in os.walk(root):
    for name in sorted(filenames):
        if not name.endswith(".jsonl"):
            continue
        path = os.path.join(dirpath, name)
        try:
            with open(path, "r", encoding="utf-8") as fh:
                for line in fh:
                    line = line.strip()
                    if not line:
                        continue
                    try:
                        obj = json.loads(line)
                    except json.JSONDecodeError:
                        continue
                    if isinstance(obj, dict):
                        records.append(obj)
        except OSError as exc:
            print(f"TRACE_ASSERT_FAIL: unreadable file {path}: {exc}", file=sys.stderr)
            sys.exit(1)

by_trace = {}
for rec in records:
    tid = rec.get("trace_id")
    if not isinstance(tid, str) or not tid:
        continue
    by_trace.setdefault(tid, []).append(rec)

if op_filter:
    by_trace = {
        tid: recs
        for tid, recs in by_trace.items()
        if any(r.get("kind") == "span" and r.get("op") == op_filter for r in recs)
    }

if not by_trace:
    scope = f" op={op_filter}" if op_filter else ""
    print(f"TRACE_ASSERT_FAIL: no traces found under {root}{scope}", file=sys.stderr)
    sys.exit(1)

incomplete = []
for tid in sorted(by_trace):
    recs = by_trace[tid]
    spans = [r for r in recs if r.get("kind") == "span"]
    reasons = []
    if not spans:
        reasons.append("no-spans")
    else:
        ids = {s.get("span_id") for s in spans if isinstance(s.get("span_id"), str)}
        roots = [s for s in spans if s.get("parent_span_id") in (None, "")]
        if len(roots) != 1:
            reasons.append(f"roots={len(roots)}")
        for s in spans:
            if s.get("status") not in ("ok", "error"):
                reasons.append(f"bad-status:{s.get('span_id')}")
                break
        for s in spans:
            parent = s.get("parent_span_id")
            if parent not in (None, "") and parent not in ids:
                reasons.append(f"orphan:{s.get('span_id')}")
                break
    if reasons:
        incomplete.append((tid, ";".join(reasons)))

total = len(by_trace)
bad = len(incomplete)
pct = (total - bad) * 100.0 / total
scope = f" op={op_filter}" if op_filter else ""
print(f"TRACE_ASSERT: {total - bad}/{total} complete ({pct:.1f}% >= {min_pct:g}%){scope} dir={root}")
for tid, why in incomplete:
    print(f"TRACE_ASSERT_INCOMPLETE: {tid} {why}")
if pct < min_pct:
    print(f"TRACE_ASSERT_FAIL: completeness {pct:.1f}% below {min_pct:g}%{scope}", file=sys.stderr)
    sys.exit(1)
print("TRACE_ASSERT_PASS")
PYEOF
}

if [[ $TRACE_ONLY -eq 1 ]]; then
  if [[ -z $TRACE_DIR && -n ${AUTOCOMPARE_TELEMETRY_DIR:-} ]]; then
    TRACE_DIR="$AUTOCOMPARE_TELEMETRY_DIR"
  fi
  trace_assert "$TRACE_DIR" "$TRACE_OP" "$TRACE_MIN_PCT"
  RC=$?; echo GATE_TRACE_ASSERT_EXIT=$RC; exit $RC
fi

DIR=$(cd "$1" && pwd -P); PORT=$2; shift 2
TESTDIR="e2e/v2"
ARGS=("$@")
export PLAYWRIGHT_BROWSERS_PATH="${PLAYWRIGHT_BROWSERS_PATH:-$HOME/ms-playwright}"
cd "$DIR"
./node_modules/.bin/tsc --noEmit && echo TSC:0
./node_modules/.bin/vite build 2>&1 | tail -1
CFG=/tmp/gate-$PORT.config.js
cat > $CFG <<EOJS
const { defineConfig, devices } = require("$DIR/node_modules/@playwright/test");
module.exports = defineConfig({
  testDir: "$DIR/$TESTDIR", fullyParallel: false, workers: 1,
  use: { baseURL: "http://localhost:$PORT" },
  webServer: { command: "./node_modules/.bin/vite --port $PORT --strictPort",
    url: "http://localhost:$PORT", reuseExistingServer: false, cwd: "$DIR",
    env: { VITE_MOCK_IPC: "1", VITE_UI_VERSION: "v2" }, timeout: 120000 },
  projects: [{ name: "webkit", use: { ...devices["Desktop Safari"],
    viewport: { width: 1280, height: 800 }, deviceScaleFactor: 2 } }],
});
EOJS
./node_modules/.bin/playwright test --config $CFG "${ARGS[@]}" --workers=1 > /tmp/gate-$PORT.full.log 2>&1; RC=$?; tail -8 /tmp/gate-$PORT.full.log; echo GATE_PLAYWRIGHT_EXIT=$RC
if [[ $RC -ne 0 ]]; then exit $RC; fi
if [[ $TRACE_ASSERT -eq 1 ]]; then
  if [[ -z $TRACE_DIR && -n ${AUTOCOMPARE_TELEMETRY_DIR:-} ]]; then
    TRACE_DIR="$AUTOCOMPARE_TELEMETRY_DIR"
  fi
  if [[ -z $TRACE_DIR ]]; then
    echo "GATE_TRACE_ASSERT_EXIT=skip (no --trace-dir and AUTOCOMPARE_TELEMETRY_DIR unset)"
  else
    trace_assert "$TRACE_DIR" "$TRACE_OP" "$TRACE_MIN_PCT"
    RC=$?; echo GATE_TRACE_ASSERT_EXIT=$RC; exit $RC
  fi
fi
exit $RC
