# AGENTS.md — autocompare

Native file-compare app (Beyond Compare parity). Rust engine (`crates/`),
Tauri desktop (`apps/desktop/`), offline-first.

## 0. Skill (auto-load)

Skill: `.agents/skills/odd-loop/SKILL.md` — observability-driven loop.
Every bug/fix task runs that loop. Full playbook: `docs/OBS-AGENT.md`.
Runner: `tools/odd-loop.sh`.

Loop: `reproduce -> fetch -> locate -> patch -> validate` (max 5 iters,
then escalate). Telemetry is the source of truth, not the source tree.
Dogfood each step (`agent.loop_start|trace_fetch|diagnose_read|patch_apply|validate_rerun`)
so usage shows on `trace agents` dashboard.

## 1. ODD loop (summary — details live in the skill + playbook)

1. **Reproduce**: `export AUTOCOMPARE_TELEMETRY_DIR=/tmp/odd-<task>`
   (`AUTOCOMPARE_TELEMETRY=off` must keep behaviour bit-identical).
2. **Fetch** (JSON only): `trace errors|list|show --dir $DIR --json`.
3. **Locate**: `trace diagnose --dir $DIR --json` → `failure_shape` +
   `likely_cause` + `suggested_fix`. No grep before this.
4. **Patch** smallest diff at failing component. Wire `snake_case`
   (camelCase only at TS view-render boundary).
5. **Validate**: rerun + diagnose compare. Exit only on `complete` AND
   `error_span_zero`. Attach `trace bundle <trace_id>` to report.

Op names: `telemetry/schema/v1/ops.json` (read-only). Contracts:
`telemetry/schema/v1/*.json` (read-only, never edit).

## 2. Build & verify (offline; network unavailable)

- `cargo build --offline -p autocompare-cli` → `./target/debug/autocompare`
- `cargo test --offline -p <crate>`; full: `cargo test --offline --workspace --no-fail-fast`
- Desktop: `cd apps/desktop && ./node_modules/.bin/tsc --noEmit`
- Node tests: `node --test src/observability/__tests__/<file>.test.ts`
- E2E gate: `sh tools/gate-run.sh apps/desktop <fresh-port-17xx> <specs...>`
  Append `--trace-assert --trace-dir $DIR [--trace-op OP]` to fail on incomplete traces.
- Clippy: zero new warnings on touched crates
  (`cargo clippy --offline -p <crate> --all-targets`).
- Known pre-existing (do NOT chase): 4 `bcomp` lib unit tests + all
  `tools/parity-harness/fixtures`-dependent CLI integration tests fail on a
  clean checkout (fixtures dir is gitignored/local-only). Baseline with
  `git stash` before blaming your diff.

## 3. Conventions

- Conventional commits (`feat|fix|test(scope): ...`), no commits on the
  user's dirty tree without asking; never push without explicit ask.
- Committed agent surface (auto-loaded on fresh clone): `AGENTS.md`,
  `.agents/skills/odd-loop/SKILL.md`, `docs/OBS-AGENT.md`,
  `tools/odd-loop.sh`, `tools/gate-run.sh`, `telemetry/schema/v1/*.json`.
- Local-only support dirs (gitignored, never commit): `docs/` (except
  `docs/OBS-AGENT.md`), `tools/` (except `tools/gate-run.sh`,
  `tools/odd-loop.sh`), `okf/`, `skills/` (legacy, superseded by
  `.agents/skills/`), `capture/`, `GATES-*.md`, PLAN files.
- Disjoint `OWNS:` scopes when parallelising; one shared file = one writer.
