# Cerberus

A polyglot quality gate for AI coding agent feedback loops. Cerberus runs the
lint / build / test commands you care about against the files an agent (or you)
just touched, parses the results, and emits LLM-readable failure text the agent
can read and act on.

It plugs into Claude Code's hooks (and any other hook system or shell) via the
`--agent <name>` adapter mechanism. The agent loop is the design center;
everything else — git hooks, CI, editor save hooks — is supported and secondary.

For the why behind every load-bearing decision, see [`SPEC.md`](SPEC.md),
[`CONTEXT.md`](CONTEXT.md), and the ADRs under [`docs/adr/`](docs/adr/).

## Status

v1. Single static binary, Rust, no runtime dependencies. TypeScript and Rust
are the launch language pair; C#, Go, PHP, and anything else follow as config.

## Install

```sh
git clone <this repo>
cd cerberus
cargo install --path crates/cli
```

This builds and installs the `cerberus` binary into `$CARGO_HOME/bin`
(typically `~/.cargo/bin`, which should already be on your PATH).

Requirements:

- Rust stable (1.75 or newer — see `rust-toolchain.toml`).
- `git` on PATH if you want `--changed` / `--staged` file-set detection.
- The lint / build / test tools you reference from `.cerberus/config.yaml`
  (eslint, tsc, vitest, cargo clippy, etc. — Cerberus is an orchestrator, not
  a linter; it shells out to whatever you have installed).

Verify:

```sh
cerberus --help
cerberus --version  # if your install picked up the version string
```

## Quick start

### 1. Drop a config in your repo

Create `.cerberus/config.yaml` at your repo root. Here is a starter for a
TypeScript + Rust project — copy, prune what you don't use, add what you do.

```yaml
# .cerberus/config.yaml

checks:
  - id: ts-lint
    match: ["**/*.ts", "**/*.tsx"]
    cmd: "pnpm eslint --format=json {files}"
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

  - id: rust-clippy
    match: ["**/*.rs"]
    cmd: "cargo clippy --message-format=json -- -D warnings"
    scope: project
    concurrency_group: cargo
    output_format: clippy-json
    tags: [lint, build, rust]

  - id: rust-test
    match: ["**/*.rs"]
    cmd: "cargo nextest run"
    scope: project
    concurrency_group: cargo
    tags: [test, rust]

profiles:
  quick:
    description: "Fast feedback during editing"
    tags:
      include: [lint]
      exclude: [slow]
    timeout_seconds: 15
    fail_fast: true

  standard:
    description: "Completion check — lint + typecheck + unit tests"
    tags:
      include: [lint, build, test]
      exclude: [slow, integration]
    timeout_seconds: 120

  full:
    description: "Everything"
    timeout_seconds: 600

  pre-commit:
    description: "Lint + typecheck on staged files only"
    tags:
      include: [lint, build]
      exclude: [slow, integration]
    scope_override: staged

settings:
  parallel: true
  cache: true
  max_stop_iterations: 5
  agent_format:
    max_issues_per_check: 8
    max_issues_total: 32
    max_raw_lines: 40
```

Profiles compose by tag selection, plus `include_profiles`,
`additional_checks`, and `excluded_checks` escape hatches. See
[`SPEC.md`](SPEC.md) §6 for the full schema.

### 2. Try it from the shell

```sh
# See what would run
cerberus plan quick

# Actually run it against your modified files (git diff + staged)
cerberus run quick

# Run against an explicit file list
cerberus run quick --files src/auth/session.ts,src/auth/login.ts

# Run against staged files only
cerberus run quick --staged

# Whole-profile run with verbose diagnostics
cerberus run standard --verbose
```

`cerberus list` shows the resolved profiles and checks from your config.

### 3. Wire it into Claude Code

Add these to your Claude Code `settings.json` (project-local at
`.claude/settings.json`, or global at `~/.claude/settings.json`):

```json
{
  "hooks": {
    "SessionStart": [
      {
        "matcher": "",
        "hooks": [
          { "type": "command", "command": "cerberus session-start" }
        ]
      }
    ],
    "PostToolUse": [
      {
        "matcher": "Write|Edit|MultiEdit",
        "hooks": [
          { "type": "command", "command": "cerberus track-file" },
          { "type": "command", "command": "cerberus run quick --agent claude-code" }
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
    ]
  }
}
```

What each hook does:

- **`SessionStart`** — resets the session's touched-files log, stop-iteration
  counter, and fail cache so a new conversation starts clean.
- **`PostToolUse`** — after every Write / Edit / MultiEdit, appends the
  touched path to the session log, then runs `quick` against just that file
  for inline lint feedback.
- **`Stop`** — when the agent reports task complete, runs `standard` against
  the session's touched files. If anything fails, the `claude-code` adapter
  emits a `{"decision": "block", "reason": "<failure text>"}` JSON blob on
  stdout — Claude Code reads that and re-prompts the agent with the failure.

The agent retries until everything passes, or until
`max_stop_iterations` (default 5) is reached, after which Cerberus exits 0
with a `gave up` notice on stderr and the agent stops cleanly.

### 4. Concurrent agents

If you're running multiple agents in parallel git worktrees, give each one
its own session ID:

```sh
CERBERUS_SESSION_ID=$(uuidgen) claude
```

…or pass `--session-id <id>` to each invocation. Touched-files logs and
failure caches stay separate per session; the pass cache is shared globally
across sessions so identical content isn't re-linted. See ADR-0003 and
ADR-0004 for the design.

## CLI reference

```
cerberus run <profile>                      Run a profile against the resolved file set
cerberus plan <profile>                     Show what would run, don't execute
cerberus list                               List profiles and checks
cerberus track-file                         Append to the current session's touched-files log
cerberus session-start                      Reset session state for a new conversation
cerberus cache clear                        Wipe all caches (pass + every session's fail cache)
cerberus cache info                         Show cache statistics
cerberus hooks install --tool <name>        Install hook config for claude-code or chimera
```

Useful flags for `run` and `plan`:

| Flag                  | What it does                                            |
| --------------------- | ------------------------------------------------------- |
| `--files <paths>`     | Explicit file list (comma-separated or repeated)        |
| `--changed`           | Files modified or staged in git (default)               |
| `--staged`            | Files staged in git only                                |
| `--session-id <id>`   | Session scope; also reads `$CERBERUS_SESSION_ID`        |
| `--agent <name>`      | Agent adapter (v1: `claude-code`). Excludes `--format`. |
| `--format <fmt>`      | Raw formatter: `human`, `json`, `agent`                 |
| `--no-cache`          | Bypass cache lookups and writes for this run            |
| `--no-parallel`       | Serialize execution (debugging)                         |
| `--timeout <seconds>` | Override profile timeout                                |
| `--check <id>`        | Run only one check from the profile                     |
| `--verbose`           | Include cache hits, skip reasons, parser diagnostics    |

Exit codes:

- `0` — all checks passed (or an agent adapter handled blocking via stdout)
- `1` — one or more checks failed via the raw `--format` path
- `2` — configuration error
- `3` — internal error
- `124` — timeout

## File-set resolution

Cerberus picks the affected file set in priority order:

1. `--files <paths>` (explicit, always wins)
2. Profile `scope_override` (e.g. `pre-commit` forces `staged`)
3. CLI flag — `--staged`, `--changed`
4. The current session's touched-files log
5. Default — `--changed` (git modified + staged)

The touched-files log is what makes the agent loop accurate: it captures
edits as they happen via `cerberus track-file`, including edits that aren't
saved or staged yet — more reliable than `git diff` for live agent work.

## Caching

Cache keys are SHA-256 of `(file contents + cmd + config hash)`. There is no
TTL; when any input changes, the key changes and Cerberus misses naturally.

- **Pass cache** is global (`.cerberus/cache/`). Shared across all sessions.
- **Fail cache** is per-session (`.cerberus/sessions/<id>/cache/`). Flakes in
  one agent's session don't poison another's.

`cerberus cache clear` wipes both; `cerberus cache info` reports counts and
sizes. Add `.cerberus/cache/` and `.cerberus/sessions/` to `.gitignore` (your
repo's, not Cerberus's — those entries are already in this repo's gitignore
for development).

After upgrading a linter (eslint, tsc, etc.) you'll want
`cerberus cache clear` since tool versions aren't part of the cache key in
v1.

## What v1 doesn't include

Deferred to a future version (see [`SPEC.md`](SPEC.md) §15):

- SARIF / GitHub Actions formatters
- `--since <ref>`, `--all` file-set flags
- `cerberus fix` (run `fix_cmd`s for fixable issues)
- `cerberus watch` mode
- Telemetry sink
- `chimera`, `codex` agent adapters
- Monorepo workspace resolution (pnpm filters, cargo `-p`, dotnet sln)
- Per-user config overlays
- Tool versions in cache keys (use `cerberus cache clear` after upgrades)

## Development

The workspace is laid out as ten crates under `crates/`:

```
crates/
├── core/         # canonical types: CheckRunResult, Issue, Plan, ...
├── config/       # YAML loading + tag-driven profile composition
├── sessions/     # session lifecycle, touched-files log, stop counter
├── files/        # file-set resolution (git, session log, explicit)
├── cache/        # pass-global / fail-per-session JSON cache
├── planning/     # execution plan builder
├── parsers/      # eslint-json, tsc, vitest-json, clippy-json, raw
├── runner/       # tokio process execution, concurrency groups
├── formatters/   # human, json, agent
├── agents/       # claude-code agent adapter
└── cli/          # the cerberus binary
```

Run all tests:

```sh
cargo test --workspace
```

Build a release binary:

```sh
cargo build --release
# target/release/cerberus
```

Spec scenarios live under
[`openspec/changes/implement-v1/specs/`](openspec/changes/implement-v1/specs/)
and every one has a test backing it.

## License

TBD.
