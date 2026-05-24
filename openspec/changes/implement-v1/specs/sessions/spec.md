## ADDED Requirements

### Requirement: Session identification

Cerberus SHALL resolve the active session ID using this priority order: `--session-id <id>` flag, then `$CERBERUS_SESSION_ID` environment variable, then the literal `"default"`.

#### Scenario: Flag beats environment

- **WHEN** the user passes `--session-id a` and `CERBERUS_SESSION_ID=b` is set
- **THEN** the active session is `a`

#### Scenario: Environment used when flag absent

- **WHEN** no `--session-id` is passed and `CERBERUS_SESSION_ID=b` is set
- **THEN** the active session is `b`

#### Scenario: Default session used when neither set

- **WHEN** no `--session-id` is passed and `CERBERUS_SESSION_ID` is unset
- **THEN** the active session is `default`

### Requirement: Session directory layout

Per-session state SHALL live at `<sessions_dir>/<id>/` (defaulting to `.cerberus/sessions/<id>/`) and SHALL contain `session-start` (RFC 3339 timestamp), `touched-files` (newline-separated paths), `stop-iterations` (integer counter), and a `cache/` subdirectory for that session's fail cache.

#### Scenario: Directory is created lazily

- **WHEN** Cerberus runs against a session id that has never been used
- **THEN** the session directory and its files are created on first write without error

### Requirement: `session-start` command

`cerberus session-start [--session-id <id>]` SHALL create the session directory, write the current timestamp to `session-start`, truncate `touched-files`, reset `stop-iterations` to 0, and remove all entries in that session's `cache/` subdirectory.

#### Scenario: Re-running session-start with the same id resets state

- **WHEN** session `s` has 3 touched files, a stop counter of 2, and several fail-cache entries
- **THEN** after `cerberus session-start --session-id s`, the touched-files log is empty, the counter is 0, and the fail cache is empty

#### Scenario: session-start does not touch the global pass cache

- **WHEN** `cerberus session-start` runs
- **THEN** `.cerberus/cache/` (global) is left untouched

### Requirement: `track-file` command

`cerberus track-file [--file <path>] [--session-id <id>]` SHALL append the given path to the active session's `touched-files` log. If `--file` is omitted, Cerberus SHALL read JSON from stdin and extract the touched file path from a Claude Code PostToolUse hook payload (`tool_input.file_path` for Write/Edit, or each `edits[].file_path` for MultiEdit).

#### Scenario: --file appends to the log

- **WHEN** the user runs `cerberus track-file --file src/a.ts --session-id s`
- **THEN** `src/a.ts` is appended to `.cerberus/sessions/s/touched-files`

#### Scenario: stdin JSON extracts the file path

- **WHEN** stdin contains `{"tool_input": {"file_path": "src/a.ts"}}` and no `--file` is passed
- **THEN** `src/a.ts` is appended to the active session's log

#### Scenario: MultiEdit payload appends every file

- **WHEN** stdin contains a MultiEdit payload with `edits` referencing `[src/a.ts, src/b.ts]`
- **THEN** both paths are appended

#### Scenario: Malformed stdin is a silent no-op

- **WHEN** stdin is not valid JSON or contains no recognizable file path
- **THEN** Cerberus exits 0 without writing to the log (hook must not block agent work)

### Requirement: Touched-files log persistence

The touched-files log SHALL persist across runs within a session — only `session-start` clears it. `cerberus run` SHALL read but not consume or modify the log.

#### Scenario: Repeated runs see the same log

- **WHEN** `cerberus run` is invoked twice in a session without an intervening `session-start`
- **THEN** both runs see the same touched-files entries

### Requirement: Stop iteration counter

The session SHALL maintain a `stop-iterations` counter that the `claude-code` agent adapter increments on each fail-block. The counter SHALL reset to 0 on every all-passing run.

#### Scenario: Counter persists between Stop hook invocations

- **WHEN** the `claude-code` adapter fails-with-block on a run
- **THEN** the next run starts with an incremented counter

#### Scenario: Counter clears on all-passing run

- **WHEN** all checks pass
- **THEN** `stop-iterations` is written back as 0

### Requirement: Pluralized log on concurrent track-file invocations

`cerberus track-file` writes SHALL be append-only and SHOULD use an atomic append (`O_APPEND` open + single `write`) so concurrent invocations in the same session do not lose lines or corrupt the file.

#### Scenario: Two simultaneous track-file calls preserve both entries

- **WHEN** two `cerberus track-file --file X` and `cerberus track-file --file Y` calls race in the same session
- **THEN** the resulting log contains both `X` and `Y` on separate lines
