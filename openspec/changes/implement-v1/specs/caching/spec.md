## ADDED Requirements

### Requirement: Cache key composition

Cerberus SHALL compute every cache key as the SHA-256 hex digest of the concatenation of: (1) the SHA-256 digests of every file in scope for the check, processed in lexicographically-sorted path order; (2) the check's `cmd` string verbatim; (3) the config hash. Tool version is NOT included in v1 (deferred per SPEC.md §10).

#### Scenario: Same inputs produce identical key

- **WHEN** two runs see identical file contents, the same `cmd`, and the same config
- **THEN** the cache key is identical

#### Scenario: Editing config invalidates all keys

- **WHEN** the user changes any byte in `.cerberus/config.yaml`
- **THEN** every cache key changes because the config hash changes

### Requirement: Pass cache is global

Passing `CheckRunResult`s SHALL be written to `<cache_dir>/<key>.json` (default `.cerberus/cache/`). The pass cache SHALL be shared across all sessions because pass results are deterministic on inputs.

#### Scenario: Pass cache shared across sessions

- **WHEN** session `a` passes a check and writes the result to `.cerberus/cache/<key>.json`, then session `b` runs the same check with identical inputs
- **THEN** session `b` sees a pass-cache hit

### Requirement: Fail cache is per-session

Failing `CheckRunResult`s SHALL be written to `<sessions_dir>/<id>/cache/<key>.json`. The fail cache SHALL NOT be shared across sessions, so transient flakes do not poison other sessions.

#### Scenario: Fail in one session does not affect another

- **WHEN** session `a` records a failure for key `K` and session `b` runs the same check with identical inputs
- **THEN** session `b` misses the fail cache and executes the check

### Requirement: Cache entry payload

A cache entry SHALL store the full serialized `CheckRunResult` (issues, raw_stdout, raw_stderr, status, timing, files_checked) so that on a hit Cerberus can reconstruct the entire result for the formatters to render. Cached results SHALL be rendered identically to fresh results by every formatter, with the sole exception that the `--verbose` flag in `human` output appends a `(cached)` marker.

#### Scenario: Cache hit produces full result for formatting

- **WHEN** a pass-cache hit occurs for a check that originally found 0 issues
- **THEN** the formatter renders the same Passed line as a fresh run

#### Scenario: Cached marker only with --verbose

- **WHEN** the human formatter renders a cached result without `--verbose`
- **THEN** no `(cached)` marker appears in the output

### Requirement: Cache lookup order

For each plan entry, Cerberus SHALL look up the cache key in the pass cache first, then in the active session's fail cache. The first hit wins.

#### Scenario: Pass-cache hit beats fail-cache hit

- **WHEN** the same key exists in both `.cerberus/cache/` and the session's fail cache (an impossible state under normal operation, but defined for safety)
- **THEN** the pass-cache entry is used

### Requirement: Cache write rules

Cerberus SHALL write a cache entry for every executed check whose status is `Passed` (to the global pass cache) or `Failed` (to the active session's fail cache). `Skipped`, `TimedOut`, and `Error` results SHALL NOT be cached.

#### Scenario: TimedOut result is not cached

- **WHEN** a check times out
- **THEN** no entry is written to either cache (so re-running can succeed under different conditions)

#### Scenario: Skipped result is not cached

- **WHEN** a check is skipped because no files match
- **THEN** no entry is written

### Requirement: `--no-cache` flag

When `--no-cache` is passed (or the profile sets `cache: false`), Cerberus SHALL bypass cache lookup AND SHALL NOT write any new cache entries for this run.

#### Scenario: --no-cache disables both read and write

- **WHEN** `cerberus run standard --no-cache` is invoked
- **THEN** no plan entry's status is `cached` and no files are written to either cache directory during the run

### Requirement: `cerberus cache clear`

`cerberus cache clear` SHALL remove all entries from the global pass cache and from every known session's fail cache. It SHALL leave `session-start`, `touched-files`, and `stop-iterations` alone.

#### Scenario: clear removes everything cache-related

- **WHEN** `cerberus cache clear` runs
- **THEN** `.cerberus/cache/` is empty (or deleted), and every `.cerberus/sessions/*/cache/` is empty (or deleted)

#### Scenario: clear preserves session state

- **WHEN** `cerberus cache clear` runs and session `s` has a non-empty `touched-files`
- **THEN** `.cerberus/sessions/s/touched-files` is unchanged

### Requirement: `cerberus cache info`

`cerberus cache info` SHALL emit a human-readable summary containing at minimum: pass cache entry count, total pass cache size on disk, and per-session fail-cache counts and sizes.

#### Scenario: info reports correct counts

- **WHEN** the pass cache has 42 entries and session `s` has 7 fail entries
- **THEN** `cerberus cache info` reports `42` and `7` (with reasonable formatting)

### Requirement: LRU pruning

Cerberus SHALL prune the pass cache to a maximum of 10000 entries (default; configurable) using least-recently-accessed eviction. Pruning SHALL happen lazily after a cache write that crosses the threshold.

#### Scenario: Pass cache stays bounded

- **WHEN** the pass cache holds 10000 entries and a new write occurs
- **THEN** the least-recently-accessed entry is evicted and the cache size returns to 10000
