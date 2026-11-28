---
name: odd-loop
description: Observability-driven debug loop for autocompare. Use when fixing any bug, validating a trace, or running reproduce-fetch-locate-patch-validate. Prefers trace CLI over grep.
---

# odd-loop — telemetry-first fix loop

Source of truth is telemetry, not the source tree. Full playbook: `docs/OBS-AGENT.md`. Runner: `tools/odd-loop.sh`.

## Loop (max 5 iterations, then escalate)

```
reproduce -> fetch -> locate -> patch -> validate
```

1. **Reproduce** with tracing on:
   `export AUTOCOMPARE_TELEMETRY_DIR=/tmp/odd-<task>`
   Kill-switch `AUTOCOMPARE_TELEMETRY=off` must keep behaviour bit-identical.
2. **Fetch** (JSON only, never prose):
   `autocompare trace errors --dir $DIR --json`
   `autocompare trace list --op <op> --status error --dir $DIR --json`
   `autocompare trace show <trace_id> --dir $DIR --json`
3. **Locate**: `autocompare trace diagnose --dir $DIR --json` — read
   `failure_shape` + `likely_cause` + `suggested_fix`. No grep before this.
4. **Patch** smallest diff at the diagnosed component. Wire stays
   `snake_case` (camelCase only at TS view-render boundary).
5. **Validate**: rerun op + `trace diagnose` compare. Exit only when trace is
   `complete` AND `error_span_zero`. Attach `trace bundle <trace_id>` to report.

Op names: `telemetry/schema/v1/ops.json` (read-only). Contracts:
`telemetry/schema/v1/*.json` (read-only, never edit).

Runner (idempotent, resume-safe):
`tools/odd-loop.sh <op|spec> <max_iters> <trace_dir>`
Exits 0 green, 2 patch-pending (prints next prompt), 1 escalated.

## Dogfood (required — same store, visible on dashboard)

Each step emits one event so LLM usage shows on `trace agents`:

`agent.loop_start | agent.trace_fetch | agent.diagnose_read | agent.patch_apply | agent.validate_rerun`

Attrs: `agent_id`, `session_id`, `iteration`, `trace_id`, `failure_shape` (where relevant), `outcome` (`ok|fail|skip`). Emitter one-liner + field table: `docs/OBS-AGENT.md` §6.2.

Watch: `autocompare trace agents --dir $DIR [--json|--html out.html]`

## Verify (offline)

- `cargo build --offline -p autocompare-cli`
- `cargo test --offline -p <crate>`
- `cargo clippy --offline -p <crate> --all-targets` (zero new warnings)
- E2E: `sh tools/gate-run.sh apps/desktop <port> <specs>` + `--trace-assert --trace-dir $DIR [--trace-op OP]` to fail on incomplete traces
- Pre-existing, do NOT chase: 4 `bcomp` lib tests + `tools/parity-harness/fixtures`-dependent CLI tests fail on clean checkout (fixtures gitignored). Baseline with `git stash` first.
