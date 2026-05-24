## ADDED Requirements

### Requirement: Adapter as formatter + transport bundle

An agent adapter SHALL be a named bundle declaring (a) which formatter to use for the rendered text, (b) how to wrap that text as a transport envelope on stdout, (c) any pre-execution input parsing such as reading stdin. Adapters SHALL be selected via `--agent <name>`. `--agent` and `--format` SHALL be mutually exclusive.

#### Scenario: --agent and --format are mutually exclusive

- **WHEN** the user passes both `--agent claude-code` and `--format json`
- **THEN** Cerberus exits with code 2 and a diagnostic explaining the mutual exclusion

### Requirement: `claude-code` adapter — stdin handling

The `claude-code` adapter SHALL read JSON from stdin (when available, non-blocking detection acceptable). When parsed, it SHALL extract `session_id` (used iff `--session-id` is not passed) and `stop_hook_active` (boolean, used as a hard backstop).

#### Scenario: session_id from stdin used when flag absent

- **WHEN** stdin contains `{"session_id": "abc123"}` and no `--session-id` flag is passed
- **THEN** the active session is `abc123`

#### Scenario: --session-id flag beats stdin session_id

- **WHEN** stdin contains `{"session_id": "abc"}` and the user passes `--session-id xyz`
- **THEN** the active session is `xyz`

#### Scenario: Malformed stdin tolerated

- **WHEN** stdin is empty, not JSON, or missing the expected fields
- **THEN** Cerberus falls back to `--session-id` / env / default and continues; it does not error

### Requirement: `claude-code` adapter — pass behavior

When every check passes, the `claude-code` adapter SHALL exit 0, emit no decision JSON on stdout, and reset the session's `stop-iterations` counter to 0.

#### Scenario: All-passing run resets counter

- **WHEN** session `s` has `stop-iterations: 3` and a Stop hook run passes every check
- **THEN** after the run, `stop-iterations` is 0 and stdout contains no `decision` JSON

### Requirement: `claude-code` adapter — fail behavior

When one or more checks fail, the `claude-code` adapter SHALL: (a) increment the session's `stop-iterations` counter, (b) emit `{"decision": "block", "reason": "<agent-formatter-text>"}` as a single JSON object to stdout, (c) exit 0 (Claude Code interprets `decision: block` for control flow; non-zero exit would be treated as an error rather than a block).

#### Scenario: Failed run emits block decision

- **WHEN** a check fails
- **THEN** stdout contains exactly one JSON object with `decision: "block"` and a `reason` string sourced from the `agent` formatter

#### Scenario: Counter increments on fail-block

- **WHEN** session `s` has `stop-iterations: 1` and a Stop hook run fails
- **THEN** after the run, `stop-iterations` is 2

### Requirement: `claude-code` adapter — iteration backstop

When the session's `stop-iterations` counter is ≥ `settings.max_stop_iterations` (default 5) at the start of a failed run, the adapter SHALL NOT emit a block decision; it SHALL exit 0 and write `Cerberus: gave up after N attempts. Final state above.` to stderr, allowing the agent to stop normally.

#### Scenario: Counter ≥ max gives up cleanly

- **WHEN** `stop-iterations` is 5 and `max_stop_iterations` is 5, and a Stop hook run fails
- **THEN** stdout contains no `decision` JSON, stderr contains the gave-up notice, exit is 0

#### Scenario: stop_hook_active backstop honored when counter is absent

- **WHEN** stdin reports `stop_hook_active: true` and the session has never tracked iterations
- **THEN** the adapter exits 0 with no decision (legacy protection against misconfig)

### Requirement: `claude-code` adapter — reason text source

The `reason` string in the block envelope SHALL be produced by the `agent` formatter using the run's `Vec<CheckRunResult>`. No additional wrapping, prefix, or suffix SHALL be added by the adapter beyond JSON-encoding it as a string.

#### Scenario: Reason matches agent formatter output

- **WHEN** the `agent` formatter would produce text `T` for a given result set
- **THEN** parsing the adapter's JSON output yields a `reason` field whose value equals `T`

### Requirement: Adapter dispatch table

Cerberus SHALL maintain a dispatch table mapping `--agent` names to adapter implementations. The v1 table SHALL contain exactly one entry: `claude-code`. An unrecognized `--agent` name SHALL cause Cerberus to exit with code 2 and list the available adapter names.

#### Scenario: Unknown adapter is rejected with a helpful message

- **WHEN** the user passes `--agent codex` (not in v1)
- **THEN** Cerberus exits with code 2 naming `codex` as unknown and listing `claude-code` as the available option
