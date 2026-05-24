## ADDED Requirements

### Requirement: Formatter contract

A formatter SHALL be a pure function from `Vec<CheckRunResult>` (plus formatter options like agent budgets) to a textual rendering. Formatters SHALL NOT know about transports — that is the agent adapter's job. The v1 formatter set is `human`, `json`, `agent`.

#### Scenario: Formatter is pure on inputs

- **WHEN** the same `Vec<CheckRunResult>` and options are passed to a formatter twice
- **THEN** the output is byte-identical

### Requirement: `human` formatter

The `human` formatter SHALL produce colored terminal output (auto-disabled when stdout is not a TTY). It SHALL render every check including `Skipped` ones (with their skip reason). It SHALL tail-truncate any raw output to roughly `max_raw_lines` lines when no parser produced structured Issues. With `--verbose`, it SHALL append `(cached)` to results loaded from cache.

#### Scenario: TTY detection drives color

- **WHEN** stdout is piped to a file
- **THEN** the human formatter emits no ANSI escape sequences

#### Scenario: Skipped checks are visible

- **WHEN** a check is `Skipped` with reason "tool not found: eslint"
- **THEN** the human formatter includes a line for that check naming the reason

### Requirement: `json` formatter

The `json` formatter SHALL emit a single JSON document containing the full `Vec<CheckRunResult>` plus run-level metadata (profile, total duration, files_resolved). The schema SHALL be stable across Cerberus minor versions (additive only) and SHALL be the canonical machine-readable contract.

#### Scenario: JSON output is valid and complete

- **WHEN** the json formatter renders 3 results
- **THEN** the output is valid JSON containing all 3 results with every field documented in the schema

#### Scenario: JSON includes raw stdout and stderr

- **WHEN** a check failed with raw output (no parser)
- **THEN** the JSON entry contains `raw_stdout` and `raw_stderr` fields with the captured (possibly truncated) text

### Requirement: `agent` formatter — overall shape

The `agent` formatter SHALL produce LLM-readable failure text targeted at coding agents. Output structure: one block per check that failed or has issues; a trailing computed `Fix X. Y is fine.` directive; passing checks rendered as a single `✅` line; skipped checks omitted entirely.

#### Scenario: Skipped checks are omitted

- **WHEN** the agent formatter renders 3 results: one Passed, one Skipped, one Failed
- **THEN** the output contains the Passed line, the Failed block, and no mention of the Skipped check

#### Scenario: All-passing run yields a brief acknowledgement

- **WHEN** every check passed
- **THEN** the agent formatter emits a short all-clear message (e.g. `All checks passing.`)

### Requirement: `agent` formatter — issue budgeting

The `agent` formatter SHALL truncate by parsed Issue count, not output lines. Defaults: `max_issues_per_check: 8`, `max_issues_total: 32`. When a check exceeds its per-check budget, the formatter SHALL append `... and N more` after the rendered issues. When the total budget is hit, lower-priority checks SHALL be partially or fully truncated with a clear marker.

#### Scenario: Per-check budget enforced

- **WHEN** a check produces 15 Issues with default budget of 8
- **THEN** the agent formatter renders 8 Issues followed by `... and 7 more`

#### Scenario: Total budget enforced across checks

- **WHEN** four checks produce 12 Issues each (48 total) with `max_issues_total: 32`
- **THEN** the cumulative rendered Issues stop at 32, with a clear truncation indicator on the last check

### Requirement: `agent` formatter — Issue ranking

When truncating, the agent formatter SHALL rank Issues by (1) severity descending (Errors before Warnings before Info); (2) files in the current session's touched-files log before files outside it; (3) source order from the tool's output.

#### Scenario: Errors render before Warnings

- **WHEN** a check produces 4 Errors and 4 Warnings under a budget of 4
- **THEN** the rendered output shows the 4 Errors and zero Warnings, with `... and 4 more`

#### Scenario: Touched-files Issues come first

- **WHEN** Issues include one for `src/a.ts` (touched this session) and one for `src/b.ts` (not touched) at the same severity
- **THEN** `src/a.ts` renders before `src/b.ts`

### Requirement: `agent` formatter — file:line:col format

Each rendered Issue SHALL begin with `<file>:<line>:<col>` where line and col are present (omit either if unknown), followed by an optional rule identifier in brackets or quotes, then the message on a new line indented for readability.

#### Scenario: Issue with full coordinates

- **WHEN** an Issue has file `src/a.ts`, line 42, col 5, rule `no-unused-vars`, message `'token' is declared but never read.`
- **THEN** the rendered output contains `src/a.ts:42:5  'no-unused-vars'` on the first line and the message on a continuation line

#### Scenario: Issue without column

- **WHEN** an Issue has file `src/a.ts` and line 42 but no column
- **THEN** the rendered output uses `src/a.ts:42` (no trailing colon)

### Requirement: `agent` formatter — "not in touched files" annotation

For any check whose failing Issues include files that are NOT in the active session's touched-files log, the agent formatter SHALL append a one-paragraph NOTE explaining the file is not in this session's touched files and may be pre-existing or another agent's work, suggesting the agent fix if able or report back otherwise.

#### Scenario: Project-scoped failure on foreign file

- **WHEN** session touched-files contains `[src/auth.ts]` and a tsc failure references `src/api.ts`
- **THEN** the rendered block for that check includes a NOTE mentioning the foreign file

#### Scenario: All failing Issues are in touched files — no NOTE

- **WHEN** every failing Issue's file is in the touched-files log
- **THEN** no NOTE is appended

### Requirement: `agent` formatter — computed Fix directive

The agent formatter SHALL append a single trailing line computed from the result set that names failing categories and confirms passing ones (e.g. `Fix the lint and build errors. Tests are passing.`). The directive SHALL be derived from check tags (`lint`/`build`/`test`) so it generalizes to new languages.

#### Scenario: Mixed pass/fail produces a precise directive

- **WHEN** lint failed, build failed, tests passed
- **THEN** the trailing line reads `Fix the lint and build errors. Tests are passing.`

#### Scenario: All categories failing produces a focused directive

- **WHEN** lint, build, and tests all failed
- **THEN** the trailing line names all three categories without inventing a "passing" clause

### Requirement: `agent` formatter — raw-output truncation

For checks that produced no parsed Issues but have raw output (raw fallback parser), the agent formatter SHALL head-truncate (not tail) the combined stdout+stderr to `settings.agent_format.max_raw_lines` (default 40) so root-cause errors near the top are preserved rather than cascade lines near the bottom.

#### Scenario: Long raw output is head-truncated

- **WHEN** a check has 200 lines of raw stderr and `max_raw_lines: 40`
- **THEN** the rendered block contains the first 40 lines followed by a truncation marker
