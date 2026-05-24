## ADDED Requirements

### Requirement: File set priority order

Cerberus SHALL resolve the affected file set in the following strict priority order, stopping at the first source that yields a non-empty result:

1. `--files <paths>` (explicit, comma-separated or repeated)
2. Profile `scope_override`
3. CLI flag — `--staged` or `--changed`
4. Current session's touched-files log
5. Default — `--changed` (git modified + staged)

#### Scenario: Explicit --files wins over every other source

- **WHEN** the user passes `--files src/a.ts --changed --session-id s1` and session `s1` has a non-empty touched-files log
- **THEN** the resolved file set is exactly the files passed in `--files`

#### Scenario: Profile scope_override beats CLI flag

- **WHEN** the profile sets `scope_override: staged` and the user passes `--changed`
- **THEN** the resolved file set comes from `git diff --name-only --cached`

#### Scenario: Session log used when no CLI flag and log is non-empty

- **WHEN** no `--files`/`--staged`/`--changed` is passed, the profile has no `scope_override`, and the session log lists files
- **THEN** the file set is read from `.cerberus/sessions/<id>/touched-files`

#### Scenario: Default --changed used when nothing else applies

- **WHEN** no flags are passed, no profile override exists, and the session log is empty or missing
- **THEN** the file set comes from `git diff --name-only HEAD` unioned with `git diff --name-only --cached`

### Requirement: Git integration

`--changed` SHALL union the output of `git diff --name-only HEAD` and `git diff --name-only --cached`. `--staged` SHALL use `git diff --name-only --cached`. Git operations SHALL run with CWD set to the discovered repository root.

#### Scenario: Git errors surface as configuration errors

- **WHEN** `git` is not on PATH or the CWD is not inside a git working tree
- **THEN** Cerberus exits with code 2 and a clear diagnostic

#### Scenario: Deleted files are excluded from the set

- **WHEN** a file appears in `git diff --name-only HEAD` as deleted
- **THEN** Cerberus omits it from the file set (no check should attempt to read a deleted file)

### Requirement: File filtering

Files in the resolved set SHALL be retained iff they match at least one check's `match` glob. Filtering is applied before per-check matching so unrelated files don't waste work.

#### Scenario: File not matching any glob is dropped

- **WHEN** the file set contains `notes.md` and no check declares a `match` glob covering `.md`
- **THEN** `notes.md` is removed before check matching begins

### Requirement: Per-check file matching

For a `files`-scoped check, the substituted file list SHALL be the subset of the resolved file set that matches the check's `match` globs. For a `project`-scoped check, the check SHALL run iff at least one file in the resolved set matches its globs (otherwise the check is `Skipped`).

#### Scenario: file-scoped check with no matching files is skipped

- **WHEN** the file set is `[foo.go]` and a check matches `**/*.ts`
- **THEN** the check is marked `Skipped` with a reason

#### Scenario: project-scoped check with at least one matching file runs

- **WHEN** the file set is `[foo.ts]` and a project-scoped TypeScript typecheck matches `**/*.ts`
- **THEN** the typecheck runs against the whole project

#### Scenario: project-scoped check with no matching files is skipped

- **WHEN** the file set contains no TypeScript files and a project-scoped TS typecheck matches `**/*.ts`
- **THEN** the typecheck is skipped (don't run `tsc` on a Rust-only change)
