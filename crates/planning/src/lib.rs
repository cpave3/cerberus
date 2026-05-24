// cerberus-planning — execution plan builder

use std::collections::BTreeMap;
use std::path::PathBuf;

use cerberus_cache::Cache;
use cerberus_core::{CacheStatus, Check, Plan, PlanEntry, Scope};
use cerberus_files::{filter_by_check_globs, match_per_check};

// ------------------------------------------------------------------
// Plan builder
// ------------------------------------------------------------------

/// Context needed to build a plan.
pub struct PlanContext<'a> {
    /// The resolved profile (ordered checks already).
    pub profile: &'a [Check],
    /// The full resolved file set (after priority resolution and
    /// deleted-file dropping).
    pub resolved_files: &'a [PathBuf],
    /// Whether --no-cache was passed.
    pub no_cache: bool,
    /// The profile-level cache flag.
    pub profile_cache: bool,
    /// The global config hash (for cache key computation).
    pub config_hash: &'a str,
    /// Active cache handle ( lookups are skipped when policy is Disabled
    /// or profile_cache is false ).
    pub cache: &'a Cache,
}

/// Build a deterministic execution plan.
///
/// For each check:
/// 1. Match the resolved file set against the check's globs.
/// 2. Compute cache key from matched files + cmd + config hash.
/// 3. If caching is active, look up the key in the cache.
/// 4. Populate `skip_reason` when no files match.
/// 5. Produce a `PlanEntry`.
///
/// Entries are sorted by `check_id` (deterministic ordering).
pub fn build_plan(ctx: &PlanContext<'_>) -> Plan {
    // First, filter the resolved set to files matching at least one
    // check. This is already done by the caller in most cases, but
    // re-doing it here is harmless and makes the crate self-contained.
    let relevant_files: Vec<PathBuf> = filter_by_check_globs(ctx.resolved_files, ctx.profile);

    let mut entries: Vec<PlanEntry> = Vec::with_capacity(ctx.profile.len());

    for check in ctx.profile {
        let per_check = match_per_check(&relevant_files, check);

        let (files_in_scope, skip_reason) = match check.scope {
            Scope::Files => (per_check.files_in_scope.clone(), per_check.skip_reason),
            Scope::Project => {
                // For project scope, files_in_scope remains empty in the plan
                // entry; the runner uses the resolved file set when applicable.
                (Vec::new(), per_check.skip_reason)
            }
        };

        // Compute cache key regardless of caching policy so the key
        // is available for --verbose output.
        let cache_key = compute_cache_key(&files_in_scope, &check.cmd, ctx.config_hash);

        let cache_status = if ctx.no_cache || !ctx.profile_cache {
            CacheStatus::Bypassed
        } else {
            match ctx.cache.lookup(&cache_key) {
                Some(result) => CacheStatus::Hit {
                    result: Box::new(result),
                },
                None => CacheStatus::Miss,
            }
        };

        entries.push(PlanEntry {
            check_id: check.id.clone(),
            files_in_scope,
            concurrency_group: check.concurrency_group.clone(),
            cache_status,
            skip_reason,
            cache_key: Some(cache_key),
        });
    }

    // Deterministic ordering: sort by check_id
    entries.sort_by(|a, b| a.check_id.cmp(&b.check_id));

    Plan { entries }
}

// Re-export the cache key function from cache crate so planning can use
// the same algorithm.
fn compute_cache_key(files: &[PathBuf], cmd: &str, config_hash: &str) -> String {
    cerberus_cache::compute_cache_key(files, cmd, config_hash)
}

/// Group plan entries by their `concurrency_group`.
///
/// Returns a map from group name → entries, plus a separate list of
/// entries with `concurrency_group: None`.
pub fn group_by_concurrency(
    entries: &[PlanEntry],
) -> (BTreeMap<String, Vec<PlanEntry>>, Vec<PlanEntry>) {
    let mut groups: BTreeMap<String, Vec<PlanEntry>> = BTreeMap::new();
    let mut free: Vec<PlanEntry> = Vec::new();

    for entry in entries {
        match &entry.concurrency_group {
            Some(group) => {
                groups.entry(group.clone()).or_default().push(entry.clone());
            }
            None => free.push(entry.clone()),
        }
    }

    (groups, free)
}

// ------------------------------------------------------------------
// Renderers
// ------------------------------------------------------------------

/// Render a plan to a human-readable string.
pub fn render_human(plan: &Plan, resolved_files: &[PathBuf], profile_name: &str) -> String {
    let mut lines = Vec::new();

    lines.push(format!("Plan for profile '{}'", profile_name));
    lines.push(format!("  Resolved files ({}):", resolved_files.len()));
    for f in resolved_files {
        lines.push(format!("    - {}", f.display()));
    }
    lines.push(String::new());

    if plan.entries.is_empty() {
        lines.push("  (no checks selected)".to_string());
        return lines.join("\n");
    }

    let (groups, free) = group_by_concurrency(&plan.entries);

    for (group, entries) in &groups {
        lines.push(format!("  group '{}'", group));
        for entry in entries {
            lines.push(render_entry(entry, 4));
        }
    }

    if !free.is_empty() {
        lines.push("  (no group)".to_string());
        for entry in &free {
            lines.push(render_entry(entry, 4));
        }
    }

    lines.join("\n")
}

fn render_entry(entry: &PlanEntry, indent: usize) -> String {
    let pad = " ".repeat(indent);
    let mut parts = vec![format!("{}- {}", pad, entry.check_id)];

    if let Some(reason) = &entry.skip_reason {
        parts.push(format!("{}  [skipped: {}]", pad, reason));
    }

    match &entry.cache_status {
        CacheStatus::Hit { .. } => parts.push(format!("{}  [cached]", pad)),
        CacheStatus::Bypassed => parts.push(format!("{}  [cache: bypassed]", pad)),
        CacheStatus::Miss => {}
    }

    if !entry.files_in_scope.is_empty() {
        parts.push(format!("{}  files: {:?}", pad, entry.files_in_scope));
    }

    if let Some(key) = &entry.cache_key {
        parts.push(format!("{}  key: {}", pad, &key[..key.len().min(16)]));
    }

    parts.join("\n")
}

/// Render a plan to a JSON string.
pub fn render_json(plan: &Plan) -> String {
    serde_json::to_string_pretty(plan).expect("Plan serializes to JSON")
}

// ==================================================================
// Tests
// ==================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use tempfile::TempDir;

    use cerberus_cache::Cache;
    use cerberus_core::{CheckRunResult, Scope, Status};
    use cerberus_files::drop_deleted;

    // ------------------------------------------------------------------
    // Helpers
    // ------------------------------------------------------------------

    fn make_cache() -> (TempDir, Cache) {
        let tmp = TempDir::new().unwrap();
        let cache_dir = tmp.path().join("cache");
        let sessions_dir = tmp.path().join("sessions");
        let cache = Cache::new(
            &cache_dir,
            &sessions_dir,
            "test",
            cerberus_cache::CachePolicy::Enabled,
            100,
        );
        (tmp, cache)
    }

    fn ts_check(id: &str, scope: Scope) -> Check {
        Check {
            id: id.into(),
            match_patterns: vec!["**/*.ts".into()],
            cmd: "eslint {files}".into(),
            fix_cmd: None,
            scope,
            output_format: None,
            tags: vec!["lint".into()],
            concurrency_group: None,
            working_dir: None,
            timeout_seconds: None,
        }
    }

    fn rs_check(id: &str, scope: Scope, concurrency_group: Option<&str>) -> Check {
        Check {
            id: id.into(),
            match_patterns: vec!["**/*.rs".into()],
            cmd: "cargo clippy".into(),
            fix_cmd: None,
            scope,
            output_format: None,
            tags: vec!["build".into()],
            concurrency_group: concurrency_group.map(String::from),
            working_dir: None,
            timeout_seconds: None,
        }
    }

    // ------------------------------------------------------------------
    // Scenario: Plan is deterministic for fixed inputs
    // ------------------------------------------------------------------

    #[test]
    fn plan_is_deterministic() {
        let (_tmp, cache) = make_cache();
        let checks = vec![
            rs_check("clippy", Scope::Project, Some("cargo")),
            ts_check("ts-lint", Scope::Files),
        ];

        let tmp_dir = TempDir::new().unwrap();
        let file_a = tmp_dir.path().join("a.ts");
        fs::write(&file_a, "a").unwrap();

        let files = drop_deleted(std::slice::from_ref(&file_a));

        let ctx = PlanContext {
            profile: &checks,
            resolved_files: &files,
            no_cache: true,
            profile_cache: true,
            config_hash: "hash1",
            cache: &cache,
        };

        let plan1 = build_plan(&ctx);
        let plan2 = build_plan(&ctx);
        assert_eq!(plan1.entries.len(), 2);
        assert_eq!(plan1, plan2);
    }

    // ------------------------------------------------------------------
    // Scenario: Empty file-scoped match is skipped with reason
    // ------------------------------------------------------------------

    #[test]
    fn file_scoped_no_match_skipped() {
        let (_tmp, cache) = make_cache();
        let checks = vec![ts_check("ts-lint", Scope::Files)];

        // Only a .rs file in the resolved set
        let tmp_dir = TempDir::new().unwrap();
        let file_rust = tmp_dir.path().join("foo.rs");
        fs::write(&file_rust, "fn main() {}").unwrap();
        let files = drop_deleted(&[file_rust]);

        let ctx = PlanContext {
            profile: &checks,
            resolved_files: &files,
            no_cache: true,
            profile_cache: true,
            config_hash: "hash1",
            cache: &cache,
        };

        let plan = build_plan(&ctx);
        assert_eq!(plan.entries.len(), 1);
        assert_eq!(plan.entries[0].check_id, "ts-lint");
        assert_eq!(
            plan.entries[0].skip_reason,
            Some("no matched files".to_string())
        );
        assert!(plan.entries[0].files_in_scope.is_empty());
    }

    // ------------------------------------------------------------------
    // Scenario: project-scoped check with no matching files is skipped
    // ------------------------------------------------------------------

    #[test]
    fn project_scoped_no_match_skipped() {
        let (_tmp, cache) = make_cache();
        let checks = vec![rs_check("rust-clippy", Scope::Project, None)];

        let tmp_dir = TempDir::new().unwrap();
        let file_ts = tmp_dir.path().join("foo.ts");
        fs::write(&file_ts, "x").unwrap();
        let files = drop_deleted(&[file_ts]);

        let ctx = PlanContext {
            profile: &checks,
            resolved_files: &files,
            no_cache: true,
            profile_cache: true,
            config_hash: "hash1",
            cache: &cache,
        };

        let plan = build_plan(&ctx);
        assert_eq!(plan.entries.len(), 1);
        assert_eq!(
            plan.entries[0].skip_reason,
            Some("project scope: no files match".to_string())
        );
        assert!(plan.entries[0].files_in_scope.is_empty());
    }

    // ------------------------------------------------------------------
    // Scenario: project-scoped check with at least one matching file runs
    // ------------------------------------------------------------------

    #[test]
    fn project_scoped_with_match_runs() {
        let (_tmp, cache) = make_cache();
        let checks = vec![rs_check("rust-clippy", Scope::Project, None)];

        let tmp_dir = TempDir::new().unwrap();
        let file_rs = tmp_dir.path().join("foo.rs");
        fs::write(&file_rs, "fn main() {}").unwrap();
        let files = drop_deleted(&[file_rs]);

        let ctx = PlanContext {
            profile: &checks,
            resolved_files: &files,
            no_cache: true,
            profile_cache: true,
            config_hash: "hash1",
            cache: &cache,
        };

        let plan = build_plan(&ctx);
        assert_eq!(plan.entries[0].skip_reason, None);
        assert!(plan.entries[0].files_in_scope.is_empty()); // project scope never lists files
    }

    // ------------------------------------------------------------------
    // Scenario: Two cargo checks share a group
    // ------------------------------------------------------------------

    #[test]
    fn concurrency_grouping() {
        let (_tmp, cache) = make_cache();
        let checks = vec![
            rs_check("rust-clippy", Scope::Project, Some("cargo")),
            rs_check("rust-test", Scope::Project, Some("cargo")),
            ts_check("ts-lint", Scope::Files),
        ];

        let tmp_dir = TempDir::new().unwrap();
        let file_rs = tmp_dir.path().join("foo.rs");
        let file_ts = tmp_dir.path().join("foo.ts");
        fs::write(&file_rs, "fn main() {}").unwrap();
        fs::write(&file_ts, "let x = 1;").unwrap();
        let files = drop_deleted(&[file_rs, file_ts]);

        let ctx = PlanContext {
            profile: &checks,
            resolved_files: &files,
            no_cache: true,
            profile_cache: true,
            config_hash: "hash1",
            cache: &cache,
        };

        let plan = build_plan(&ctx);
        let (groups, free) = group_by_concurrency(&plan.entries);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups.get("cargo").unwrap().len(), 2);
        assert_eq!(free.len(), 1);
    }

    // ------------------------------------------------------------------
    // Scenario: Default group is unconstrained
    // ------------------------------------------------------------------

    #[test]
    fn default_group_is_unconstrained() {
        let (_tmp, cache) = make_cache();
        let checks = vec![ts_check("ts-lint", Scope::Files)];

        let tmp_dir = TempDir::new().unwrap();
        let file_ts = tmp_dir.path().join("foo.ts");
        fs::write(&file_ts, "let x = 1;").unwrap();
        let files = drop_deleted(&[file_ts]);

        let ctx = PlanContext {
            profile: &checks,
            resolved_files: &files,
            no_cache: true,
            profile_cache: true,
            config_hash: "hash1",
            cache: &cache,
        };

        let plan = build_plan(&ctx);
        assert_eq!(plan.entries[0].concurrency_group, None);
        let (groups, free) = group_by_concurrency(&plan.entries);
        assert!(groups.is_empty());
        assert_eq!(free.len(), 1);
    }

    // ------------------------------------------------------------------
    // Scenario: Key changes when file contents change
    // ------------------------------------------------------------------

    #[test]
    fn cache_key_changes_when_content_changes() {
        let tmp = TempDir::new().unwrap();
        let file = tmp.path().join("a.ts");
        fs::write(&file, "alpha").unwrap();

        let key1 = compute_cache_key(std::slice::from_ref(&file), "cmd", "cfg");
        fs::write(&file, "beta").unwrap();
        let key2 = compute_cache_key(&[file], "cmd", "cfg");

        assert_ne!(key1, key2);
    }

    // ------------------------------------------------------------------
    // Scenario: Key changes when cmd changes
    // ------------------------------------------------------------------

    #[test]
    fn cache_key_changes_when_cmd_changes() {
        let tmp = TempDir::new().unwrap();
        let file = tmp.path().join("a.ts");
        fs::write(&file, "alpha").unwrap();

        let key1 = compute_cache_key(std::slice::from_ref(&file), "cmd-a", "cfg");
        let key2 = compute_cache_key(&[file], "cmd-b", "cfg");

        assert_ne!(key1, key2);
    }

    // ------------------------------------------------------------------
    // Scenario: Pass-cache hit short-circuits execution
    // ------------------------------------------------------------------

    #[test]
    fn pass_cache_hit_sets_status() {
        let (_tmp, cache) = make_cache();

        let checks = vec![ts_check("ts-lint", Scope::Files)];

        let tmp = TempDir::new().unwrap();
        let file_ts = tmp.path().join("foo.ts");
        fs::write(&file_ts, "content").unwrap();
        let files = drop_deleted(std::slice::from_ref(&file_ts));

        // Pre-populate the cache
        let key = compute_cache_key(&[file_ts], "eslint {files}", "hash1");
        let stored = CheckRunResult {
            check_id: "ts-lint".into(),
            profile: "quick".into(),
            status: Status::Passed,
            skip_reason: None,
            duration_ms: 42,
            files_checked: vec![PathBuf::from("foo.ts")],
            issues: vec![],
            raw_stdout: "".into(),
            raw_stderr: "".into(),
            cached: false,
        };
        cache.store(&key, &stored).unwrap();

        let ctx = PlanContext {
            profile: &checks,
            resolved_files: &files,
            no_cache: false,
            profile_cache: true,
            config_hash: "hash1",
            cache: &cache,
        };

        let plan = build_plan(&ctx);
        assert_eq!(plan.entries.len(), 1);
        match &plan.entries[0].cache_status {
            CacheStatus::Hit { result, .. } => {
                assert_eq!(result.status, Status::Passed);
            }
            other => panic!("expected Hit, got {:?}", other),
        }
    }

    // ------------------------------------------------------------------
    // Scenario: plan command does not spawn check processes
    // ------------------------------------------------------------------

    #[test]
    fn plan_does_not_execute_checks() {
        // Verifying that build_plan never calls any check commands.
        // This is true by construction — build_plan only does matching
        // and cache lookups.
        let (_tmp, cache) = make_cache();
        let checks = vec![Check {
            id: "explodes".into(),
            match_patterns: vec!["**/*.ts".into()],
            cmd: "this-command-would-fail-if-executed".into(),
            fix_cmd: None,
            scope: Scope::Files,
            output_format: None,
            tags: vec![],
            concurrency_group: None,
            working_dir: None,
            timeout_seconds: None,
        }];

        let tmp = TempDir::new().unwrap();
        let file_ts = tmp.path().join("foo.ts");
        fs::write(&file_ts, "x").unwrap();
        let files = drop_deleted(&[file_ts]);

        let ctx = PlanContext {
            profile: &checks,
            resolved_files: &files,
            no_cache: true,
            profile_cache: true,
            config_hash: "hash1",
            cache: &cache,
        };

        // If this called the command, it would fail (command doesn't exist).
        let plan = build_plan(&ctx);
        assert_eq!(plan.entries.len(), 1);
    }

    // ------------------------------------------------------------------
    // Scenario: plan --format json emits a stable schema
    // ------------------------------------------------------------------

    #[test]
    fn plan_json_output_is_valid() {
        let (_tmp, cache) = make_cache();
        let checks = vec![ts_check("ts-lint", Scope::Files)];

        let tmp = TempDir::new().unwrap();
        let file_ts = tmp.path().join("foo.ts");
        fs::write(&file_ts, "x").unwrap();
        let files = drop_deleted(&[file_ts]);

        let ctx = PlanContext {
            profile: &checks,
            resolved_files: &files,
            no_cache: true,
            profile_cache: true,
            config_hash: "hash1",
            cache: &cache,
        };

        let plan = build_plan(&ctx);
        let json = render_json(&plan);
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        let entries = parsed.get("entries").unwrap().as_array().unwrap();
        assert_eq!(entries.len(), 1);

        let entry = &entries[0];
        assert_eq!(entry.get("check_id").unwrap().as_str().unwrap(), "ts-lint");
        assert!(
            entry.get("cache_status").unwrap().get("kind").is_some(),
            "cache_status should be tagged"
        );
    }

    // ------------------------------------------------------------------
    // Deterministic ordering: sorted by check id
    // ------------------------------------------------------------------

    #[test]
    fn entries_sorted_by_check_id() {
        let (_tmp, cache) = make_cache();
        let checks = vec![
            Check {
                id: "charlie".into(),
                match_patterns: vec!["**/*.ts".into()],
                cmd: "cmd".into(),
                fix_cmd: None,
                scope: Scope::Files,
                output_format: None,
                tags: vec![],
                concurrency_group: None,
                working_dir: None,
                timeout_seconds: None,
            },
            Check {
                id: "alpha".into(),
                match_patterns: vec!["**/*.ts".into()],
                cmd: "cmd".into(),
                fix_cmd: None,
                scope: Scope::Files,
                output_format: None,
                tags: vec![],
                concurrency_group: None,
                working_dir: None,
                timeout_seconds: None,
            },
            Check {
                id: "bravo".into(),
                match_patterns: vec!["**/*.ts".into()],
                cmd: "cmd".into(),
                fix_cmd: None,
                scope: Scope::Files,
                output_format: None,
                tags: vec![],
                concurrency_group: None,
                working_dir: None,
                timeout_seconds: None,
            },
        ];

        let tmp = TempDir::new().unwrap();
        let file_ts = tmp.path().join("foo.ts");
        fs::write(&file_ts, "x").unwrap();
        let files = drop_deleted(&[file_ts]);

        let ctx = PlanContext {
            profile: &checks,
            resolved_files: &files,
            no_cache: true,
            profile_cache: true,
            config_hash: "hash1",
            cache: &cache,
        };

        let plan = build_plan(&ctx);
        let ids: Vec<&str> = plan.entries.iter().map(|e| e.check_id.as_str()).collect();
        assert_eq!(ids, vec!["alpha", "bravo", "charlie"]);
    }

    // ------------------------------------------------------------------
    // --no-cache sets Bypassed
    // ------------------------------------------------------------------

    #[test]
    fn no_cache_sets_bypassed() {
        let (_tmp, cache) = make_cache();
        let checks = vec![ts_check("ts-lint", Scope::Files)];

        let tmp = TempDir::new().unwrap();
        let file_ts = tmp.path().join("foo.ts");
        fs::write(&file_ts, "x").unwrap();
        let files = drop_deleted(&[file_ts]);

        let ctx = PlanContext {
            profile: &checks,
            resolved_files: &files,
            no_cache: true,
            profile_cache: true,
            config_hash: "hash1",
            cache: &cache,
        };

        let plan = build_plan(&ctx);
        assert!(
            matches!(plan.entries[0].cache_status, CacheStatus::Bypassed),
            "expected Bypassed"
        );
    }

    // ------------------------------------------------------------------
    // profile_cache=false sets Bypassed
    // ------------------------------------------------------------------

    #[test]
    fn profile_cache_false_sets_bypassed() {
        let (_tmp, cache) = make_cache();
        let checks = vec![ts_check("ts-lint", Scope::Files)];

        let tmp = TempDir::new().unwrap();
        let file_ts = tmp.path().join("foo.ts");
        fs::write(&file_ts, "x").unwrap();
        let files = drop_deleted(&[file_ts]);

        let ctx = PlanContext {
            profile: &checks,
            resolved_files: &files,
            no_cache: false,
            profile_cache: false,
            config_hash: "hash1",
            cache: &cache,
        };

        let plan = build_plan(&ctx);
        assert!(
            matches!(plan.entries[0].cache_status, CacheStatus::Bypassed),
            "expected Bypassed due to profile"
        );
    }

    // ------------------------------------------------------------------
    // Human renderer smoke test
    // ------------------------------------------------------------------

    #[test]
    fn render_human_smoke() {
        let (_tmp, cache) = make_cache();
        let checks = vec![ts_check("ts-lint", Scope::Files)];

        let tmp = TempDir::new().unwrap();
        let file_ts = tmp.path().join("foo.ts");
        fs::write(&file_ts, "x").unwrap();
        let files = drop_deleted(&[file_ts]);

        let ctx = PlanContext {
            profile: &checks,
            resolved_files: &files,
            no_cache: true,
            profile_cache: true,
            config_hash: "hash1",
            cache: &cache,
        };

        let plan = build_plan(&ctx);
        let text = render_human(&plan, &files, "quick");
        assert!(text.contains("Plan for profile 'quick'"));
        assert!(text.contains("ts-lint"));
    }

    // ------------------------------------------------------------------
    // Cache key is always computed even when bypassed
    // ------------------------------------------------------------------

    #[test]
    fn cache_key_always_present() {
        let (_tmp, cache) = make_cache();
        let checks = vec![ts_check("ts-lint", Scope::Files)];

        let tmp = TempDir::new().unwrap();
        let file_ts = tmp.path().join("foo.ts");
        fs::write(&file_ts, "x").unwrap();
        let files = drop_deleted(&[file_ts]);

        let ctx = PlanContext {
            profile: &checks,
            resolved_files: &files,
            no_cache: true,
            profile_cache: true,
            config_hash: "hash1",
            cache: &cache,
        };

        let plan = build_plan(&ctx);
        assert!(plan.entries[0].cache_key.is_some());
    }
}
