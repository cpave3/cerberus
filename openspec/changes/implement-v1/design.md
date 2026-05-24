## Context

The repository is doc-only today: `SPEC.md` (PRD), `CONTEXT.md` (ubiquitous language), and six ADRs that lock in the high-leverage decisions. The ADRs are already integrated into the spec — they aren't being relitigated here. This design is the bridge from those documents to a buildable v1: crate layout, key types, the order in which subsystems get implemented, and the trade-offs that are still live.

The product target (per ADR-0001) is the agent feedback loop, not polyglot orchestration as such. The agent formatter, the touched-files log, and the per-session model are the differentiated value. The thin slice (config → run → JSON output) is not enough to validate the thesis; the polish IS the product. The design must reflect that — agent-side code is not deferred behind a "real" execution engine.

Constraints from the spec:

- Single static binary, Rust, no runtime dependencies. Targets Mac and Linux primarily; Windows compatibility kept achievable but not deeply tested for v1.
- Process startup must be fast (≤50 ms target before plan execution begins).
- Cache hit rate ≥50% in steady-state agent sessions (success criterion 3 from SPEC.md §16).
- Adding a new language is config-only (ADR-0005, success criterion 5).

## Goals / Non-Goals

**Goals**

- Translate the SPEC.md v1 surface into a Rust workspace with a clean crate layout that allows independent testing.
- Define the canonical internal types (`CheckRunResult`, `Issue`, `Plan`, `Profile`, `Check`) and their serialization shapes so the formatters and the JSON contract are stable from day one.
- Identify the day-one validation step (handwritten `CheckRunResult` → `agent` formatter → eyeball in Claude) so the polish gets validated before the execution engine exists.
- Pin the libraries the implementation will use, so dependency churn isn't a recurring decision.

**Non-Goals**

- A line-by-line implementation guide. The specs constrain behavior; this doc constrains architecture.
- Choices already locked by ADRs. Tag-driven selection, the formatter/transport split, the pass/fail cache split, worktree-based multi-agent isolation, and the issue-budgeted formatter are settled. Anything proposing to revisit them belongs in a new ADR.
- v2 wiring (telemetry, SARIF, watch mode, etc.) — listed in the proposal as out-of-scope.

## Decisions

### D1. Crate layout mirrors SPEC.md §9

Ten crates under `crates/`: `core`, `config`, `runner`, `parsers`, `files`, `cache`, `sessions`, `formatters`, `agents`, `cli`. Each independently testable. `cli` is the thin orchestration layer; everything else owns one domain. This isn't novel — it just commits to what the spec already named.

**Why over a flat single-crate**: Independent unit testing per subsystem; faster incremental compilation; clearer dependency edges (e.g. `formatters` does not depend on `runner` — it consumes `core` types only). The marginal compile-time overhead of multiple crates is far outweighed by the test isolation and the explicit dependency graph.

**Why over a deeper split** (e.g. separate crates per parser): Premature. Parsers fit in one crate behind a trait; if one ever needs to evolve independently it can be lifted out.

### D2. `core` exposes the canonical types only

`core` owns `CheckRunResult`, `Issue`, `Plan`, `Severity`, `Status`, `Profile`, `Check`, `Scope`, and resolver utilities (e.g. `glob_match`). It does NOT implement loading, execution, or rendering — those live in their named crates. Other crates depend on `core` for the type surface and on each other only as needed.

**Why**: Keeps `core` cheap to compile and free of heavy deps (no tokio, no serde_yaml). Other crates can rebuild without forcing `core` rebuilds; tests get a small focused dependency set.

### D3. Library choices (locked for v1)

- `clap` (derive macros) — CLI parsing. Battle-tested, fast startup.
- `serde` + `serde_yaml` (read) + `serde_json` (read/write) — config and output.
- `tokio` (multi-thread runtime) — async process dispatch.
- `globset` — file pattern matching (faster than `glob` and supports compiled sets).
- `git2` for git-diff. Vendored libgit2; avoids shelling out to `git` in the hot path. **Reconsider** if compile time bothers us at scale; fallback is shelling out to `git` (`std::process::Command`).
- `sha2` — cache hashing.
- `owo-colors` — human-formatter coloring with TTY detection via `is-terminal`.

`notify` (file watching) deferred — watch mode is v2.

**Why `git2` over shelling out**: Avoids forking a child for every file-set resolution; tighter error surface. Trade-off: increases initial binary size by a few MB and compile time non-trivially. Acceptable for a tool that fires on every Stop hook.

### D4. Execution model: tokio multi-thread + a per-group serialization queue

The runner spawns one tokio task per check. Concurrency groups are enforced by an `Arc<Mutex<()>>` per group held for the duration of the check's process. Checks with `concurrency_group: null` skip the mutex entirely.

**Why over a more elaborate scheduler**: Concurrency-group serialization is the only ordering constraint. Anything fancier (priority queues, dependency DAGs) is gold-plating for v1. Mutex per group is dead simple and visibly correct.

**Process spawning**: `tokio::process::Command` with `kill_on_drop(true)`; explicit `pre_exec` to call `setpgid(0, 0)` so the child becomes the leader of its own group. On timeout we `kill(-pgid, SIGTERM)`, wait briefly, then `kill(-pgid, SIGKILL)`. On Windows: job objects (deferred behind `#[cfg(unix)]` for v1 if it slows us down — minimum is to make it compile cleanly on Windows even if process-group kill is best-effort).

### D5. Output capture as ring buffer

The naïve "collect into `Vec<u8>`" capture deadlocks on any tool that writes >64KB to stderr while we're not draining. The runner uses two tokio tasks per child to drain stdout/stderr concurrently into a bounded ring buffer (`max_capture_bytes`, default 4MB). The buffer keeps the head and tail, replacing the middle with `... N bytes truncated ...`. This matches the behavior promised by execution requirement §"Bounded output capture".

### D6. Cache backend: flat JSON files

`<cache_dir>/<hex-key>.json` per entry. Each file is the serialized `CheckRunResult`. LRU eviction at 10k entries by reading `mtime` on the directory listing.

**Why over SQLite**: SQLite would require a build dependency (bundled or system) and we don't need queries. Get/put on a path-keyed file is the cheapest implementation; the spec's open question #1 explicitly leans this way. If lookups bottleneck (cache > 10k entries with bad eviction), revisit.

**Atomicity**: Write to `<key>.json.tmp` + rename. On concurrent writers (same key, same content), last writer wins idempotently.

### D7. Touched-files log: line-oriented append

`.cerberus/sessions/<id>/touched-files` is one path per line. `cerberus track-file` opens with `O_APPEND` and does a single `write` of `<path>\n`. POSIX guarantees `O_APPEND` writes ≤ `PIPE_BUF` are atomic; on Linux that's 4096 bytes, well above any sane path. Concurrent track-file calls from concurrent hooks don't interleave.

**Why not a structured log (JSON Lines, etc.)**: Cost > benefit. Paths are all we need; we read with `read_to_string + lines()`. No version/metadata needed in v1.

### D8. `--agent claude-code` reads stdin non-blocking

Claude Code's hooks pass JSON on stdin. The adapter probes stdin with a short timeout (e.g. 50 ms via `tokio::time::timeout`) so a manual `cerberus run standard --agent claude-code` from a shell — where nothing pipes data in — doesn't hang.

**Why not require stdin**: Developers will inevitably run the adapter directly while debugging. Hanging is the worst failure mode for a hook script. If no input is found, fall through to `--session-id` / env / default.

### D9. Day-one validation: write the `agent` formatter and `CheckRunResult` first

Per SPEC.md §15 ("Day-one validation"): the formatter shape is the product. Hand-construct a representative failure `Vec<CheckRunResult>` in a test, render through the agent formatter, paste into Claude manually. If the rendering doesn't elicit the right behavior, fix the formatter before building anything else. The execution engine is downstream of the format being right.

**Concrete sequence**: Tasks ordered so that the formatter and the JSON contract land before the runner; the runner lands before the agent adapter; the agent adapter lands before the polish (raw-output truncation, computed Fix directive, cached-result marker). Specs are independently testable but the implementation order is deliberate.

### D10. JSON formatter is the stable contract

The `json` formatter's schema is the canonical machine-readable interface. The `human` and `agent` formatters can change appearance freely; the JSON schema gets additive-only changes within a minor version. This pins the contract every other tool will integrate against (Argus, Manticore, Legato, editor plugins).

**Schema versioning**: Each JSON envelope SHALL carry `cerberus_schema_version: 1`. v2 may introduce a new top-level field but never remove or rename existing ones. (Codified as a test constraint, not a separate spec.)

## Risks / Trade-offs

- **[Risk] Agent formatter shape is wrong on first contact.** → Mitigation: D9 validates it manually before the runner exists. Cheap to revise while only specs and one crate care.
- **[Risk] tokio + git2 + serde_yaml bloat binary and slow cold start.** → Mitigation: measure on real hardware after the slice lands. If we miss the 50ms cold-start target, switch git2 → shell-out and serde_yaml → a smaller YAML reader. Both are local, reversible changes.
- **[Risk] Concurrent project-scoped checks see each other's writes.** → Mitigation: documented in ADR-0004. The "not in touched files" annotation in the agent formatter softens the rough edge. Real isolation is the caller's job (worktrees).
- **[Risk] `git2` compile time slows down CI iteration.** → Mitigation: cache `target/` in CI; if still painful, switch to `git` shell-out (cost: a `Command::new("git")` per run, ~5ms).
- **[Risk] Vitest JSON reporter changes shape between versions.** → Mitigation: parser is graceful on unknown fields; on parser failure, fall back to raw output (covered by parsing spec). Wire a parser-failure metric in `--verbose` so we notice.
- **[Risk] LRU eviction by `mtime` is sloppy.** → Mitigation: it's good enough for v1 (we just need bounded growth). If cache hit rate suffers, swap for an explicit LRU file (deferred to v2).
- **[Risk] Cargo workspace setup adds ceremony for a small project.** → Mitigation: the marginal cost is one `Cargo.toml` per crate; iteration speed wins for testing and compile times.

## Open Questions

The SPEC.md §14 list applies. Re-stating only those that touch v1 implementation choices (not deferred to v2):

- **OQ-1 — git2 vs shell-out to `git`.** Default: `git2`. Switch if binary size / cold start regress.
- **OQ-2 — Concurrent runs of `cerberus run` in the same session.** Two simultaneous Stop hooks. Not impossible if Claude Code restarts a hook. Acceptable behavior: each run reads the touched-files log atomically; both write their own cache entries; whichever runs last wins on stop-counter writes. Tighten only if observed in practice.
- **OQ-3 — Windows fidelity in v1.** Code paths compile, process-group kill is best-effort (no job-object wiring in v1). Document as known limitation; revisit if a Windows user reports.

## Migration Plan

Not applicable — there is nothing to migrate. This change introduces code into an empty workspace.

Bootstrap order (matches the tasks):

1. Cargo workspace + ten empty crate scaffolds.
2. `core` types + `formatters` (json + agent) + agent-formatter unit tests with hand-built fixtures (day-one validation).
3. `config` loader + tag-driven profile resolution + composition.
4. `files`, `sessions` (touched-files log, session-start, track-file).
5. `planning` (build plan + `cerberus plan` command).
6. `cache` (read/write, LRU prune, `cache clear/info`).
7. `parsers` (eslint-json, tsc, vitest-json, clippy-json, raw fallback).
8. `runner` (process spawn, capture, timeout, concurrency groups).
9. `agents` (`claude-code` adapter).
10. `cli` wiring + exit codes + `--help` text + end-to-end smoke test (small fixture repo, `cerberus run quick --agent claude-code`).
