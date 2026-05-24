## 1. Workspace bootstrap

- [ ] 1.1 Create top-level `Cargo.toml` workspace with `members = ["crates/*"]`, MSRV pin, and shared `[workspace.dependencies]` for clap, serde, serde_yaml, serde_json, tokio, globset, git2, sha2, owo-colors, is-terminal, anyhow/thiserror.
- [ ] 1.2 Add `rust-toolchain.toml` pinning the stable channel.
- [ ] 1.3 Add `.gitignore` entries for `target/`, `.cerberus/cache/`, `.cerberus/sessions/`.
- [ ] 1.4 Scaffold ten empty crates: `crates/{core,config,runner,parsers,files,cache,sessions,formatters,agents,cli}` each with `Cargo.toml` and a stub `lib.rs` (or `main.rs` for `cli`).
- [ ] 1.5 Verify `cargo build --workspace` and `cargo test --workspace` succeed against the empty scaffolds.

## 2. `core` types (foundation for everything else)

- [ ] 2.1 In `core`, define `Severity` (Error/Warning/Info), `Status` (Passed/Failed/Skipped/TimedOut/Error), and `Issue { file, line: Option<u32>, col: Option<u32>, severity, message, rule: Option<String>, fixable: bool }`.
- [ ] 2.2 Define `CheckRunResult { check_id, profile, status, skip_reason: Option<String>, duration_ms, files_checked, issues, raw_stdout, raw_stderr, cached: bool }`.
- [ ] 2.3 Define `Scope` (Files/Project), `Check { id, match: Vec<String>, cmd, fix_cmd, scope, output_format, tags, concurrency_group, working_dir, timeout_seconds }`, `Profile { ... }`, and the on-disk `RawConfig` types serde will deserialize into.
- [ ] 2.4 Define `Plan` and `PlanEntry { check_id, files_in_scope, concurrency_group, cache_status, skip_reason, cache_key }`.
- [ ] 2.5 Add serde derives + a `cerberus_schema_version: u32` constant exposed for the JSON envelope.

## 3. `formatters` (built first per D9 — day-one validation)

- [ ] 3.1 In `formatters`, implement the `json` formatter producing the envelope `{ cerberus_schema_version, profile, duration_ms, files_resolved, results: [CheckRunResult, ...] }`. Stable additive schema.
- [ ] 3.2 Implement the `agent` formatter scaffold: per-check block + computed Fix directive trailer.
- [ ] 3.3 Issue budgeting: `max_issues_per_check` + `max_issues_total` truncation with `... and N more` markers (spec §"agent formatter — issue budgeting").
- [ ] 3.4 Issue ranking: severity desc → touched-files-first → source order. Accept `&HashSet<PathBuf>` for touched-files context.
- [ ] 3.5 `file:line:col` rendering with graceful omission of missing fields.
- [ ] 3.6 "Not in touched files" annotation for project-scoped failures referencing files outside the touched-files set.
- [ ] 3.7 Computed Fix directive derived from category tags (lint/build/test).
- [ ] 3.8 Raw-output head-truncation to `max_raw_lines` (default 40) for checks without parsed Issues.
- [ ] 3.9 Implement the `human` formatter: TTY-detected color via `owo-colors` + `is-terminal`, show Skipped with reasons, tail-truncate raw output, `(cached)` only in `--verbose`.
- [ ] 3.10 Hand-construct three fixture `Vec<CheckRunResult>` (all-pass, single lint failure, mixed lint+build+test) and write golden-file tests asserting the rendered `agent` and `json` outputs. Eyeball the agent output against Claude before locking the goldens.

## 4. `config` (load + validate + compose)

- [ ] 4.1 Implement YAML loading from `.cerberus/config.yaml` with repo-root discovery (walk upward looking for `.cerberus/` or `.git`).
- [ ] 4.2 Deserialize into `RawConfig` types via serde_yaml.
- [ ] 4.3 Validate: duplicate check ids → error; `scope: project` with `{files}` / `{files_file}` in cmd → error; both placeholders in one cmd → error; unknown `scope` → error.
- [ ] 4.4 Compute and cache the config SHA-256 hash (over canonical YAML re-serialization, not raw bytes, so whitespace doesn't change it).
- [ ] 4.5 Implement tag-driven profile resolution (`tags.include` / `tags.exclude` semantics from configuration spec).
- [ ] 4.6 Implement `include_profiles` composition with cycle detection.
- [ ] 4.7 Implement `additional_checks` and `excluded_checks` escape hatches.
- [ ] 4.8 Apply settings defaults (max_stop_iterations=5, max_capture_bytes=4MB, agent_format defaults 8/32/40).
- [ ] 4.9 Unit tests covering every scenario in `specs/configuration/spec.md`.

## 5. `sessions` (lifecycle + touched-files log + counter)

- [ ] 5.1 Session-id resolution: `--session-id` → `$CERBERUS_SESSION_ID` → `"default"`.
- [ ] 5.2 `session-start` implementation: create `<sessions_dir>/<id>/`, write timestamp, truncate `touched-files`, reset `stop-iterations`, clear `cache/`.
- [ ] 5.3 `track-file --file <path>` with O_APPEND atomic write.
- [ ] 5.4 `track-file` stdin parsing for Claude Code PostToolUse payloads (Write/Edit `tool_input.file_path` + MultiEdit `edits[].file_path`). Malformed stdin → silent no-op exit 0.
- [ ] 5.5 Stop-iteration counter read/write (parse-and-rewrite a small file).
- [ ] 5.6 Unit tests covering every scenario in `specs/sessions/spec.md`, including concurrent track-file calls.

## 6. `files` (file-set resolution)

- [ ] 6.1 git2-backed integration: `--changed` = `HEAD` diff ∪ index diff; `--staged` = index diff. Run against discovered repo root.
- [ ] 6.2 Resolution priority order: `--files` → profile `scope_override` → CLI flag → session touched-files log → default `--changed`.
- [ ] 6.3 Filter resolved file set down to files matching at least one check's globs.
- [ ] 6.4 Per-check matching: subset for `files` scope; presence check for `project` scope (skip if no matches).
- [ ] 6.5 Drop deleted files from the set.
- [ ] 6.6 Unit tests covering every scenario in `specs/file-resolution/spec.md`.

## 7. `cache`

- [ ] 7.1 Cache-key composition: SHA-256(concat(sorted file hashes ‖ cmd ‖ config_hash)).
- [ ] 7.2 Pass cache writer/reader at `<cache_dir>/<key>.json` with atomic write (`tmp` + rename).
- [ ] 7.3 Fail cache writer/reader at `<sessions_dir>/<id>/cache/<key>.json`.
- [ ] 7.4 Lookup order: pass → fail (per-session). First hit wins.
- [ ] 7.5 LRU pruning by `mtime` at 10k entries (default; configurable).
- [ ] 7.6 `cerberus cache clear` removes pass cache + every session's fail cache; preserves session-start/touched-files/stop-iterations.
- [ ] 7.7 `cerberus cache info` summary output (counts + sizes).
- [ ] 7.8 `--no-cache` plumbing: skip lookups + skip writes.
- [ ] 7.9 Cache writes only for `Passed`/`Failed` statuses; skip Skipped/TimedOut/Error.
- [ ] 7.10 Unit tests covering every scenario in `specs/caching/spec.md`.

## 8. `planning`

- [ ] 8.1 Plan builder: for each profile check, decide matched files / project applicability, populate skip reasons, compute cache key.
- [ ] 8.2 Group plan entries by `concurrency_group`.
- [ ] 8.3 Cache lookup at plan time: mark hits as `cache_status: cached` with the stored body.
- [ ] 8.4 Deterministic ordering (sorted by check id) so plans are byte-identical for fixed inputs.
- [ ] 8.5 `cerberus plan <profile>` human renderer (default) and `--format json` renderer.
- [ ] 8.6 Unit tests covering every scenario in `specs/planning/spec.md`.

## 9. `parsers`

- [ ] 9.1 Define the `OutputParser` trait: `id() -> &str`, `parse(stdout, stderr) -> Result<Vec<Issue>>`.
- [ ] 9.2 Implement `eslint-json` against the documented ESLint v8+ JSON shape.
- [ ] 9.3 Implement `tsc` regex parser (`<file>(<line>,<col>): error TS<code>: <message>` + continuation lines).
- [ ] 9.4 Implement `vitest-json` against the `--reporter=json` output shape.
- [ ] 9.5 Implement `clippy-json` against `cargo clippy --message-format=json` line-delimited records.
- [ ] 9.6 Implement the raw-text fallback (zero Issues; exit code drives pass/fail; raw stdout/stderr retained).
- [ ] 9.7 Parser registry keyed by `output_format`; dispatch from runner.
- [ ] 9.8 On parser error, fall back to raw with a `--verbose` diagnostic noted (no panic).
- [ ] 9.9 Unit tests covering every scenario in `specs/parsing/spec.md` using captured fixture outputs from real tool runs.

## 10. `runner`

- [ ] 10.1 Process spawn via `tokio::process::Command` with `kill_on_drop(true)` and `setpgid(0, 0)` on Unix.
- [ ] 10.2 Concurrent stdout/stderr draining into a bounded ring buffer (4MB default; head+tail with truncation marker).
- [ ] 10.3 Timeout enforcement (per-check + profile total) with `kill(-pgid, SIGTERM)` → grace period → `SIGKILL` on Unix; best-effort on Windows.
- [ ] 10.4 `{files}` substitution with per-file shell quoting; `{files_file}` substitution writing a temp file with the path list.
- [ ] 10.5 Concurrency-group enforcement: per-group `Arc<Mutex<()>>` acquired for the duration of the process.
- [ ] 10.6 Parallel execution by default; `--no-parallel` serializes.
- [ ] 10.7 Exit-127 / "command not found" stderr detection → `Skipped` with tool name in reason.
- [ ] 10.8 Working-directory handling (default repo root, optional per-check override).
- [ ] 10.9 `fail_fast`: cancel still-running checks on first `Failed`.
- [ ] 10.10 Wire up the parser registry so each completed process produces a populated `CheckRunResult`.
- [ ] 10.11 Cache write after each result (per cache-write rules in §7.9).
- [ ] 10.12 Unit + integration tests covering every scenario in `specs/execution/spec.md` (use small POSIX scripts as fake "tools": `bash -c 'exit 127'`, `bash -c 'sleep 99'`, etc.).

## 11. `agents` (`claude-code` adapter)

- [ ] 11.1 Adapter dispatch table mapping `--agent` names → adapter implementations. v1 contains only `claude-code`. Unknown name → exit 2.
- [ ] 11.2 Non-blocking stdin probe (50ms timeout) reading Claude Code JSON; extract `session_id` and `stop_hook_active`.
- [ ] 11.3 Session-id precedence: `--session-id` → env → stdin `session_id` → `"default"`.
- [ ] 11.4 On all-pass: exit 0, no stdout decision, reset `stop-iterations` to 0.
- [ ] 11.5 On any failure with counter < max: increment counter, emit `{"decision":"block","reason":<agent-formatter-text>}` on stdout, exit 0.
- [ ] 11.6 On counter ≥ `max_stop_iterations`: no decision JSON; write "Cerberus: gave up after N attempts. Final state above." to stderr; exit 0.
- [ ] 11.7 On stdin `stop_hook_active: true` and untracked counter: exit 0 with no decision (legacy backstop).
- [ ] 11.8 Unit tests covering every scenario in `specs/agent-adapters/spec.md`.

## 12. `cli` orchestration

- [ ] 12.1 clap derive setup with subcommands: `run`, `plan`, `list`, `track-file`, `session-start`, `cache` (with `clear`/`info` sub-subcommands).
- [ ] 12.2 `--format` / `--agent` mutual exclusion enforced at parse time.
- [ ] 12.3 Default format selection (TTY → human, else json) using `is-terminal`.
- [ ] 12.4 `--verbose` plumbing into human formatter + parser-fallback diagnostics.
- [ ] 12.5 Exit code conventions: 0/1/2/3/124 per `specs/cli/spec.md`.
- [ ] 12.6 `cerberus list` rendering (human + JSON forms).
- [ ] 12.7 Wire up the top-level pipeline: parse args → load config → resolve session → build plan → (plan or run) → cache update → format → emit.
- [ ] 12.8 Unit tests covering every scenario in `specs/cli/spec.md` (use a small fixture repo created in `tempfile::TempDir`).

## 13. Integration smoke tests

- [ ] 13.1 Build a tiny fixture project under `crates/cli/tests/fixtures/ts-mini/`: a `package.json`, an eslint config that flags one error, and a `.cerberus/config.yaml` with `quick` and `standard` profiles.
- [ ] 13.2 End-to-end test: `cerberus run quick --format json` against the fixture, asserting exit 1 and a parseable JSON envelope with the expected eslint issue.
- [ ] 13.3 End-to-end test: `cerberus run quick --agent claude-code` against the fixture with stdin `{"session_id":"test"}`, asserting exit 0 and stdout containing the block-decision JSON.
- [ ] 13.4 End-to-end test: session lifecycle — `session-start`, `track-file` twice, `cerberus run`, then `session-start` again, asserting the touched-files log resets.
- [ ] 13.5 End-to-end test: cache hit — `cerberus run quick` twice; assert second run has cache hits in its plan output via `--verbose`.
- [ ] 13.6 End-to-end test: `cerberus plan standard --format json` produces expected JSON without executing any check (verify via a tool that would fail loudly if invoked).

## 14. Release prep

- [ ] 14.1 Confirm `cargo build --release` produces a single static binary at `target/release/cerberus` and that `./cerberus --help` runs.
- [ ] 14.2 Time `cerberus list` cold-start on a moderate config; if > 50ms, profile and trim (success criterion 2 from SPEC.md §16).
- [ ] 14.3 Run the v1 cache-hit-rate spot check: a 10-edit scripted session against the fixture should report cache hits ≥ 50% (success criterion 3).
- [ ] 14.4 Manual day-end test: wire the binary into a local Claude Code config with the four hook entries from SPEC.md §8 and verify the agent feedback loop succeeds on a known-broken file.
- [ ] 14.5 Capture follow-up tickets for v2 (telemetry, SARIF, watch, fix, additional parsers, etc.) so they don't get lost in v1 push.
