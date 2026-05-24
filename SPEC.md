# Cerberus — Product Requirements Document

**Status:** Draft v2
**Author:** [you]
**Last updated:** 2026-05-24

---

## 1. Overview

Cerberus is a polyglot quality gate designed for **AI coding agent feedback loops**. It runs lint, build, and test commands against affected files based on a named profile, parses the results, and emits LLM-readable failure text that the agent reads and acts on.

Cerberus is invoked from agent hooks (Claude Code's Stop and PostToolUse hooks, Chimera's equivalents, or a wrapper script around Codex), but it is also runnable from git hooks, CI pipelines, editor save hooks, and the shell. The agent loop is the design center; everything else is supported but secondary.

**The shape:**

```
cerberus run <profile> [--files <paths>] [--changed] [--staged] [--all] [--session-id <id>] [--agent <name>] [--format <fmt>]
```

**Mythological fit:** three-headed hound guarding the gate of the underworld. The three heads map to the three check types — lint, build, test. Nothing leaves without passing.

---

## 2. Problem Statement

When AI coding agents (or humans) edit code, we need a deterministic, fast, multi-language way to verify that the code is still valid before declaring the task complete. Existing tools partially solve this:

- **Trunk Check, Lefthook, pre-commit** orchestrate polyglot linting and are designed for humans and CI.
- **Per-language test runners** (vitest, pytest, cargo nextest) work in isolation but don't compose across languages.
- **Aider's lint/test integration** is hardcoded into one specific agent.

None of these are designed for **agent-driven workflows** where the consumer of the result is itself an LLM that will read the failure and try to fix it. That requires:

1. **Agent-shaped output** — structured, ranked, truncated failure text optimized for LLM consumption, with explicit fix directives.
2. **Affected-file detection driven by agent tool calls** — a session-scoped log of files the agent actually touched, more accurate than git diff because it captures unsaved edits.
3. **Per-session isolation** — concurrent agents in the same repo don't clobber each other's logs or failure caches.
4. **Profile composition** — quick checks on every edit, full checks on completion, CI-strict checks before merge, all from the same tool and config.
5. **Bounded iteration** — Cerberus knows how many times the agent has tried to fix the same set of failures, and gives up cleanly after N attempts so the agent doesn't spin.
6. **Loose coupling to any specific agent** — usable from any hook system, via agent adapters that wrap a single canonical failure renderer.

Cerberus fills this gap.

---

## 3. Goals and Non-Goals

### Goals

- Deterministic quality checks across multiple languages (TypeScript and Rust at v1; C#, Go, PHP follow as config; extensible via config).
- Fast startup — Rust-native (binary start dominates, not interpreter init).
- Single static binary, no runtime dependencies, works on Mac/Linux/Windows/Docker.
- Tag-driven profile selection so adding a new language is config-only.
- Affected-file scoping with multiple resolution strategies (explicit, git, agent-tracked, session-scoped).
- Hash-based caching with a pass-global / fail-per-session split.
- Agent-shaped failure rendering with issue-level budgeting and ranking.
- Loose coupling to any specific agent — usable from any hook system, git, CI, or shell, via the `--agent <name>` adapter mechanism.

### Non-Goals

- **Replacing Trunk, Lefthook, or pre-commit.** Those are excellent tools; Cerberus targets the agent-driven niche they don't address.
- **Reimplementing linters.** Cerberus shells out to existing tools (eslint, ruff, clippy, golangci-lint, etc). It is an orchestrator, not a linter.
- **Build system territory.** Cerberus is not Nx, Turbo, Bazel, or Pants. It does not maintain a build graph or do incremental compilation. It runs commands.
- **Cross-language linter ecosystem ownership.** We won't try to ship 50+ linter integrations. We ship the orchestration framework; users plug in whatever linters they want.
- **Filesystem isolation for concurrent agents.** Sessions attribute touched-files logs and failure caches, but project-scoped checks (`tsc --noEmit`, etc.) inherently see the union of all agents' work on a shared CWD. Real isolation = git worktrees per agent, which is the caller's responsibility, not Cerberus's. See ADR-0004.

---

## 4. Users and Use Cases

### Primary user

A developer running an AI-augmented local environment with one or more coding agents that need automated quality gates after edits.

### Use cases

**UC1 — Agent Stop hook**
When an AI coding agent reports "task complete," Cerberus runs the `standard` profile against the session's touched-files log. If checks fail, the structured failure is fed back to the agent as a new prompt; the agent fixes and tries again. Loop continues until green, or until `max_stop_iterations` is reached (default 5) and Cerberus exits clean with a "gave up" notice on stderr.

**UC2 — Agent PostToolUse hook**
After every file edit by an agent, Cerberus runs the `quick` profile against just that file. Provides inline feedback so the agent catches issues early instead of accumulating them.

**UC3 — Git pre-commit hook**
Cerberus runs the `pre-commit` profile against staged files. Blocks commits that fail.

**UC4 — Git pre-push hook**
Cerberus runs the `full` profile against files changed since the upstream branch. Catches integration test failures before push.

**UC5 — CI pipeline**
Cerberus runs the `ci` profile (cache disabled) against the whole repo. Emits GitHub Actions annotations or SARIF for code-scanning integration (v2).

**UC6 — Manual developer invocation**
Developer runs `cerberus run quick` during dev to see current state of the codebase. Without `--session-id` they share the `"default"` session scope.

**UC7 — IDE save hook**
On file save, the editor invokes `cerberus run quick --files $CURRENT_FILE --format json` and displays the issues in the gutter.

**UC8 — Concurrent agents in a swarm**
Three agents work in parallel git worktrees. Each passes its own `--session-id`. Their touched-files logs and failure caches stay separate. They share the global pass cache so identical file content isn't re-linted across worktrees.

---

## 5. Core Concepts

### Profile

A named bundle of checks selected by tags, with execution settings. Profiles compose via `include_profiles`, `additional_checks`, and `excluded_checks`. Profiles also map naturally to lifecycle events:

- `quick` — fast feedback during editing
- `standard` — completion-check, lint + typecheck + unit tests
- `full` — standard + integration tests
- `ci` — full + cache disabled, strictest settings
- `pre-commit` — lint + typecheck on staged files
- (extensible — projects add their own)

See ADR-0005 for the tag-driven selection rationale.

### Check

A single executable verification step. Has an ID, a file-pattern match, a command, optional fix command, a scope (file vs project), an optional `concurrency_group`, and tags. Checks are language-agnostic in design — language-specificity lives in config, not code.

### Scope

- `files` — the check runs against a specific list of files passed in via `{files}` substitution. Example: `eslint {files}`, `vitest related {files} --run`.
- `project` — the check runs against the whole project regardless of which files changed. Example: `tsc --noEmit`, `cargo check`, `go build ./...`. These tools fundamentally cannot be scoped to individual files because they need the full type/dependency graph.

A project-scoped check whose `cmd` contains `{files}` is a config error at load time.

### Concurrency group

An optional string on a check. Two checks with the same `concurrency_group` serialize against each other; otherwise everything runs in parallel. Use this for checks that share state — same workspace (`cargo` for clippy + nextest), same incremental cache (`tsc` invocations touching `.tsbuildinfo`), same lock file. Default is `null` (unconstrained).

### File set

The set of files Cerberus considers "affected" for this run. Priority order:

1. `--files <paths>` (explicit, highest priority)
2. Profile `scope_override` (e.g. `pre-commit` profile sets `scope_override: staged`)
3. CLI flag — `--staged`, `--changed`, `--since`, `--all`
4. Current session's touched-files log at `.cerberus/sessions/<id>/touched-files`
5. Default — `--changed` (git modified + staged)

### Session

A caller-provided scope of work, identified by `--session-id <id>` or `$CERBERUS_SESSION_ID`. Typically one agent conversation. Owns its own:

- Touched-files log (`.cerberus/sessions/<id>/touched-files`)
- Failure cache (`.cerberus/sessions/<id>/cache/`)
- Stop iteration counter (`.cerberus/sessions/<id>/stop-iterations`)
- Session start timestamp (`.cerberus/sessions/<id>/session-start`)

Without `--session-id`, runs share the literal `"default"` session scope. See ADR-0003.

### Touched-files log

A session-scoped log of files modified by an agent's tool calls. Written by `cerberus track-file` (invoked from a PostToolUse hook). More accurate than git diff because it captures edits that haven't been saved/staged yet. Falls back to git diff if the log is empty or stale. The log persists across runs within a session — `session-start` clears it for a new session.

### Execution plan

The deterministic ordered set of checks Cerberus will run, given a profile + a file set. Built as a separate phase before execution. Inspectable via `cerberus plan <profile>` without actually running anything.

### CheckRunResult

Canonical internal representation of one check's outcome. All formatters consume this struct. Schema:

```rust
struct CheckRunResult {
    check_id: String,
    profile: String,
    status: Status,           // Passed | Failed | Skipped | TimedOut | Error
    skip_reason: Option<String>,  // present iff status == Skipped
    duration_ms: u64,
    files_checked: Vec<PathBuf>,
    issues: Vec<Issue>,       // structured per-issue data
    raw_stdout: String,       // fallback if no structured parser available
    raw_stderr: String,
    cached: bool,
}

struct Issue {
    file: PathBuf,
    line: Option<u32>,
    col: Option<u32>,
    severity: Severity,       // Error | Warning | Info
    message: String,
    rule: Option<String>,
    fixable: bool,
}
```

### Formatter

A pure output renderer. Knows nothing about transports. Initial formatters:

- `human` — colored terminal output, for developer invocation. Tail-truncates by line.
- `json` — structured JSON, the canonical agent contract. Stable across Cerberus versions.
- `agent` — the LLM-readable failure text. Issue-budgeted truncation with ranking. See ADR-0006.

Deferred to v2:
- `github` — GitHub Actions annotations (`::error file=...,line=...::msg`)
- `sarif` — SARIF 2.1.0, for IDE integration and code-scanning

### Agent adapter

A named bundle of `(formatter, transport)` selected via `--agent <name>`. Transports wrap the formatter's output for a specific agent's hook protocol. Initial adapters:

- `claude-code` — uses the `agent` formatter, wraps output as `{decision: "block", reason: "<text>"}` JSON on stdout for Claude Code's Stop/PostToolUse contract. Chimera shares this adapter if its hook contract is identical.

Deferred to v2:
- `chimera` — separate adapter if Chimera's contract diverges from Claude Code's.
- `codex` — for a wrapper-script Codex loop (exit code + `agent` formatter to stdout).

`--format` and `--agent` are mutually exclusive. `--format` selects a raw formatter; `--agent` selects an adapter that bundles a formatter and a transport. See ADR-0002.

---

## 6. Configuration

### File location

`.cerberus/config.yaml` at the repo root. Per-project. Future (v2): support for user-global defaults at `~/.config/cerberus/config.yaml` that projects can inherit and override.

### Schema (illustrative)

```yaml
# .cerberus/config.yaml

checks:
  - id: ts-lint
    match: ["**/*.ts", "**/*.tsx"]
    cmd: "pnpm eslint {files}"
    fix_cmd: "pnpm eslint --fix {files}"
    scope: files
    output_format: eslint-json
    tags: [lint, typescript, fast]

  - id: ts-typecheck
    match: ["**/*.ts", "**/*.tsx"]
    cmd: "pnpm tsc --noEmit"
    scope: project
    concurrency_group: ts
    output_format: tsc
    tags: [build, typescript]

  - id: ts-test-unit
    match: ["**/*.ts", "**/*.tsx"]
    cmd: "pnpm vitest related {files} --run --reporter=json"
    scope: files
    output_format: vitest-json
    tags: [test, unit, fast, typescript]

  - id: ts-test-integration
    match: ["**/*.ts", "**/*.tsx"]
    cmd: "pnpm vitest run --config integration.config.ts --reporter=json"
    scope: project
    output_format: vitest-json
    tags: [test, integration, slow, typescript]

  - id: rust-clippy
    match: ["**/*.rs"]
    cmd: "cargo clippy --message-format=json -- -D warnings"
    scope: project
    concurrency_group: cargo
    output_format: clippy-json
    tags: [lint, build, rust]

  - id: rust-test
    match: ["**/*.rs"]
    cmd: "cargo nextest run --message-format=json"
    scope: project
    concurrency_group: cargo
    output_format: nextest-json
    tags: [test, rust]

  - id: go-lint
    match: ["**/*.go"]
    cmd: "golangci-lint run --out-format=json {files}"
    scope: files
    output_format: golangci-json
    tags: [lint, go]

  - id: go-build
    match: ["**/*.go"]
    cmd: "go build ./..."
    scope: project
    concurrency_group: go
    tags: [build, go]

  - id: go-test
    match: ["**/*.go"]
    cmd: "go test -json ./..."
    scope: project
    concurrency_group: go
    output_format: gotest-json
    tags: [test, go]

  - id: csharp-build
    match: ["**/*.cs"]
    cmd: "dotnet build --nologo /clp:NoSummary"
    scope: project
    concurrency_group: dotnet
    tags: [build, csharp]

  - id: csharp-test
    match: ["**/*.cs"]
    cmd: "dotnet test --logger:trx --nologo"
    scope: project
    concurrency_group: dotnet
    tags: [test, csharp]

  - id: php-lint
    match: ["**/*.php"]
    cmd: "vendor/bin/phpstan analyse {files} --error-format=json"
    scope: files
    output_format: phpstan-json
    tags: [lint, php]

  - id: php-test
    match: ["**/*.php"]
    cmd: "vendor/bin/pest --filter {files}"
    scope: files
    tags: [test, php]

profiles:
  quick:
    description: "Fast checks for inline feedback during editing"
    tags:
      include: [lint]
      exclude: [slow]
    timeout_seconds: 15
    fail_fast: true
    parallel: true

  standard:
    description: "Lint + build + unit tests for completion checks"
    tags:
      include: [lint, build, test]
      exclude: [slow, integration]
    timeout_seconds: 120
    fail_fast: false
    parallel: true

  full:
    description: "Everything including integration tests"
    # no tag filter = all checks match
    timeout_seconds: 600

  ci:
    description: "What CI runs — strictest, no cache"
    include_profiles: [full]
    cache: false
    fail_fast: false

  pre-commit:
    description: "Lint + typecheck on staged files only"
    tags:
      include: [lint, build]
      exclude: [slow, integration]
    scope_override: staged
    timeout_seconds: 60

settings:
  parallel: true
  cache: true
  cache_dir: .cerberus/cache
  sessions_dir: .cerberus/sessions
  max_stop_iterations: 5
  max_capture_bytes: 4194304     # 4 MB ring buffer per check
  agent_format:
    max_issues_per_check: 8
    max_issues_total: 32
    max_raw_lines: 40            # head-truncation for tools without parsers
```

### Profile composition rules

- `tags.include` / `tags.exclude` select checks: matches iff (has every include tag OR include is empty) AND (has no exclude tag).
- `include_profiles` unions resolved check sets from referenced profiles.
- `additional_checks: [id, ...]` adds checks to the resolved set (escape hatch).
- `excluded_checks: [id, ...]` removes checks from the resolved set (escape hatch).
- `checks: [id, ...]` — explicit enumeration. Use sparingly; tags are the canonical mechanism.
- `scope_override` forces the file resolution strategy regardless of CLI flags.
- Profile-level `cache: false` disables caching for this run.
- Profile-level `timeout_seconds` applies to the *total* run, not per-check. Per-check overrides via the `timeout_seconds` field on the check.

### Well-known tags (conventions, not enforced)

- Stage: `lint`, `build`, `test`
- Speed: `fast`, `slow`
- Test scope: `unit`, `integration`, `e2e`
- Language: `typescript`, `rust`, `go`, `csharp`, `php`, etc.

---

## 7. CLI

```
cerberus run <profile> [flags]
cerberus plan <profile> [flags]        # show what would run, don't execute
cerberus list                          # list available profiles and checks
cerberus track-file [--file <path>]    # append to touched-files log (PostToolUse use)
cerberus session-start                 # write session timestamp, clear prior session state
cerberus cache clear
cerberus cache info
cerberus fix <profile> [flags]         # run fix_cmd for fixable issues (v2)
```

### Flags for `run` and `plan`

- `--files <paths>` — explicit file list, comma-separated or repeated
- `--changed` — git modified + staged (default)
- `--staged` — git staged only
- `--since <ref>` — git diff against ref (v2)
- `--all` — entire repo (v2)
- `--session-id <id>` — session scope; also reads `$CERBERUS_SESSION_ID`
- `--agent <name>` — agent adapter (mutually exclusive with `--format`)
- `--format <fmt>` — raw formatter: `human` (default for TTY), `json`, `agent`
- `--no-cache` — bypass cache for this run
- `--no-parallel` — serialize execution (for debugging)
- `--timeout <seconds>` — override profile timeout
- `--check <id>` — run only one check from the profile (for debugging)
- `--verbose` — include diagnostic info (cache hits, skip reasons, etc.) in output

### Exit codes

- `0` — all checks passed (or agent adapter handled blocking via its transport)
- `1` — one or more checks failed (raw `--format` path)
- `2` — configuration error
- `3` — internal error
- `124` — timeout

---

## 8. Agent Adapters and Hook Integration

The `--agent` mechanism is how Cerberus integrates with any hook system. Each adapter declares: (a) which formatter to use, (b) how to wrap that output as a transport the consumer expects, (c) any pre-execution input parsing (e.g. reading stdin for hook payloads).

### The `claude-code` adapter

Canonical wiring in Claude Code's `settings.json`:

```json
{
  "hooks": {
    "PostToolUse": [
      {
        "matcher": "Write|Edit|MultiEdit",
        "hooks": [
          {
            "type": "command",
            "command": "cerberus track-file"
          },
          {
            "type": "command",
            "command": "cerberus run quick --agent claude-code"
          }
        ]
      }
    ],
    "Stop": [
      {
        "matcher": "",
        "hooks": [
          {
            "type": "command",
            "command": "cerberus run standard --agent claude-code",
            "timeout": 180
          }
        ]
      }
    ],
    "SessionStart": [
      {
        "matcher": "",
        "hooks": [
          {
            "type": "command",
            "command": "cerberus session-start"
          }
        ]
      }
    ]
  }
}
```

Session ID is forwarded from Claude Code's session payload (read from stdin in hook invocations) or passed explicitly via `--session-id`.

### Contract

The `claude-code` adapter:

1. Reads stdin JSON. Extracts `session_id` (used if `--session-id` not passed). Extracts `stop_hook_active` (hard backstop).
2. Increments the session's stop iteration counter on a fail-block.
3. If counter ≥ `max_stop_iterations`: exits 0 with no decision, emits `Cerberus: gave up after N attempts. Final state above.` to stderr. The agent stops normally.
4. If `stop_hook_active` is true AND the counter isn't being tracked: exits 0 (legacy backstop for misconfig).
5. Runs the profile against the resolved file set.
6. On all checks passing: exits 0, no decision. Resets counter to 0.
7. On any check failing: exits 0, emits `{"decision": "block", "reason": "<agent-formatted text>"}` to stdout.

### Agent formatter output (the failure text)

Per-check structured, issue-budgeted, with explicit directive:

```
❌ TYPESCRIPT LINT (2 errors in 1 file)
  src/auth/session.ts:42:5  '@typescript-eslint/no-unused-vars'
    'token' is declared but never read.
  src/auth/session.ts:58:12 '@typescript-eslint/no-explicit-any'
    Avoid 'any' type.

❌ TYPESCRIPT BUILD (1 error)
  src/api.ts:67:23  TS2345
    Argument of type 'string | undefined' is not assignable to 'string'.
  NOTE: src/api.ts is not in this session's touched files. This may be a
  pre-existing error or a concurrent agent's work. Fix if able; otherwise
  report back to the user.

✅ TESTS (12 passed)

Fix the lint and build errors. Tests are passing.
```

Key properties (see ADR-0006):

- `file:line:col` format so the agent can navigate directly
- Issue-budgeted truncation: 8 issues per check, 32 total (defaults; tunable)
- Ranking: errors > warnings > info, then touched-session files first, then source order
- Per-check "and N more" hint when truncated
- Explicit "Fix X. Y is fine." directive computed from the result set
- "Not in this session's touched files" annotation for project-scoped failures on foreign files
- Cached results render identically to fresh ones (no `(cached)` suffix unless `--verbose`)
- Skipped checks omitted entirely

---

## 9. Architecture

### Language: Rust

Reasoning:

- **Startup matters.** Runs on every Stop and possibly every edit. Rust binary start dominates; no interpreter init.
- **Single static binary.** Drop in PATH, works on any machine with no runtime dependency. Critical for Docker sandboxes, fresh worktrees, CI runners, machines without Node.
- **Polyglot environments.** Projects in C# and PHP often live on machines that have never had Node installed. Cerberus shouldn't require Node just to run a C# build.
- **Native parallel process management.** tokio + proper process group handling avoids zombie processes and stdout deadlocks that bite you in Node.
- **Infrastructure, not product.** Cerberus has a stable surface (read config, read stdin, run commands, write stdout). The "write once, never touch" property suits Rust's slower iteration vs. faster runtime.

### Crate layout

```
cerberus/
├── crates/
│   ├── core/         # CheckRunResult, Issue, profile resolution, planner
│   ├── config/       # YAML parsing, validation, profile composition (tag-driven)
│   ├── runner/       # process execution, timeout, capture, concurrency-group orchestration
│   ├── parsers/      # tool-specific output parsers (eslint, ruff, clippy, etc.)
│   ├── files/        # affected-files resolution (git, session log, explicit)
│   ├── cache/        # hash + lookup + store; pass-global, fail-per-session
│   ├── sessions/     # session lifecycle, touched-files log, stop iteration counter
│   ├── formatters/   # human, json, agent
│   ├── agents/       # agent adapters (claude-code at v1)
│   └── cli/          # argument parsing, top-level orchestration
└── docs/
```

Each crate independently testable. CLI is thin — parses args, loads config, builds plan, runs, formats. All logic lives in named crates.

### Key dependencies

- `clap` — CLI parsing
- `serde` + `serde_yaml` + `serde_json` — config and output
- `tokio` — async process dispatch
- `globset` — file pattern matching
- `git2` — git diff for affected files
- `sha2` — cache hashing
- `owo-colors` — human formatter
- `notify` — file watching (v2 watch mode)

### Execution flow

```
1. Parse CLI args
2. Load .cerberus/config.yaml
3. Resolve session-id (--session-id > $CERBERUS_SESSION_ID > "default")
4. Resolve profile (apply include_profiles, additional_checks, excluded_checks, tag selection)
5. Determine file set (CLI flags → session touched-files log → git → fallback)
6. Build execution plan:
   - For each check selected by the profile:
     - Skip if no matched files in set (file-scoped) OR no files match glob at all (project-scoped)
     - Compute cache key (file contents + cmd + config_hash)
     - Look up pass cache (global), then fail cache (session) → if hit, mark cached, skip execution
   - Group checks by concurrency_group
7. Execute plan:
   - Checks in different concurrency groups run in parallel
   - Checks in the same concurrency group serialize
   - Apply per-check and total timeouts
   - Capture stdout, stderr, exit code, duration into a bounded ring buffer
   - On exit code 127 / "not found" stderr → mark Skipped silently
8. Parse output:
   - If check has output_format, dispatch to parser → Vec<Issue>
   - Otherwise treat raw stdout/stderr as the message
9. Update caches:
   - Passes → global cache
   - Failures → this session's failure cache
10. Format via requested formatter or agent adapter
11. Emit to stdout, exit with appropriate code
```

### Process management

- Kill the process group on timeout (use `setpgrp` on Unix, job objects on Windows) — important for `npm`/`pnpm` wrappers that spawn child processes.
- Bounded 4 MB ring buffer per check (head + tail with a `... N bytes truncated ...` marker). Default tunable via `settings.max_capture_bytes`.
- Optional `working_dir` per check, defaults to repo root.
- Optional per-check `timeout_seconds` overrides profile total for that check; profile total is a hard ceiling.
- Env: inherit parent env in full. (Per-check env config is v2.)

### `{files}` substitution

- Short file lists → expanded as positional args via `{files}`.
- Long lists (>~32 KB argv combined) → check author declares `{files_file}` instead; Cerberus writes a newline-separated list to a temp file and substitutes the path. Authors choose one placeholder; Cerberus does not silently switch (eslint can't read a path file).
- Files containing spaces or special chars are individually quoted in the `{files}` form.
- If file list is empty for a file-scoped check, the check is `Skipped` — agent formatter omits it.
- Project-scoped check with `{files}` in `cmd` → config error at load time.

---

## 10. Caching

### Cache key

SHA-256 of:

- File contents (concatenated, in canonical order) of files in scope for this check
- The check's `cmd` string verbatim
- The config file's hash

Tool version detection is deferred to v2 (Open Question #4 closed for v1).

### Cache split (see ADR-0003)

- **Pass cache** — global at `.cerberus/cache/<hash>.json`. Shared across sessions because passes are deterministic on inputs.
- **Fail cache** — per-session at `.cerberus/sessions/<id>/cache/<hash>.json`. Flakes don't poison other sessions.

### Cache entry

Stores the **full CheckRunResult body** (issues, raw_stdout, raw_stderr, status, timing). On cache hit, Cerberus marks `cached: true` and skips execution but the formatters render the result identically to a fresh run.

### Behavior

- On run: hash inputs, look up pass cache, then session fail cache. First hit wins. Mark `cached: true`, skip execution.
- No TTL. Content + cmd + config determines correctness. When any input changes, the key changes and we miss.
- `--no-cache` bypasses lookup AND skips writing new entries.
- `cerberus cache clear` removes all entries (pass + every session's fail cache).
- `session-start` for a given session ID wipes that session's prior fail cache, giving a clean slate when re-using IDs.
- Pass cache pruning: simple LRU eviction at 10k entries (default; tunable).

---

## 11. Affected-Files Detection

### Priority order

1. `--files <paths>` — explicit, always wins
2. Profile `scope_override` — e.g. `pre-commit` forces `staged`
3. CLI flag — `--staged`, `--changed`, `--since`, `--all`
4. Current session's touched-files log at `.cerberus/sessions/<id>/touched-files` if exists and non-empty
5. Default — `--changed` (git modified + staged)

### Session lifecycle

- `cerberus session-start [--session-id <id>]` — creates `.cerberus/sessions/<id>/`, writes `session-start` timestamp, clears prior touched-files log and failure cache for that ID. If no `--session-id`, uses `"default"`.
- `cerberus track-file [--file <path>] [--session-id <id>]` — appends to that session's log. If `--file` is not provided, reads JSON from stdin (Claude Code hook payload format) and extracts the touched file path.
- `cerberus run [--session-id <id>]` — reads that session's touched-files log as priority-4 fallback. Does **not** consume or clear the log; entries persist for the session's lifetime.

### Git integration

- `--changed` → `git diff --name-only HEAD` + `git diff --name-only --cached`
- `--staged` → `git diff --name-only --cached`
- `--since <ref>` → `git diff --name-only <ref>...HEAD` (v2)
- `--all` → `git ls-files` (v2)

All git operations run against the repo root, discovered by walking up from CWD.

### Filtering

- Files not matching any check's `match` glob are dropped early.
- Files in `.gitignore` are filtered by `git ls-files` naturally.
- Future: respect `.cerberusignore` for additional exclusions.

---

## 12. Output Parsers

### Built-in parsers (v1)

| Tool          | Format                  | Parser id       |
| ------------- | ----------------------- | --------------- |
| eslint        | `--format json`         | `eslint-json`   |
| tsc           | text (regex)            | `tsc`           |
| vitest        | `--reporter=json`       | `vitest-json`   |
| clippy        | `--message-format=json` | `clippy-json`   |

### Deferred to v2

| Tool          | Format                  | Parser id       |
| ------------- | ----------------------- | --------------- |
| nextest       | `--message-format=json` | `nextest-json`  |
| golangci-lint | `--out-format=json`     | `golangci-json` |
| go test       | `-json`                 | `gotest-json`   |
| phpstan       | `--error-format=json`   | `phpstan-json`  |
| dotnet build  | text (regex)            | `msbuild`       |

### Parser contract

Each parser consumes raw stdout (and optionally stderr) and produces `Vec<Issue>`. If parsing fails (malformed JSON, unexpected schema), the parser returns an error and Cerberus falls back to treating raw output as the message.

### Adding a new parser

Implement a trait:

```rust
trait OutputParser {
    fn id(&self) -> &str;
    fn parse(&self, stdout: &str, stderr: &str) -> Result<Vec<Issue>>;
}
```

Register in the parsers crate. No core changes needed.

### Fallback parser (raw)

For tools without a structured-output mode, the "raw" parser:

- Treats entire stdout+stderr as a single "message" issue
- Uses exit code to determine pass/fail
- No file/line attribution
- `agent` formatter head-truncates to 40 lines (default; tunable via `settings.agent_format.max_raw_lines`)

This is intentionally minimal — if you want structured output, give Cerberus a JSON-output flag for that tool.

---

## 13. Stack Integration (Future)

These are not v1 requirements but inform the design.

### Telemetry to Manticore (model router)

Cerberus emits per-run events to a configurable endpoint:

```json
{
  "event": "cerberus_run_complete",
  "profile": "standard",
  "duration_ms": 12400,
  "checks_run": 8,
  "checks_passed": 7,
  "checks_failed": 1,
  "session_id": "...",
  "agent_id": "...",
  "model_id": "...",
  "stop_iteration": 2
}
```

Manticore correlates this with which model produced the code under test, generating per-model quality metrics (retries needed, time-to-green, etc.).

### Argus (code indexer) integration

On a Cerberus failure, optionally include relevant symbols from Argus in the hook output so the agent gets pre-fetched context for fixes. Reduces the agent's need to re-grep.

### Legato (orchestrator) per-worktree config

Each worktree spawned by Legato has its own `.cerberus/config.yaml` and its own session ID. This is the canonical multi-agent isolation deployment (per ADR-0004). Agents self-police independently. Merge queue can refuse to merge worktrees whose last Cerberus run wasn't clean.

### Staccato (PR stacking) pre-stack check

Before stacking a branch, run `cerberus run pre-commit`. Prevent broken commits from entering the stack.

---

## 14. Open Questions

1. **Cache backend.** Flat JSON files vs SQLite. Leaning JSON for v1; revisit if cache lookup becomes a bottleneck (unlikely under a few thousand entries).
2. **Monorepo workspace resolution.** How to handle `pnpm --filter`, `cargo -p`, `dotnet sln` so checks scope correctly to the right workspace. v2.
3. ~~**Slow-test tier mechanics.**~~ Resolved by ADR-0005: tag-driven selection. Slow tests carry `slow` tag; profiles include/exclude accordingly.
4. ~~**Tool version detection.**~~ Resolved: deferred to v2 (gold-plating for v1). v1 cache key is content + cmd + config hash; users `cerberus cache clear` after a tool upgrade.
5. **`cerberus fix` semantics.** v2. Default plan: "run fix_cmds for last-run failures, no confirm needed since they're idempotent."
6. **Watch mode.** `cerberus watch --profile quick` that re-runs on file change. v2.
7. **Per-user overrides.** `.cerberus/user.yaml` (gitignored) overlaying project config. v2.
8. **Chimera adapter identity.** Same as `claude-code` or its own? Currently assumed identical; if Chimera's hook contract diverges, ship `chimera` as a separate adapter in v1.
9. **Codex integration shape.** Wrapper script around `cerberus run --format agent` with exit code conventions, or a dedicated `codex` adapter? Not v1, but worth pinning down before shipping the adapter mechanism externally.

---

## 15. v1 Scope

Ship the smallest thing that proves the agent feedback loop end-to-end.

### Included in v1

| Area | v1 |
|---|---|
| CLI | `run`, `plan`, `list`, `track-file`, `session-start`, `cache clear/info` |
| Profiles | `quick`, `standard` (others available via config) |
| Profile selection | Tag-based (`tags.include`/`exclude`), `include_profiles`, `additional_checks`, `excluded_checks` |
| Check scope | `files`, `project` |
| Concurrency | Parallel by default, `concurrency_group` for serialization |
| File set sources | `--files`, `--changed`, `--staged`, session touched-files log, default |
| Sessions | `--session-id` / `$CERBERUS_SESSION_ID`, per-session touched-files log + failure cache |
| Cache | Pass-global, fail-per-session, JSON file backend, content+cmd+config-hash key |
| Stop loop | `max_stop_iterations` counter (default 5) + `stop_hook_active` backstop |
| Formatters | `human`, `json`, `agent` |
| Agent adapters | `claude-code` (Chimera shares if hook contract is identical) |
| Agent rendering | Issue-budgeted truncation w/ ranking, "not in touched files" hint, computed Fix directive |
| Parsers | `eslint-json`, `tsc`, `clippy-json`, `vitest-json` + raw fallback |
| Languages | TypeScript, Rust at launch; C#/Go/PHP follow as config |
| Process | Process-group kill, 4 MB ring buffer w/ head+tail truncation, optional per-check `working_dir` + `timeout_seconds` |
| Missing tools | Detect exit 127 / "not found" stderr → silent Skipped |
| Multi-agent | Documented worktree-per-agent stance (no built-in isolation) |

### Deferred to v2+

- Telemetry to Manticore
- SARIF and GitHub Actions formatters
- `chimera` and `codex` agent adapters
- Workspace/monorepo resolution
- `cerberus fix` command
- Watch mode
- Per-user config overlays
- Tool version in cache key
- Per-check env config (`env`, `unset_env`, `clean_env`)
- `--since <ref>`, `--all` flags
- `fail_soft_on_missing_tool` config knob
- Additional parsers (golangci, msbuild, phpstan, nextest, gotest)
- Argus integration
- Global parallelism cap (`max_parallel_checks`)

### Estimated effort

**7-10 days focused work for v1.** The thin slice (config + execution + JSON formatter) is 3-5 days. The polish that makes the agent loop succeed >90% of the time per success criterion 1 — issue-budgeted formatter, session model, stop iteration counter, concurrency groups, claude-code adapter — is the remaining time. Don't ship the thin slice without the polish; the polish IS the product per ADR-0001.

### Day-one validation

Write the `CheckRunResult` schema and the `agent` formatter *first*, before any execution logic. Hand-construct a fake result, format it, paste into Claude's prompt manually, verify it produces the right fix-up behavior. If the output design is wrong, find out before building the execution engine.

---

## 16. Success Criteria

Cerberus is successful if:

1. **Agent feedback loop closes reliably.** When checks fail, the formatted output causes the agent to fix the right issue >90% of the time without spiraling or fixating on passing checks.
2. **Startup is Rust-native.** Binary start dominates the cold-path; no interpreter init. (Measured "process start to ready to execute plan": target ≤ 50ms in practice.)
3. **Cache hit rate ≥ 50%** in steady-state agent sessions. (Agents edit the same files repeatedly; most checks should short-circuit via the global pass cache.)
4. **Single binary install.** `curl | tar` or `cargo install cerberus` works on Mac/Linux/Windows without additional dependencies.
5. **Adding a new language is config-only.** Adding Kotlin support means adding YAML, not Rust code. (Tag-driven profile selection makes this actually true; see ADR-0005.)
6. **Replaceable in either direction.** A team can swap Cerberus for Trunk + a shell wrapper, or vice versa. Cerberus's value-add is the agent layer, not a moat on polyglot orchestration.

---

## 17. Naming Note

"Cerberus" collides with **Cerberus Testing**, an established open-source test automation platform. The collision is in adjacent space (testing tools) but different category (test automation platform vs. local quality gate). For personal/team use the collision is immaterial; if Cerberus is ever published widely, a rename is cheap (binary name + config dir + hook command — all find-and-replaceable).

Decision: ship as Cerberus, defer the rename decision until/unless it becomes a publishing concern.

---

## Appendix: Architecture Decisions

This spec is the snapshot; the *why* lives in `docs/adr/`:

- ADR-0001 — Agent-first positioning
- ADR-0002 — Agent adapters separate from formatters
- ADR-0003 — Sessions with split pass/fail caching
- ADR-0004 — Multi-agent isolation via worktrees
- ADR-0005 — Tag-driven profile selection
- ADR-0006 — Issue-budgeted agent formatter
