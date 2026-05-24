## Why

The repository currently contains only documentation: `SPEC.md` (the v1 product requirements), `CONTEXT.md` (the domain language), and six ADRs locking in the load-bearing design decisions. There is no Rust code yet. This change is the v1 implementation proposal — translating the documented design into a buildable, shippable binary that closes the agent feedback loop end-to-end.

The motivation is in SPEC.md §2: existing tools (Trunk, Lefthook, pre-commit, aider) don't address the agent-driven niche where the consumer of the failure text is an LLM that will read it and try to fix the issue. ADR-0001 commits us to the agent-first positioning — the LLM-readable failure surface, the touched-files log, and the per-session model are the differentiating value, and v1 must ship all of them or it doesn't prove the thesis.

## What Changes

- Bootstrap a Rust workspace with the crate layout from SPEC.md §9 (`core`, `config`, `runner`, `parsers`, `files`, `cache`, `sessions`, `formatters`, `agents`, `cli`).
- Implement the `cerberus` CLI with v1 subcommands: `run`, `plan`, `list`, `track-file`, `session-start`, `cache clear`, `cache info`.
- Implement YAML config loading at `.cerberus/config.yaml` with tag-driven profile composition (ADR-0005): `tags.include`/`tags.exclude`, `include_profiles`, `additional_checks`, `excluded_checks`, `scope_override`.
- Implement file-set resolution with the priority order from SPEC.md §11: `--files` → profile `scope_override` → CLI flag (`--staged`, `--changed`) → session touched-files log → default (`--changed`).
- Implement session lifecycle: caller-provided session IDs, per-session touched-files log, per-session failure cache, stop iteration counter, session-start timestamp (ADR-0003).
- Implement the execution planner: deterministic ordered list of `(check, files-in-scope)` tuples, inspectable via `cerberus plan`, grouped by `concurrency_group`.
- Implement the runner: tokio-driven parallel process execution, process-group kill on timeout, 4 MB bounded ring buffer capture, `{files}` substitution with `{files_file}` fallback for large lists, exit-127/"not found" silent-skip detection.
- Implement caching: SHA-256 of (file contents + cmd + config hash); pass cache global, fail cache per-session (ADR-0003); flat-JSON backend; LRU pruning at 10k entries; `--no-cache` and `cerberus cache clear`.
- Implement output parsers for v1: `eslint-json`, `tsc` (regex), `vitest-json`, `clippy-json`, plus the raw-text fallback.
- Implement the three v1 formatters: `human` (TTY default, colored), `json` (canonical stable contract), `agent` (issue-budgeted truncation with ranking and computed Fix directive, per ADR-0006).
- Implement the `claude-code` agent adapter: stdin JSON parsing for `session_id` and `stop_hook_active`, stop-iteration counter with `max_stop_iterations` default of 5, `{decision: "block", reason: "<text>"}` envelope on failure, exit-0 with stderr "gave up" notice when iterations exhausted (ADR-0002).
- Ship as a single static binary with `cargo install` and tarball distribution targets (Mac/Linux at minimum for v1; Windows-clean code paths).

Non-goals (deferred per SPEC.md §15): SARIF/GitHub formatters, telemetry, watch mode, `cerberus fix`, `--since`/`--all`, monorepo workspace resolution, per-user config overlays, tool-version in cache key, additional parsers, `chimera`/`codex` adapters.

## Capabilities

### New Capabilities

- `configuration`: Load `.cerberus/config.yaml`, validate it, and resolve a profile name plus tag selectors into a concrete check set with execution settings. Covers schema validation, tag-driven selection (ADR-0005), profile composition (`include_profiles`, `additional_checks`, `excluded_checks`), and config-error detection (e.g. `project`-scope with `{files}` in `cmd`).
- `file-resolution`: Resolve the affected file set for a run using the SPEC.md §11 priority order, including git-diff integration (`--changed`, `--staged`) and reading the active session's touched-files log.
- `sessions`: Manage caller-provided session scopes — lifecycle (`session-start`), touched-files log (`track-file`), stop iteration counter, and on-disk layout under `.cerberus/sessions/<id>/`.
- `planning`: Build the deterministic, inspectable execution plan — match checks against files, skip empty file-scoped checks, compute cache keys, group by `concurrency_group`, and surface the plan via `cerberus plan`.
- `execution`: Run the planned checks via tokio with parallel-by-default semantics, concurrency-group serialization, per-check and total timeouts, process-group kill, bounded output capture, `{files}` / `{files_file}` substitution, and exit-127 silent-skip handling.
- `caching`: Pass-global / fail-per-session cache (ADR-0003) keyed on content+cmd+config hash, with flat-JSON entries that store full `CheckRunResult` bodies, LRU pruning at 10k entries, and `--no-cache` / `cache clear` controls.
- `parsing`: Convert tool stdout/stderr into structured `Vec<Issue>` for the v1 tools (`eslint-json`, `tsc`, `vitest-json`, `clippy-json`) and provide the raw-text fallback for unparsed tools.
- `formatting`: Render `Vec<CheckRunResult>` into the three v1 output forms — `human`, `json`, `agent` — with the issue-budgeted truncation, ranking, "not in touched files" annotation, and computed Fix directive from ADR-0006.
- `agent-adapters`: The `claude-code` adapter (formatter + transport bundle, per ADR-0002), including stdin JSON parsing, stop-iteration backstop, and the `{decision, reason}` envelope on stdout.
- `cli`: The top-level `cerberus` binary — argument parsing, subcommand dispatch, exit-code conventions (0/1/2/3/124), and the `--format`/`--agent` mutual exclusion.

### Modified Capabilities

None. This is the bootstrap change — there are no existing specs under `openspec/specs/`.

## Impact

- **New code**: A Rust workspace at the repo root with ten crates under `crates/`, plus a top-level `Cargo.toml`, `rust-toolchain.toml`, and CI workflow (deferred wiring acceptable for v1).
- **New on-disk surface**: `.cerberus/config.yaml` (user-authored), `.cerberus/cache/` (global pass cache), `.cerberus/sessions/<id>/` (session state). All under repo root; all created lazily.
- **External tool dependencies**: Runtime users need the linters/tools they reference in their config (eslint, tsc, vitest, clippy, etc.). Cerberus itself depends only on `git` being on PATH for the git-diff file-resolution path.
- **No breaking changes**: There is nothing to break.
- **Distribution**: `cargo install --path crates/cli` for development; release tarball wiring is v1-shippable but not in scope for this proposal's task list (it can be a follow-up once the binary works).
