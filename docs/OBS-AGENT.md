# OBS-AGENT — AI-agent trace playbook (ODD Phase 10)

> Status: PROPOSED (Phase 10). Offline-only, local-first.
> Scope: how an AI agent (or human) goes from a bug report to a
> validated fix using **only** the Phase 9 trace CLI + the checked-in
> `telemetry/schema/v1/*.json` contracts. No source hints required.
> Reference: `docs/OBSERVABILITY_DRIVEN_DEVELOPMENT.md` §7 (completeness),
> §9 (agent architecture), §10.4/15 (Phase 9–10), §11 (budgets/security).

## 0. Primitives (read-only, stable)

| Thing | Location | Rule |
|---|---|---|
| Span/event contracts | `telemetry/schema/v1/span.json`, `event.json`, `ops.json` | **Read-only.** Never edit from an agent loop; breaking changes bump `schema_version`. |
| Trace reader | `autocompare trace <show\|list\|errors\|stats\|bundle>` | Phase 9 CLI (`crates/cli/src/trace.rs`, read-only reference). Human text by default; **`--json` is the agent surface**: stable snake_case, `schema_version: 1` on every envelope. |
| Telemetry root | `$AUTOCOMPARE_TELEMETRY_DIR` else OS support-dir `…/autocompare/telemetry`, layout `<root>/YYYY-MM-DD/*.jsonl` (+ flat `*.jsonl` for seeded fixtures) | Override per-command with `--dir <path>`. Offline only: no network, no registry. |
| Gate | `tools/gate-run.sh --trace-assert [--trace-dir PATH] [--trace-op OP] [--trace-min-pct N]` | Fails the gate when a flow's traces are incomplete (§7). `--trace-only` skips tsc/vite/playwright and runs just the assertion (demo/CI). |

Wire-format law (§6, §20 in spirit): **snake_case everywhere on the
wire**; camelCase only at the TS view-render boundary via typed
adapters. The canonical seeded-bug shape is the live `sync.apply`
drift: the engine contract says `dry_run`, a layer emits `dryRun`,
serde breaks, and the error span carries the field path.

A trace is **complete** (§7, measurable) iff it has exactly one root
span (`parent_span_id` null), every non-root span's `parent_span_id`
resolves to a `span_id` in the same trace, every span `status` is
`ok|error` (no orphans), and each crossed layer contributed ≥1 span.
Gate threshold: green flows carry 0 error spans; suite target ≥95%
complete traces.

## 1. The loop: reproduce → fetch → locate → patch → validate

### Step 1 — Reproduce with tracing on

```bash
export AUTOCOMPARE_TELEMETRY_DIR=/tmp/odd-agent-telemetry   # or pass --dir every time
# kill-switch: AUTOCOMPARE_TELEMETRY=off disables everything; behaviour must be bit-identical
# 1. trigger the failing op once (e2e spec, CLI repro, or UI click in dev)
# 2. note the op name from telemetry/schema/v1/ops.json (e.g. sync.apply, text.compare)
```

Sampling note: local-dev default keeps 100%; errors bypass sampling
(errors are always kept). A `sampled: false` cohort never counts
against the completeness metric.

### Step 2 — Fetch the trace (JSON only, never prose)

```bash
BIN=./target/debug/autocompare
DIR=/tmp/odd-agent-telemetry

# Newest errors first — this is the entry point, not the source tree:
$BIN trace errors --dir "$DIR" --json | python3 -m json.tool | head -60

# Candidate trace ids for the failing op:
$BIN trace list --op sync.apply --status error --dir "$DIR" --json

# Full trace (spans + events), redacted, machine-readable:
$BIN trace show <trace_id> --dir "$DIR" --json > /tmp/case.json
python3 -c "import json; p=json.load(open('/tmp/case.json')); print(p['span_count'], p['event_count'])"
```

Redaction is already applied: secret-looking keys/values read
`[redacted]`, file bytes are never emitted (hash + size + line-count
only), paths are hashed unless `obs.allowPaths` opt-in. If you see a
token in a sink, stop and file a security bug — do not paste it
anywhere (§11 adversarial cases).

### Step 3 — Locate the fault from the trace alone

No source reads until you can answer these four questions from
`/tmp/case.json` only:

```bash
python3 - <<'EOF'
import json
p = json.load(open('/tmp/case.json'))
for s in p['spans']:
    if s.get('status') == 'error':
        print('ERROR_SPAN', s['span_id'], s['op'], s.get('component'), s.get('attributes'))
for e in p.get('events', []):
    if e.get('severity') == 'error':
        print('ERROR_EVENT', e['name'], e.get('attributes'), e.get('repro'))
EOF
```

1. **Which span failed?** `status: error` + `op` + `span_id`.
2. **Which component owns it?** span `component` (e.g. `rs.cmd/sync`)
   or event `attributes.component` — never guess from a stack string.
3. **What is the likely cause?** `attributes.likely_cause` /
   `field` / `expected` / `got` on the error event (e.g.
   `field: dry_run, got: dryRun, likely_cause: snake_case drift`).
4. **What covers it?** `repro: { e2e, fixture }` — the spec + fixture
   that must go green after your patch.

Contract check (still no source): validate every record you touched
against the checked-in schemas — required keys from `span.json` /
`event.json`, `trace_id` 32 lowercase hex, `span_id` 16 lowercase hex,
top-level keys snake_case only:

```bash
$BIN trace stats --dir "$DIR" --json   # spans_total / error_spans / invalid shape smoke
```

### Step 4 — Patch (smallest diff at the attributed component)

- Fix at the `component` from step 3, not at the symptom.
- Snake_case-drift class: fix the emitter to the `ops.json` / schema
  contract (wire stays snake_case; adapt only at the TS render edge).
- Serde-error class: the event already names the `field` + `expected`
  — widen/rename at the boundary the span names.
- Keep the 3-depth rule (command → orchestration → algorithm); do not
  add leaf spans to "help debugging".

### Step 5 — Validate: rerun the op, then prove the trace is green

```bash
# 1. rerun the same op / e2e spec from repro.e2e
# 2. fetch the NEW trace and assert: status ok, zero error spans/events, complete
$BIN trace list --op sync.apply --status error --dir "$DIR" --json   # expect count 0 on the new trace
$BIN trace show <new_trace_id> --dir "$DIR" --json > /tmp/fixed.json

# 3. gate it (fails when the flow's traces are incomplete):
bash tools/gate-run.sh --trace-assert --trace-only --trace-dir "$DIR" --trace-op sync.apply
```

Done means: new trace `status: ok`, completeness holds (one root, no
orphans), `trace errors` shows nothing new, and the gate exits 0.
Attach `autocompare trace bundle <trace_id>` (redacted zip) to the
report.

## 2. Worked example — seeded `sync.apply` snake_case drift (no source)

Seeded fixture (the shape the agent-query test uses; write it under
`/tmp`, never in the repo):

- root span `ui.action` (`ts.ui/V2App`, ok) → child `rs.cmd/sync`
  (`sync.apply`, **error**) → error event `ipc.serde_error`
  (`severity: error`, `attributes: {component: rs.cmd/sync,
  field: dry_run, got: dryRun, likely_cause: "snake_case drift:
  response carries dryRun, contract wants dry_run"}`,
  `repro: {e2e: e2e/v2/v2-workflows.spec.ts#sync, fixture: sessions:seed}`).

Agent run (commands only, trace data only):

```bash
$BIN trace errors --dir /tmp/seed --json            # → 1 error span + 1 error event, trace T
$BIN trace show T --dir /tmp/seed --json            # → error span op=sync.apply component=rs.cmd/sync
# locate: component=rs.cmd/sync, field=dry_run vs dryRun, repro points at the sync spec.
# patch (the only source edit): emit dry_run on the wire at rs.cmd/sync.
# validate: rerun → new trace status ok, errors count 0,
bash tools/gate-run.sh --trace-assert --trace-only --trace-dir /tmp/seed-fixed --trace-op sync.apply  # exit 0
```

Localisation verdict: `rs.cmd/sync`, snake_case drift `dryRun` →
`dry_run` — reached without opening any source file.

## 3. Guardrails

- **CLI is frozen for agents:** `--json` field names are stable
  snake_case (`trace_id`, `span_id`, `span_count`, `event_count`,
  `spans`, `events`, `count`, `records`, `errors`, `spans_total`,
  `events_total`, `records_total`, `traces_total`, `by_op`,
  `by_status`, `error_spans`, `error_events`, `duration_ns_p50`,
  `duration_ns_p99`, `files_scanned`, `lines_scanned`,
  `skipped_lines`, `unreadable_files`, `schema_version`). If a field
  you need is missing, extend `trace.rs` — nothing else — and keep
  snake_case.
- **Schema files are test fixtures, not config:** assert against
  them, never write them from a loop.
- **Never block on telemetry:** sink writes are fire-and-forget
  (bounded channel, drop+count on overflow); a full/broken sink must
  never fail the op — only the `--trace-assert` gate may fail the build.
- **Budgets (§11):** p99 added latency <3% on a 10k-line diff, UI
  tracing <1ms/op, sink ≤2MB per 1k dev ops. If your patch adds a span
  on a hot path, re-run the overhead asserts.
- **Kill-switches:** `AUTOCOMPARE_TELEMETRY=off` (both layers) must
  restore bit-identical behaviour; errors always bypass sampling.

## 6. Closed feed-in loop contract

State machine (offline, local-only; at most 5 iterations, then escalate):

```text
reproduce -> fetch(trace errors/list/show --json)
  -> locate(trace diagnose --json)
  -> patch(at the diagnosed component)
  -> validate(rerun op + gate-run.sh --trace-only + diagnose compare)
  -> exit when error_span_zero AND complete, else next iteration
```

- `reproduce`: trigger the failing op once with tracing on (§1 step 1).
- `fetch`: newest errors first, then the suspect trace — JSON only.
- `locate`: `trace diagnose --json` names `failure_shape`,
  `likely_cause`, `suggested_fix`; no source reads before this.
- `patch`: smallest diff at the attributed `component`.
- `validate`: rerun the same op, then `trace diagnose --json` must show
  `error_span_zero: true` **and** `complete: true`; the gate
  (`--trace-assert`) must also exit 0.
- Budget: max 5 iterations. Still red → stop patching and escalate to a
  human with the state file + diagnose JSON attached.

### 6.1 Loop state file (`/tmp/odd-loop-state.json`, snake_case)

| Key | Meaning |
|---|---|
| `iteration` | Current 1-based iteration (cap 5). |
| `trace_id` | Trace under repair (first trace with findings, else first trace). |
| `findings[]` | Raw `findings` array from the latest `trace diagnose --json`. |
| `patch_summary` | One line per applied patch (`ODD_PATCH_SUMMARY` env). |
| `validate{complete,error_span_zero}` | Latest diagnose verdict; loop exits only when both are true. |
| `done` | `true` once green or escalated. |
| `escalate_reason` | Set when the iteration cap is hit without green; empty otherwise. |

Runner (idempotent, offline, resume-safe; exits 0 green, 2 patch-pending
with the next prompt, 1 escalated):

```bash
tools/odd-loop.sh SPEC MAX_ITERS TRACE_DIR   # e.g. tools/odd-loop.sh sync.apply 5 /tmp/odd-telemetry
```

Each iteration runs `gate-run.sh --trace-only` for the spec/op, writes
`trace diagnose --json` to `/tmp/odd-loop-diagnose-N.json`, rewrites the
state file, and prints one status line. When not green it prints the
exact opencode prompt block (embedding the diagnose JSON path) for the
operator/agent to run; rerun the script after patching. The runner never
writes the repo or the telemetry dir — only `/tmp` state files.

### 6.2 Dogfood event contract (no new infra)

Loop iterations are recorded as ordinary telemetry `event` records in the
same JSONL store, so LLM usage is itself observable. Event names match
`^[a-z0-9_]+\.[a-z0-9_]+$` (see `telemetry/schema/v1/event.json`,
read-only — assert against it, never edit it):

| Event name | When to emit | Attributes (snake_case) |
|---|---|---|
| `agent.loop_start` | Each iteration begins | `agent_id`, `session_id`, `iteration`, `trace_id`, `outcome` |
| `agent.trace_fetch` | After `trace errors/list/show --json` | `agent_id`, `session_id`, `iteration`, `trace_id`, `outcome` |
| `agent.diagnose_read` | After reading `trace diagnose --json` | `agent_id`, `session_id`, `iteration`, `trace_id`, `failure_shape`, `outcome` |
| `agent.patch_apply` | After applying a patch | `agent_id`, `session_id`, `iteration`, `trace_id`, `failure_shape`, `outcome` |
| `agent.validate_rerun` | After rerun + gate + diagnose compare | `agent_id`, `session_id`, `iteration`, `trace_id`, `outcome` (`ok`\|`fail`\|`skip`) |

Emit with this python3 one-liner (validates the schema regex + required
keys before writing; aborts without writing on failure):

```bash
ODD_EVENT=agent.loop_start ODD_AGENT_ID=agent_local ODD_SESSION_ID=sess_local ODD_ITERATION=1 ODD_TRACE_ID=b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0 ODD_OUTCOME=ok ODD_FAILURE_SHAPE=contract_drift DIR=/tmp/odd-telemetry python3 -c 'import json,os,re,secrets,sys,datetime; name=os.environ.get("ODD_EVENT","agent.loop_start"); tid=os.environ.get("ODD_TRACE_ID","") or secrets.token_hex(16); attrs={"agent_id":os.environ.get("ODD_AGENT_ID",""),"session_id":os.environ.get("ODD_SESSION_ID",""),"iteration":int(os.environ.get("ODD_ITERATION","1")),"trace_id":tid,"outcome":os.environ.get("ODD_OUTCOME","ok")}; fs=os.environ.get("ODD_FAILURE_SHAPE",""); fs and attrs.update({"failure_shape":fs}); top={"schema_version":1,"kind":"event","name":name,"trace_id":tid,"span_id":os.environ.get("ODD_SPAN_ID","") or secrets.token_hex(8),"at":datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),"severity":os.environ.get("ODD_SEVERITY","info"),"attributes":attrs}; req=["schema_version","kind","name","trace_id","span_id","at","severity"]; ok=all(k in top for k in req) and re.fullmatch(r"[a-z0-9_]+\.[a-z0-9_]+",name or "") and re.fullmatch(r"[0-9a-f]{32}",top["trace_id"]) and re.fullmatch(r"[0-9a-f]{16}",top["span_id"]) and top["severity"] in ("debug","info","warn","error") and attrs["agent_id"] and attrs["session_id"]; print(json.dumps(top)) if ok else sys.exit("odd-emit: schema check failed")' >> "$DIR/$(date -u +%F)/events.jsonl"
```

Only `ODD_FAILURE_SHAPE` is optional (omit it for events where it does not
apply). `trace_id`/`span_id` default to fresh random hex when unset so the
line is always schema-shape-valid.

Dashboard (same aggregation code path for table, `--json`, `--html`):

```bash
./target/debug/autocompare trace agents --dir "$DIR"                        # human table per agent_id/session
./target/debug/autocompare trace agents --dir "$DIR" --json                 # stable snake_case, schema_version 1
./target/debug/autocompare trace agents --dir "$DIR" --html /tmp/agents.html # self-contained offline SVG dashboard
```

`fixes` counts iterations with a patch plus an `outcome: ok` validation
(a bare `validate_rerun ok` without a patch is not a fix);
`fix_rate_pct` is `100 * fixes / iterations`.
