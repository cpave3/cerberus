## ADDED Requirements

### Requirement: Parallel-by-default execution

Cerberus SHALL execute checks in parallel by default. Checks in distinct (or null) `concurrency_group`s SHALL run concurrently; checks within the same non-null `concurrency_group` SHALL serialize against each other.

#### Scenario: Two independent checks run concurrently

- **WHEN** two checks with no concurrency_group are in the plan
- **THEN** their start times overlap

#### Scenario: Same-group checks serialize

- **WHEN** two checks share `concurrency_group: cargo`
- **THEN** the second starts only after the first completes

### Requirement: `--no-parallel` serialization

When `--no-parallel` is passed, Cerberus SHALL execute every check serially in plan order regardless of concurrency groups.

#### Scenario: --no-parallel serializes everything

- **WHEN** `cerberus run standard --no-parallel` is invoked with 4 independent checks
- **THEN** at most one check process is alive at any moment

### Requirement: `{files}` and `{files_file}` substitution

For a `files`-scoped check, Cerberus SHALL substitute placeholders in the check's `cmd`: `{files}` is replaced with the matched file list as shell-safe positional arguments (each individually quoted to handle spaces and special characters); `{files_file}` is replaced with the path to a temporary file holding a newline-separated list. A check's `cmd` MAY use one placeholder but not both; using both is a config error at load time.

#### Scenario: Files with spaces are individually quoted

- **WHEN** the matched file list is `[a b.ts, c.ts]` and `cmd` contains `{files}`
- **THEN** the substituted command quotes each path so the underlying tool receives two arguments

#### Scenario: Long file list automatically uses files_file when declared

- **WHEN** the check declares `{files_file}` in `cmd` and the resolved list is 5000 files
- **THEN** Cerberus writes a newline-separated temp file and substitutes its path

#### Scenario: Both placeholders in cmd is a config error

- **WHEN** a check's `cmd` contains both `{files}` and `{files_file}`
- **THEN** Cerberus exits with code 2 at config-load time

### Requirement: Process group lifecycle

Cerberus SHALL spawn each check in its own process group (Unix `setpgid` / Windows job object) and SHALL kill the entire group on timeout, ensuring that wrapper processes like `npm`/`pnpm` do not leave orphan children running.

#### Scenario: Timeout kills the entire process tree

- **WHEN** a check command spawns child processes and exceeds its timeout
- **THEN** every child in the group is signaled and reaped (no orphans remain)

### Requirement: Timeout enforcement

Cerberus SHALL enforce both per-check `timeout_seconds` (if set on the check) and profile-level `timeout_seconds` (applies to total run). A check exceeding its per-check timeout SHALL be killed and recorded as `TimedOut`. A run exceeding the profile total timeout SHALL cancel still-running checks and emit `TimedOut` for them.

#### Scenario: Per-check timeout fires

- **WHEN** a check declares `timeout_seconds: 5` and its command runs 10 seconds
- **THEN** the check is killed at ~5 seconds and recorded as `TimedOut` with `duration_ms` ≈ 5000

#### Scenario: --timeout CLI flag overrides profile total

- **WHEN** `cerberus run standard --timeout 30` is invoked
- **THEN** the total run is bounded by 30 seconds, regardless of the profile's configured `timeout_seconds`

### Requirement: Bounded output capture

Cerberus SHALL capture each check's stdout and stderr into a bounded ring buffer sized by `settings.max_capture_bytes` (default 4 MB). When output exceeds the buffer, Cerberus SHALL preserve the head and tail with a clearly marked truncation indicator in between (e.g. `... N bytes truncated ...`).

#### Scenario: Large stdout is head+tail truncated

- **WHEN** a check writes 16 MB of stdout under a 4 MB cap
- **THEN** the captured output contains the first ~2 MB, a truncation marker, and the last ~2 MB

#### Scenario: Capture does not deadlock the child process

- **WHEN** a check writes large output to both stdout and stderr concurrently
- **THEN** both streams are drained continuously and the child runs to completion without blocking

### Requirement: Missing tool detection

A check whose process exits with code 127 OR whose stderr contains a recognizable "command not found"/"is not recognized" signature SHALL be marked `Skipped` with skip_reason `"tool not found: <tool>"`, not `Failed`. The agent formatter omits skipped checks entirely; the human formatter shows them with their reason.

#### Scenario: exit 127 marks the check skipped

- **WHEN** a check's `cmd` is `eslint {files}` and `eslint` is not on PATH
- **THEN** the check status is `Skipped` with skip_reason naming `eslint`

### Requirement: Working directory and environment

Each check SHALL run with CWD set to the repo root by default, or to the check's optional `working_dir` (resolved relative to repo root) when set. The child process SHALL inherit the parent environment in full (per-check env customization is deferred to v2).

#### Scenario: Per-check working_dir is honored

- **WHEN** a check declares `working_dir: frontend`
- **THEN** its process is spawned with CWD `<repo-root>/frontend`

### Requirement: Result capture

For each executed check, Cerberus SHALL produce a `CheckRunResult` with: `check_id`, `profile`, `status`, `skip_reason` (only when status is `Skipped`), `duration_ms`, `files_checked`, `issues` (populated by the parser), `raw_stdout`, `raw_stderr`, `cached: false`.

#### Scenario: Successful check yields Passed with empty issues

- **WHEN** a check exits 0 and produces no parseable issues
- **THEN** the `CheckRunResult` has `status: Passed`, `issues: []`

#### Scenario: Failing check yields Failed with parsed issues

- **WHEN** a check exits non-zero and the parser produces 3 issues
- **THEN** the `CheckRunResult` has `status: Failed` and `issues.len() == 3`

### Requirement: fail_fast semantics

When a profile sets `fail_fast: true`, on the first check whose result is `Failed`, Cerberus SHALL cancel still-running checks (marking them as a non-error skip) and emit results immediately.

#### Scenario: fail_fast cancels in-flight work

- **WHEN** a `fail_fast: true` profile runs 5 checks in parallel and the second to finish is a `Failed`
- **THEN** the remaining checks are signaled to stop and their results are not included in the output set (or are emitted as `Skipped` with a fail-fast reason — implementation choice, but consistent)
