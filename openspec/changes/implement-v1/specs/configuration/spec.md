## ADDED Requirements

### Requirement: Config file location and discovery

Cerberus SHALL load configuration from `.cerberus/config.yaml` at the repository root. The repository root SHALL be discovered by walking up from the current working directory until a `.cerberus/` directory or a `.git` directory is found.

#### Scenario: Config loaded from repo root

- **WHEN** Cerberus is invoked from a subdirectory of a repo containing `.cerberus/config.yaml`
- **THEN** Cerberus resolves the repo root by walking upward and loads the config

#### Scenario: Missing config file is a configuration error

- **WHEN** no `.cerberus/config.yaml` is found anywhere from the CWD up to the filesystem root
- **THEN** Cerberus exits with code 2 and writes a diagnostic to stderr naming the expected path

### Requirement: Check schema

A check entry SHALL declare `id` (unique within the config), `match` (a list of glob patterns), `cmd` (the command string), and `scope` (either `files` or `project`). It MAY declare `fix_cmd`, `output_format`, `tags`, `concurrency_group`, `working_dir`, and per-check `timeout_seconds`.

#### Scenario: Project-scoped check with `{files}` in cmd is rejected at load time

- **WHEN** the config contains a check with `scope: project` and `{files}` (or `{files_file}`) in its `cmd`
- **THEN** Cerberus exits with code 2 naming the offending check id

#### Scenario: Duplicate check ids are rejected

- **WHEN** two checks share the same `id`
- **THEN** Cerberus exits with code 2 naming the duplicate

#### Scenario: Unknown `scope` value is rejected

- **WHEN** a check's `scope` is neither `files` nor `project`
- **THEN** Cerberus exits with code 2 naming the offending check and value

### Requirement: Profile schema and tag-driven selection

A profile SHALL select its checks via `tags.include` and `tags.exclude` by default. A check matches a profile iff it has every tag listed in `tags.include` (or `tags.include` is empty/omitted) AND has no tag listed in `tags.exclude`.

#### Scenario: Include filter requires every listed tag

- **WHEN** a profile sets `tags.include: [lint, typescript]` and a check has tags `[lint, fast]`
- **THEN** the check does not match the profile

#### Scenario: Empty include matches all checks not excluded

- **WHEN** a profile omits `tags.include` and sets `tags.exclude: [slow]`
- **THEN** every check without the `slow` tag matches the profile

#### Scenario: Exclude tag removes an otherwise-matching check

- **WHEN** a check has tags `[lint, slow]` and the profile selects `tags.include: [lint]`, `tags.exclude: [slow]`
- **THEN** the check is excluded from the profile

### Requirement: Profile composition escape hatches

Profiles SHALL support `include_profiles` (union the resolved check sets of referenced profiles), `additional_checks` (add specific check ids), `excluded_checks` (remove specific check ids), and `checks` (explicit enumeration). Composition is evaluated as: start from `tags`-driven selection union `include_profiles`'d sets, add `additional_checks`, remove `excluded_checks`.

#### Scenario: include_profiles unions resolved sets

- **WHEN** profile `ci` declares `include_profiles: [full]` and `full` resolves to checks `[a, b, c]`
- **THEN** `ci`'s resolved set includes `a`, `b`, and `c`

#### Scenario: additional_checks adds checks bypassing tag filters

- **WHEN** a profile has `tags.include: [lint]` and `additional_checks: [rust-test]`
- **THEN** `rust-test` is in the resolved set even though it lacks the `lint` tag

#### Scenario: excluded_checks removes checks from the resolved set

- **WHEN** a profile resolves to `[a, b, c]` via tags and declares `excluded_checks: [b]`
- **THEN** the final resolved set is `[a, c]`

#### Scenario: include_profiles cycles are rejected

- **WHEN** profile `a` includes profile `b`, and profile `b` includes profile `a`
- **THEN** Cerberus exits with code 2 reporting the cycle

### Requirement: Execution settings

Profiles SHALL support `timeout_seconds` (applies to the total run, default unbounded for v1 but settable), per-check `timeout_seconds` (applies to a single check), `fail_fast` (stop on first failure), `parallel` (enable/disable parallel execution), `cache` (enable/disable cache for this profile), and `scope_override` (force a file resolution strategy regardless of CLI flags).

#### Scenario: Profile-level cache=false disables caching

- **WHEN** a profile sets `cache: false`
- **THEN** runs of that profile bypass both pass and fail caches and do not write new entries

#### Scenario: scope_override forces file resolution

- **WHEN** a profile sets `scope_override: staged` and the user passes `--changed`
- **THEN** Cerberus resolves files via `--staged` semantics

### Requirement: Settings block

The top-level `settings` block SHALL configure `parallel` (global default), `cache` (global default), `cache_dir`, `sessions_dir`, `max_stop_iterations` (default 5), `max_capture_bytes` (default 4 MB), and `agent_format` (with `max_issues_per_check` default 8, `max_issues_total` default 32, `max_raw_lines` default 40).

#### Scenario: Defaults applied when settings block omitted

- **WHEN** the config omits the `settings` block entirely
- **THEN** Cerberus uses the documented defaults for every setting

### Requirement: Config hash for cache keying

Cerberus SHALL compute a stable SHA-256 hash of the loaded config bytes (after canonical serialization) and SHALL expose it for use in cache keys.

#### Scenario: Hash changes when config changes

- **WHEN** the user edits the config and reruns
- **THEN** the config hash differs from the previous run's hash
