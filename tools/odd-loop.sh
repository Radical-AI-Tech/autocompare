#!/bin/sh
# tools/odd-loop.sh — ODD closed feed-in loop runner (local-only, offline).
#
# Usage: tools/odd-loop.sh SPEC MAX_ITERS TRACE_DIR
#   SPEC       trace op filter (e.g. sync.apply) or spec label/path; recorded
#              in the state file and passed to gate-run.sh (--trace-op when it
#              looks like an op, positionally otherwise).
#   MAX_ITERS  iteration cap (playbook default 5); exceeding it escalates.
#   TRACE_DIR  telemetry root (same layout `trace --dir` reads).
#
# Each iteration: gate-run.sh --trace-only, then trace diagnose --json into
# /tmp/odd-loop-diagnose-N.json, then rewrite /tmp/odd-loop-state.json
# (or $ODD_LOOP_STATE). Prints one status line. Exit 0 on ok-trace
# (error_span_zero AND complete); otherwise prints the exact opencode
# prompt block to run next and exits 2 (patch pending) or 1 (escalated).
# Idempotent: only /tmp state/diagnose files are written, never the repo or
# TRACE_DIR; reruns resume from the stored iteration. Offline: no network.
# Env overrides: AUTOCOMPARE_BIN, ODD_LOOP_STATE, ODD_PATCH_SUMMARY.
set -u
SPEC="${1:?usage: tools/odd-loop.sh SPEC MAX_ITERS TRACE_DIR}"
MAX_ITERS="${2:?usage: tools/odd-loop.sh SPEC MAX_ITERS TRACE_DIR}"
TRACE_DIR="${3:?usage: tools/odd-loop.sh SPEC MAX_ITERS TRACE_DIR}"
ROOT="$(cd "$(dirname "$0")/.." && pwd -P)"
BIN="${AUTOCOMPARE_BIN:-$ROOT/target/debug/autocompare}"
GATE="$ROOT/tools/gate-run.sh"
STATE_FILE="${ODD_LOOP_STATE:-/tmp/odd-loop-state.json}"

case "$MAX_ITERS" in ''|*[!0-9]*|0) echo "odd-loop: MAX_ITERS must be a positive integer" >&2; exit 2;; esac
[ -d "$TRACE_DIR" ] || { echo "odd-loop: TRACE_DIR missing: $TRACE_DIR" >&2; exit 2; }
[ -x "$BIN" ] || { echo "odd-loop: binary not executable: $BIN (build first)" >&2; exit 2; }
command -v python3 >/dev/null 2>&1 || { echo "odd-loop: python3 required" >&2; exit 2; }

cur_iter() { python3 -c 'import json,sys; print(json.load(open(sys.argv[1])).get("iteration",0))' "$STATE_FILE" 2>/dev/null || echo 0; }
is_done() { python3 -c 'import json,sys; sys.exit(0 if json.load(open(sys.argv[1])).get("done") else 1)' "$STATE_FILE" 2>/dev/null; }

if [ -f "$STATE_FILE" ] && is_done; then
  python3 - "$STATE_FILE" <<'PYEOF'
import json,sys
s=json.load(open(sys.argv[1])); v=s.get("validate",{})
print(f"odd-loop done iter={s.get('iteration')} complete={v.get('complete')} error_span_zero={v.get('error_span_zero')}")
PYEOF
  python3 -c 'import json,sys; v=json.load(open(sys.argv[1])).get("validate",{}); sys.exit(0 if (v.get("complete") and v.get("error_span_zero")) else 1)' "$STATE_FILE"
  exit $?
fi

START="$(cur_iter)"
case "$START" in ''|*[!0-9]*) START=0;; esac
N=$((START + 1))
while [ "$N" -le "$MAX_ITERS" ]; do
  case "$SPEC" in *[!A-Za-z0-9_.-]*|*/*) GATE_RC=0; sh "$GATE" --trace-only --trace-dir "$TRACE_DIR" "$SPEC" >/tmp/odd-loop-gate.log 2>&1 || GATE_RC=$?;; *) GATE_RC=0; sh "$GATE" --trace-only --trace-dir "$TRACE_DIR" --trace-op "$SPEC" >/tmp/odd-loop-gate.log 2>&1 || GATE_RC=$?;; esac
  DIAG_JSON="/tmp/odd-loop-diagnose-$N.json"
  "$BIN" trace diagnose --dir "$TRACE_DIR" --json > "$DIAG_JSON" 2>/dev/null || { echo "odd-loop: diagnose failed (see $DIAG_JSON)" >&2; exit 1; }
  ODD_DIAG_JSON="$DIAG_JSON" ODD_N="$N" ODD_SPEC="$SPEC" python3 - "$STATE_FILE" <<'PYEOF'
import json,os,sys
d=json.load(open(os.environ["ODD_DIAG_JSON"])); n=int(os.environ["ODD_N"])
traces=d.get("traces",[])
with_find=[t for t in traces if t.get("findings")]
pick=(with_find or traces or [{}])[0]
prev={}
try: prev=json.load(open(sys.argv[1]))
except (OSError,ValueError): pass
total=d.get("traces_total",0)
state={"iteration":n,"trace_id":pick.get("trace_id",""),"findings":d.get("findings",[]),
 "patch_summary":os.environ.get("ODD_PATCH_SUMMARY",prev.get("patch_summary","")),
 "validate":{"complete":bool(total) and d.get("traces_complete",0)==total,"error_span_zero":bool(d.get("error_span_zero",False))},
 "done":False,"escalate_reason":""}
tmp=sys.argv[1]+".tmp"; json.dump(state,open(tmp,"w"),indent=2); os.replace(tmp,sys.argv[1])
v=state["validate"]
print(f"odd-loop iter={n} complete={v['complete']} error_span_zero={v['error_span_zero']} findings={len(state['findings'])} trace={state['trace_id'][:8]}")
PYEOF
  OK="$(python3 -c 'import json,sys; v=json.load(open(sys.argv[1])).get("validate",{}); print("yes" if (v.get("complete") and v.get("error_span_zero")) else "no")' "$STATE_FILE")"
  if [ "$OK" = "yes" ]; then
    python3 - "$STATE_FILE" <<'PYEOF'
import json,sys
p=sys.argv[1]; s=json.load(open(p)); s["done"]=True
json.dump(s,open(p+".tmp","w"),indent=2)
import os; os.replace(p+".tmp",p)
PYEOF
    echo "odd-loop OK: error_span_zero and complete (gate_rc=$GATE_RC)"
    exit 0
  fi
  if [ "$N" -ge "$MAX_ITERS" ]; then
    ODD_N="$N" ODD_MAX="$MAX_ITERS" python3 - "$STATE_FILE" <<'PYEOF'
import json,os,sys
p=sys.argv[1]; s=json.load(open(p))
s["done"]=True; s["escalate_reason"]=f"max iterations ({os.environ['ODD_MAX']}) reached without error_span_zero+complete; human triage required"
json.dump(s,open(p+".tmp","w"),indent=2)
import os as _os; _os.replace(p+".tmp",p)
PYEOF
    echo "odd-loop ESCALATE: max iterations ($MAX_ITERS) reached without ok-trace" >&2
    exit 1
  fi
  TID="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1])).get("trace_id",""))' "$STATE_FILE")"
  cat <<EOF
--- opencode prompt (paste to continue the loop, then rerun: tools/odd-loop.sh "$SPEC" $MAX_ITERS "$TRACE_DIR") ---
Using ONLY the trace data in $DIAG_JSON (machine JSON from: autocompare trace diagnose --dir "$TRACE_DIR" --json):
1. Fetch the failing trace: ./target/debug/autocompare trace show $TID --dir "$TRACE_DIR" --json
2. Locate the error span (status error), its component, and attributes.field/expected/got + likely_cause.
3. Patch the smallest diff at that component (wire stays snake_case), record one line in ODD_PATCH_SUMMARY.
4. Rerun this script; the loop exits 0 only when diagnose shows error_span_zero AND complete.
State: $STATE_FILE (iteration $N of $MAX_ITERS). Do not edit telemetry/schema/* or tools/gate-run.sh.
--- end prompt ---
EOF
  exit 2
done
echo "odd-loop ESCALATE: max iterations ($MAX_ITERS) already exhausted" >&2
exit 1
