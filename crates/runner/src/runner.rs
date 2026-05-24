use std::collections::HashMap;
use std::time::Instant;

use cerberus_cache::Cache;
use cerberus_core::{Check, CheckRunResult, Plan, Status};
use cerberus_parsers::ParserRegistry;
use tokio_util::sync::CancellationToken;

use crate::process::{run_check, ConcurrencyGroups, RunOptions};

/// Execution mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionMode {
    Parallel,
    Serial,
}

/// Run every entry in a plan, producing a `Vec<CheckRunResult>`.
///
/// * `plan` — the resolved plan (entries may already be cached/skipped).
/// * `checks` — id → Check map for looking up command / timeout / etc.
/// * `registry` — parser registry.
/// * `cache` — cache handle for writes (lookups already happened at
///   plan time).
/// * `mode` — `Parallel` (default) or `Serial`.
/// * `fail_fast` — if `true`, cancel remaining checks on first `Failed`.
/// * `opts` — per-run options shared across checks (profile name,
///   file list, capture limits, repo root).
///
/// The function drives every check through `run_check`, writes to
/// cache when appropriate, and returns results in plan order.
pub async fn run_plan(
    plan: &Plan,
    checks: &HashMap<String, Check>,
    registry: &ParserRegistry,
    cache: &Cache,
    mode: ExecutionMode,
    fail_fast: bool,
    opts: &RunOptions,
) -> Vec<CheckRunResult> {
    let _start = Instant::now();
    let cancel = CancellationToken::new();
    let concurrency = ConcurrencyGroups::new();

    let mut results = Vec::with_capacity(plan.entries.len());

    for entry in &plan.entries {
        let check = match checks.get(&entry.check_id) {
            Some(c) => c.clone(),
            None => {
                let mut r = fake_result(&entry.check_id, opts);
                r.status = Status::Error;
                r.raw_stderr = format!("check '{}' not found in config", entry.check_id);
                results.push(r);
                continue;
            }
        };

        // Cached or pre-skipped entries are emitted immediately.
        if let cerberus_core::CacheStatus::Hit { result, .. } = &entry.cache_status {
            let mut cached = (**result).clone();
            cached.cached = true;
            results.push(cached);
            continue;
        }
        if entry.skip_reason.is_some() {
            let mut r = fake_result(&check.id, opts);
            r.status = Status::Skipped;
            r.skip_reason = entry.skip_reason.clone();
            results.push(r);
            continue;
        }

        // Spawn the check as a task.
        let task_cancel = cancel.clone();
        let task_opts = opts.clone();
        let task_concurrency = concurrency.clone();
        let task_registry = registry.clone();

        let handle = tokio::spawn(async move {
            let mut result = run_check(
                &check,
                &task_opts,
                &task_concurrency,
                &task_registry,
                Some(&task_cancel),
            )
            .await;

            if task_cancel.is_cancelled() && result.status != Status::TimedOut {
                result.status = Status::Skipped;
                if result.skip_reason.is_none() {
                    result.skip_reason = Some("cancelled by fail_fast".to_string());
                }
            }
            result
        });

        let result = match handle.await {
            Ok(r) => r,
            Err(_) => {
                let mut r = fake_result(&entry.check_id, opts);
                r.status = Status::Error;
                r.raw_stderr = "task panic".into();
                r
            }
        };

        // Cache write (per spec: only Passed / Failed are cached)
        if let Some(key) = &entry.cache_key {
            if !opts.no_cache && matches!(result.status, Status::Passed | Status::Failed) {
                let _ = cache.store(key, &result);
            }
        }

        // fail_fast: trigger cancel for remaining spawned / not-yet-spawned
        if fail_fast && result.status == Status::Failed {
            cancel.cancel();
        }

        results.push(result);

        // In serial mode, we already awaited; if we've broken due to
        // fail_fast, stop. (The cancel above will affect any already-
        // spawned parallel children; serial doesn't have others.)
        if mode == ExecutionMode::Serial
            && fail_fast
            && results.last().unwrap().status == Status::Failed
        {
            break;
        }
    }

    results
}

fn fake_result(check_id: &str, opts: &RunOptions) -> CheckRunResult {
    CheckRunResult {
        check_id: check_id.to_string(),
        profile: opts.profile.clone(),
        status: Status::Error,
        skip_reason: None,
        duration_ms: 0,
        files_checked: opts.files.clone(),
        issues: vec![],
        raw_stdout: String::new(),
        raw_stderr: String::new(),
        cached: false,
    }
}

// ------------------------------------------------------------------
// Tests
// ------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use cerberus_cache::CachePolicy;
    use cerberus_core::CacheStatus;
    use cerberus_core::PlanEntry;
    use std::collections::HashMap;
    use std::path::PathBuf;
    use tokio::time::{timeout, Duration};

    fn make_check(id: &str, cmd: &str) -> Check {
        Check {
            id: id.into(),
            match_patterns: vec!["**/*".into()],
            cmd: cmd.into(),
            fix_cmd: None,
            scope: cerberus_core::Scope::Files,
            output_format: None,
            tags: vec![],
            concurrency_group: None,
            working_dir: None,
            timeout_seconds: None,
        }
    }

    #[tokio::test]
    async fn serial_runs_checks_in_order() {
        timeout(Duration::from_secs(10), async {
            let tmp = tempfile::tempdir().unwrap();
            let cache = Cache::new(
                tmp.path().join("cache"),
                tmp.path().join("sessions"),
                "default",
                CachePolicy::Disabled,
                100,
            );
            let registry = ParserRegistry::new();

            let plan = Plan {
                entries: vec![
                    PlanEntry {
                        check_id: "a".into(),
                        files_in_scope: vec![],
                        concurrency_group: None,
                        cache_status: CacheStatus::Miss,
                        skip_reason: None,
                        cache_key: None,
                    },
                    PlanEntry {
                        check_id: "b".into(),
                        files_in_scope: vec![],
                        concurrency_group: None,
                        cache_status: CacheStatus::Miss,
                        skip_reason: None,
                        cache_key: None,
                    },
                ],
            };

            let mut checks = HashMap::new();
            checks.insert("a".into(), make_check("a", "bash -c 'exit 0'"));
            checks.insert("b".into(), make_check("b", "bash -c 'exit 0'"));

            let opts = RunOptions {
                profile: "test".into(),
                files: vec![],
                max_capture_bytes: 4096,
                profile_timeout: None,
                repo_root: PathBuf::from("."),
                no_cache: true,
            };

            let results = run_plan(
                &plan,
                &checks,
                &registry,
                &cache,
                ExecutionMode::Serial,
                false,
                &opts,
            )
            .await;
            assert_eq!(results.len(), 2);
            assert_eq!(results[0].check_id, "a");
            assert_eq!(results[1].check_id, "b");
            assert!(results.iter().all(|r| r.status == Status::Passed));
        })
        .await
        .unwrap();
    }

    macro_rules! with_timeout {
        ($sec:literal, $body:block) => {
            timeout(Duration::from_secs($sec), async move $body)
                .await
                .expect("test timed out — possible latent hang")
        };
    }

    #[tokio::test]
    async fn parallel_runs_independent_checks() {
        with_timeout!(10, {
            let tmp = tempfile::tempdir().unwrap();
            let cache = Cache::new(
                tmp.path().join("cache"),
                tmp.path().join("sessions"),
                "default",
                CachePolicy::Disabled,
                100,
            );
            let registry = ParserRegistry::new();

            let plan = Plan {
                entries: vec![
                    PlanEntry {
                        check_id: "a".into(),
                        files_in_scope: vec![],
                        concurrency_group: None,
                        cache_status: CacheStatus::Miss,
                        skip_reason: None,
                        cache_key: None,
                    },
                    PlanEntry {
                        check_id: "b".into(),
                        files_in_scope: vec![],
                        concurrency_group: None,
                        cache_status: CacheStatus::Miss,
                        skip_reason: None,
                        cache_key: None,
                    },
                ],
            };

            let mut checks = HashMap::new();
            checks.insert("a".into(), make_check("a", "bash -c 'exit 0'"));
            checks.insert("b".into(), make_check("b", "bash -c 'exit 0'"));

            let opts = RunOptions {
                profile: "test".into(),
                files: vec![],
                max_capture_bytes: 4096,
                profile_timeout: None,
                repo_root: PathBuf::from("."),
                no_cache: true,
            };

            let results = run_plan(
                &plan,
                &checks,
                &registry,
                &cache,
                ExecutionMode::Parallel,
                false,
                &opts,
            )
            .await;
            assert_eq!(results.len(), 2);
            assert!(results.iter().all(|r| r.status == Status::Passed));
        });
    }

    #[tokio::test]
    async fn fail_fast_cancels_remaining() {
        with_timeout!(10, {
            let tmp = tempfile::tempdir().unwrap();
            let cache = Cache::new(
                tmp.path().join("cache"),
                tmp.path().join("sessions"),
                "default",
                CachePolicy::Disabled,
                100,
            );
            let registry = ParserRegistry::new();

            let plan = Plan {
                entries: vec![
                    PlanEntry {
                        check_id: "a".into(),
                        files_in_scope: vec![],
                        concurrency_group: None,
                        cache_status: CacheStatus::Miss,
                        skip_reason: None,
                        cache_key: None,
                    },
                    PlanEntry {
                        check_id: "b".into(),
                        files_in_scope: vec![],
                        concurrency_group: None,
                        cache_status: CacheStatus::Miss,
                        skip_reason: None,
                        cache_key: None,
                    },
                ],
            };

            let mut checks = HashMap::new();
            checks.insert("a".into(), make_check("a", "bash -c 'exit 1'"));
            checks.insert("b".into(), make_check("b", "bash -c 'sleep 10'"));

            let opts = RunOptions {
                profile: "test".into(),
                files: vec![],
                max_capture_bytes: 4096,
                profile_timeout: None,
                repo_root: PathBuf::from("."),
                no_cache: true,
            };

            let results = run_plan(
                &plan,
                &checks,
                &registry,
                &cache,
                ExecutionMode::Parallel,
                true,
                &opts,
            )
            .await;
            assert_eq!(results.len(), 2);
            let failed = results.iter().find(|r| r.status == Status::Failed);
            let skipped = results.iter().find(|r| r.status == Status::Skipped);
            assert!(failed.is_some(), "expected one Failed");
            assert!(
                skipped.is_some() || results.iter().any(|r| r.status == Status::TimedOut),
                "expected remaining to be cancelled or timed out"
            );
        });
    }

    #[tokio::test]
    async fn missing_tool_127_is_skipped() {
        with_timeout!(10, {
            let tmp = tempfile::tempdir().unwrap();
            let cache = Cache::new(
                tmp.path().join("cache"),
                tmp.path().join("sessions"),
                "default",
                CachePolicy::Disabled,
                100,
            );
            let registry = ParserRegistry::new();

            let plan = Plan {
                entries: vec![PlanEntry {
                    check_id: "a".into(),
                    files_in_scope: vec![],
                    concurrency_group: None,
                    cache_status: CacheStatus::Miss,
                    skip_reason: None,
                    cache_key: None,
                }],
            };

            let mut checks = HashMap::new();
            checks.insert("a".into(), make_check("a", "bash -c 'exit 127'"));

            let opts = RunOptions {
                profile: "test".into(),
                files: vec![],
                max_capture_bytes: 4096,
                profile_timeout: None,
                repo_root: PathBuf::from("."),
                no_cache: true,
            };

            let results = run_plan(
                &plan,
                &checks,
                &registry,
                &cache,
                ExecutionMode::Serial,
                false,
                &opts,
            )
            .await;
            assert_eq!(results.len(), 1);
            assert_eq!(results[0].status, Status::Skipped);
            assert_eq!(
                results[0].skip_reason,
                Some("tool not found: bash".to_string())
            );
        });
    }

    #[tokio::test]
    async fn timeout_marks_timed_out() {
        with_timeout!(10, {
            let tmp = tempfile::tempdir().unwrap();
            let cache = Cache::new(
                tmp.path().join("cache"),
                tmp.path().join("sessions"),
                "default",
                CachePolicy::Disabled,
                100,
            );
            let registry = ParserRegistry::new();

            let plan = Plan {
                entries: vec![PlanEntry {
                    check_id: "a".into(),
                    files_in_scope: vec![],
                    concurrency_group: None,
                    cache_status: CacheStatus::Miss,
                    skip_reason: None,
                    cache_key: None,
                }],
            };

            let mut checks = HashMap::new();
            let mut c = make_check("a", "bash -c 'sleep 99'");
            c.timeout_seconds = Some(1);
            checks.insert("a".into(), c);

            let opts = RunOptions {
                profile: "test".into(),
                files: vec![],
                max_capture_bytes: 4096,
                profile_timeout: None,
                repo_root: PathBuf::from("."),
                no_cache: true,
            };

            let results = run_plan(
                &plan,
                &checks,
                &registry,
                &cache,
                ExecutionMode::Serial,
                false,
                &opts,
            )
            .await;
            assert_eq!(results.len(), 1);
            assert_eq!(results[0].status, Status::TimedOut);
            assert!(
                results[0].duration_ms >= 900 && results[0].duration_ms <= 2500,
                "duration_ms = {}",
                results[0].duration_ms
            );
        });
    }

    #[tokio::test]
    async fn concurrency_group_serializes() {
        with_timeout!(10, {
            let tmp = tempfile::tempdir().unwrap();
            let cache = Cache::new(
                tmp.path().join("cache"),
                tmp.path().join("sessions"),
                "default",
                CachePolicy::Disabled,
                100,
            );
            let registry = ParserRegistry::new();

            let plan = Plan {
                entries: vec![
                    PlanEntry {
                        check_id: "a".into(),
                        files_in_scope: vec![],
                        concurrency_group: Some("group1".into()),
                        cache_status: CacheStatus::Miss,
                        skip_reason: None,
                        cache_key: None,
                    },
                    PlanEntry {
                        check_id: "b".into(),
                        files_in_scope: vec![],
                        concurrency_group: Some("group1".into()),
                        cache_status: CacheStatus::Miss,
                        skip_reason: None,
                        cache_key: None,
                    },
                ],
            };

            let mut checks = HashMap::new();
            let mut a = make_check("a", "bash -c 'sleep 0.2'");
            a.concurrency_group = Some("group1".into());
            let mut b = make_check("b", "bash -c 'sleep 0.2'");
            b.concurrency_group = Some("group1".into());
            checks.insert("a".into(), a);
            checks.insert("b".into(), b);

            let opts = RunOptions {
                profile: "test".into(),
                files: vec![],
                max_capture_bytes: 4096,
                profile_timeout: None,
                repo_root: PathBuf::from("."),
                no_cache: true,
            };

            let t0 = Instant::now();
            let results = run_plan(
                &plan,
                &checks,
                &registry,
                &cache,
                ExecutionMode::Parallel,
                false,
                &opts,
            )
            .await;
            let elapsed = t0.elapsed();

            assert_eq!(results.len(), 2);
            assert!(results.iter().all(|r| r.status == Status::Passed));
            // With concurrency group "group1", the two 0.2s sleeps should
            // serialize to ~0.4s total.
            assert!(
                elapsed >= std::time::Duration::from_millis(350),
                "expected serialization: elapsed = {:?}",
                elapsed
            );
        });
    }

    #[tokio::test]
    async fn large_output_is_truncated() {
        with_timeout!(10, {
            let tmp = tempfile::tempdir().unwrap();
            let cache = Cache::new(
                tmp.path().join("cache"),
                tmp.path().join("sessions"),
                "default",
                CachePolicy::Disabled,
                100,
            );
            let registry = ParserRegistry::new();

            let plan = Plan {
                entries: vec![PlanEntry {
                    check_id: "a".into(),
                    files_in_scope: vec![],
                    concurrency_group: None,
                    cache_status: CacheStatus::Miss,
                    skip_reason: None,
                    cache_key: None,
                }],
            };

            let mut checks = HashMap::new();
            // 1000 lines of noise, each ~50 bytes = ~50KB; cap is 512 bytes
            checks.insert(
                "a".into(),
                make_check(
                    "a",
                    "bash -c 'for i in {1..1000}; do echo \"noise $i $(seq 1 20)\"; done; exit 0'",
                ),
            );

            let opts = RunOptions {
                profile: "test".into(),
                files: vec![],
                max_capture_bytes: 512,
                profile_timeout: None,
                repo_root: PathBuf::from("."),
                no_cache: true,
            };

            let results = run_plan(
                &plan,
                &checks,
                &registry,
                &cache,
                ExecutionMode::Serial,
                false,
                &opts,
            )
            .await;
            assert_eq!(results.len(), 1);
            assert_eq!(results[0].status, Status::Passed);
            assert!(
                results[0].raw_stdout.contains("truncated"),
                "stdout: {}",
                results[0].raw_stdout
            );
        });
    }

    #[tokio::test]
    async fn files_substitution_works() {
        with_timeout!(10, {
            let tmp = tempfile::tempdir().unwrap();
            let cache = Cache::new(
                tmp.path().join("cache"),
                tmp.path().join("sessions"),
                "default",
                CachePolicy::Disabled,
                100,
            );
            let registry = ParserRegistry::new();

            let plan = Plan {
                entries: vec![PlanEntry {
                    check_id: "a".into(),
                    files_in_scope: vec![],
                    concurrency_group: None,
                    cache_status: CacheStatus::Miss,
                    skip_reason: None,
                    cache_key: None,
                }],
            };

            let mut checks = HashMap::new();
            checks.insert("a".into(), make_check("a", "cat {files}"));

            let file_b = tmp.path().join("b with spaces.ts");
            std::fs::write(&file_b, "substitution-marker").unwrap();

            let opts = RunOptions {
                profile: "test".into(),
                files: vec![file_b],
                max_capture_bytes: 4096,
                profile_timeout: None,
                repo_root: PathBuf::from("."),
                no_cache: true,
            };

            let results = run_plan(
                &plan,
                &checks,
                &registry,
                &cache,
                ExecutionMode::Serial,
                false,
                &opts,
            )
            .await;
            assert_eq!(results.len(), 1);
            assert!(
                results[0].raw_stdout.contains("substitution-marker"),
                "stdout: {}",
                results[0].raw_stdout
            );
        });
    }
}
