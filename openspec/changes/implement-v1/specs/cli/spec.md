## ADDED Requirements

### Requirement: Top-level binary and subcommands

The `cerberus` binary SHALL expose the following subcommands in v1: `run`, `plan`, `list`, `track-file`, `session-start`, `cache clear`, `cache info`. Invoking the binary without a subcommand SHALL print a usage summary and exit with code 2.

#### Scenario: No subcommand prints usage

- **WHEN** the user runs `cerberus` with no arguments
- **THEN** usage text is printed and the exit code is 2

#### Scenario: Each documented subcommand is recognized

- **WHEN** the user runs any of `run`, `plan`, `list`, `track-file`, `session-start`, `cache clear`, `cache info` with `--help`
- **THEN** subcommand-specific usage is printed and the exit code is 0

### Requirement: `cerberus run <profile>` flags

`cerberus run <profile>` SHALL accept: `--files <paths>`, `--changed`, `--staged`, `--session-id <id>`, `--agent <name>`, `--format <fmt>`, `--no-cache`, `--no-parallel`, `--timeout <seconds>`, `--check <id>`, `--verbose`.

#### Scenario: --format and --agent are mutually exclusive

- **WHEN** the user passes both `--format agent` and `--agent claude-code`
- **THEN** exit code is 2 with a clear diagnostic

#### Scenario: --check filters to a single check

- **WHEN** the user passes `--check ts-lint`
- **THEN** only `ts-lint` is included in the plan (every other check is omitted, not skipped)

#### Scenario: --files takes comma-separated or repeated values

- **WHEN** the user passes `--files a.ts,b.ts` or `--files a.ts --files b.ts`
- **THEN** the file set is `[a.ts, b.ts]` in both cases

### Requirement: `cerberus plan <profile>` flags

`cerberus plan <profile>` SHALL accept the same file-selection and session flags as `run` (`--files`, `--changed`, `--staged`, `--session-id`) plus `--format <fmt>` for plan rendering. It SHALL NOT execute any check.

#### Scenario: plan accepts the same file selection as run

- **WHEN** the user runs `cerberus plan standard --staged`
- **THEN** the plan is built from staged files and emitted

### Requirement: `cerberus list`

`cerberus list` SHALL emit, in either human or JSON form, every defined profile (with its description and resolved check ids) and every check (with id, scope, tags, and whether it has an `output_format`).

#### Scenario: list shows defined profiles and checks

- **WHEN** the user runs `cerberus list`
- **THEN** the output names every profile and every check in the loaded config

### Requirement: Exit code conventions

Cerberus SHALL use the following exit codes consistently:

- `0` — all checks passed, OR an agent adapter handled the failure via its transport (Claude Code block-decision)
- `1` — one or more checks failed on the raw `--format` path
- `2` — configuration error (bad YAML, missing config, unknown adapter, mutually exclusive flags, etc.)
- `3` — internal error (panic recovery, unexpected I/O failure outside child processes)
- `124` — total-run timeout exceeded

#### Scenario: Raw failure exits 1

- **WHEN** `cerberus run standard --format json` runs and 1 check fails
- **THEN** exit code is 1

#### Scenario: Adapter handles failure with exit 0

- **WHEN** `cerberus run standard --agent claude-code` runs and 1 check fails (counter under limit)
- **THEN** exit code is 0 and stdout contains the block-decision JSON

#### Scenario: Config error exits 2

- **WHEN** `.cerberus/config.yaml` contains a project-scoped check using `{files}`
- **THEN** exit code is 2

#### Scenario: Total timeout exits 124

- **WHEN** the profile's total `timeout_seconds` is exceeded
- **THEN** exit code is 124

### Requirement: Default format selection

When neither `--format` nor `--agent` is passed, Cerberus SHALL default to `--format human` if stdout is a TTY, otherwise `--format json`.

#### Scenario: TTY defaults to human

- **WHEN** `cerberus run standard` is invoked with stdout attached to a terminal
- **THEN** the human formatter is used

#### Scenario: Pipe defaults to json

- **WHEN** `cerberus run standard | cat`
- **THEN** the json formatter is used

### Requirement: `--verbose` semantics

`--verbose` SHALL include diagnostic detail in human-format output: cache-hit annotations (`(cached)`), skip reasons (already present non-verbose), parser-fallback notices, and an end-of-run timing summary per check.

#### Scenario: Verbose marks cached results

- **WHEN** a check result is loaded from cache and `--verbose` is set
- **THEN** the human output marks the line with `(cached)`

### Requirement: Help output

`cerberus --help` SHALL list every subcommand with a one-line description. Each subcommand's `--help` SHALL list its flags with concise descriptions and explicit notes on mutual exclusions.

#### Scenario: --help lists every subcommand

- **WHEN** the user runs `cerberus --help`
- **THEN** the output mentions `run`, `plan`, `list`, `track-file`, `session-start`, `cache`
