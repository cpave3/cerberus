## ADDED Requirements

### Requirement: Execution plan as a separate phase

Cerberus SHALL build the execution plan as a deterministic, inspectable phase before any check runs. The plan SHALL contain, for each check selected by the profile: the check's id, the matched file subset (for `files` scope) or `null` (for `project` scope), whether the check is `Skipped` (with reason), and the computed cache key.

#### Scenario: Plan is deterministic for fixed inputs

- **WHEN** the same config, profile, and file set are passed twice
- **THEN** the produced plans are byte-identical (same order, same cache keys)

### Requirement: Skip reasons recorded in the plan

A check SHALL be marked `Skipped` in the plan (without execution) when any of the following are true: it is `files`-scoped and no resolved file matches its globs; it is `project`-scoped and no resolved file matches its globs; the plan's cache lookup is satisfied by a hit (treated as cache-hit, not skip).

#### Scenario: Empty file-scoped match is skipped with reason "no matching files"

- **WHEN** a file-scoped check matches `**/*.ts` and the resolved file set contains no `.ts` files
- **THEN** the plan contains an entry for the check with status `Skipped` and skip_reason `"no matching files"`

### Requirement: `cerberus plan <profile>` surfaces the plan without executing

`cerberus plan <profile>` SHALL build the plan exactly as `cerberus run` would, then emit a human-readable summary (default) or JSON (`--format json`) listing each check, its matched files, its concurrency group, and its cache status, without invoking any check command.

#### Scenario: plan command does not spawn check processes

- **WHEN** the user runs `cerberus plan standard`
- **THEN** no check command is executed (verifiable by checking that no shell-out happens)

#### Scenario: plan --format json emits a stable schema

- **WHEN** the user runs `cerberus plan standard --format json`
- **THEN** the output is valid JSON containing an array of plan entries with fields `check_id`, `files`, `concurrency_group`, `cache_status`

### Requirement: Concurrency grouping

The planner SHALL group checks by their `concurrency_group` value. Checks with the same non-null group serialize against each other at execution time. Checks with `concurrency_group: null` (the default) run unconstrained-parallel against any other check.

#### Scenario: Two cargo checks share a group

- **WHEN** `rust-clippy` and `rust-test` both declare `concurrency_group: cargo`
- **THEN** the plan records them in the same group and execution serializes them

#### Scenario: Default group is unconstrained

- **WHEN** a check declares no `concurrency_group`
- **THEN** it runs in parallel with every other check whose group is also null

### Requirement: Cache-key computation at plan time

Each plan entry SHALL include a cache key computed as SHA-256 of (concatenated canonical-order file contents in scope ‖ check's `cmd` string verbatim ‖ config hash). For project-scoped checks, "files in scope" means every file in the resolved file set that matches the check's globs.

#### Scenario: Key changes when file contents change

- **WHEN** a file in scope is edited byte-for-byte
- **THEN** the cache key for any check covering that file changes

#### Scenario: Key changes when cmd changes

- **WHEN** the user edits the check's `cmd` in config
- **THEN** the cache key changes (and the config hash also changes, doubly invalidating)

### Requirement: Cache lookup at plan time

For each plan entry, Cerberus SHALL look up the cache key first in the global pass cache, then in the active session's fail cache. The first hit SHALL set the plan entry's status to `cached` with the stored `CheckRunResult` body, and the runner SHALL NOT execute that check.

#### Scenario: Pass-cache hit short-circuits execution

- **WHEN** a check's cache key exists in `.cerberus/cache/`
- **THEN** the plan marks it `cached` and execution is skipped
