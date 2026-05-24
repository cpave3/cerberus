#[cfg(test)]
#[allow(clippy::module_inception)]
mod tests {
    use std::collections::{HashMap, HashSet};
    use std::path::PathBuf;
    use std::time::Duration;

    use cerberus_core::{AgentFormatSettings, Issue, RawSettings, Severity, Status};

    use crate::claude_code::{
        probe_stdin, resolve_session_id, run_claude_code_adapter, AdapterOutcome, StdinPayload,
    };
    use crate::{AdapterError, AgentAdapter};

    // ==================================================================
    // Helpers
    // ==================================================================

    fn make_session(tmp: &tempfile::TempDir, id: &str) -> cerberus_sessions::Session {
        cerberus_sessions::Session::new(tmp.path(), id)
    }

    fn default_settings() -> RawSettings {
        RawSettings {
            max_stop_iterations: 5,
            ..Default::default()
        }
    }

    fn single_lint_failure_result(check_id: &str) -> cerberus_core::CheckRunResult {
        cerberus_core::CheckRunResult {
            check_id: check_id.into(),
            profile: "quick".into(),
            status: Status::Failed,
            skip_reason: None,
            duration_ms: 1200,
            files_checked: vec![PathBuf::from("src/main.ts")],
            issues: vec![Issue {
                file: PathBuf::from("src/main.ts"),
                line: Some(1),
                col: Some(1),
                severity: Severity::Error,
                message: "lint error".into(),
                rule: Some("eslint/no-unused".into()),
                fixable: false,
            }],
            raw_stdout: "".into(),
            raw_stderr: "".into(),
            cached: false,
        }
    }

    fn passing_result(check_id: &str) -> cerberus_core::CheckRunResult {
        cerberus_core::CheckRunResult {
            check_id: check_id.into(),
            profile: "quick".into(),
            status: Status::Passed,
            skip_reason: None,
            duration_ms: 100,
            files_checked: vec![],
            issues: vec![],
            raw_stdout: "".into(),
            raw_stderr: "".into(),
            cached: false,
        }
    }

    // ==================================================================
    // Adapter dispatch table
    // ==================================================================

    #[test]
    fn known_adapter_claude_code() {
        assert_eq!(
            AgentAdapter::from_name("claude-code").unwrap(),
            AgentAdapter::ClaudeCode
        );
    }

    #[test]
    fn unknown_adapter_exit_code_2() {
        let err = AgentAdapter::from_name("codex").unwrap_err();
        assert_eq!(
            err,
            AdapterError::UnknownAgent {
                name: "codex".into(),
                available: "claude-code".into(),
            }
        );
        // The CLI maps this error to exit code 2.
        // For unit tests, we assert on the structured error variant.
        assert_eq!(
            format!("{err}"),
            "unknown agent adapter 'codex'; available: claude-code"
        );
    }

    // ==================================================================
    // Session ID resolution
    // ==================================================================

    #[test]
    fn resolve_session_id_flag_beats_env_and_stdin() {
        let stdin = StdinPayload {
            session_id: Some("stdin".into()),
            stop_hook_active: false,
        };
        assert_eq!(
            resolve_session_id(Some("flag"), Some("env"), Some(&stdin)),
            "flag"
        );
    }

    #[test]
    fn resolve_session_id_env_beats_stdin() {
        let stdin = StdinPayload {
            session_id: Some("stdin".into()),
            stop_hook_active: false,
        };
        assert_eq!(resolve_session_id(None, Some("env"), Some(&stdin)), "env");
    }

    #[test]
    fn resolve_session_id_stdin_used_when_nothing_else() {
        let stdin = StdinPayload {
            session_id: Some("abc123".into()),
            stop_hook_active: false,
        };
        assert_eq!(
            resolve_session_id(None, None::<&str>, Some(&stdin)),
            "abc123"
        );
    }

    #[test]
    fn resolve_session_id_falls_back_to_default() {
        assert_eq!(resolve_session_id(None, None::<&str>, None), "default");
    }

    // ==================================================================
    // Non-blocking stdin probe
    // ==================================================================

    #[tokio::test]
    async fn probe_stdin_reads_valid_json() {
        let mut buf: &[u8] = b"{\"session_id\":\"abc\",\"stop_hook_active\":true}";
        let payload = probe_stdin(&mut buf, 50).await;
        assert!(payload.is_some());
        let p = payload.unwrap();
        assert_eq!(p.session_id, Some("abc".into()));
        assert!(p.stop_hook_active);
    }

    #[tokio::test]
    async fn probe_stdin_reads_only_session_id() {
        let mut buf: &[u8] = b"{\"session_id\":\"xyz\"}";
        let payload = probe_stdin(&mut buf, 50).await;
        assert_eq!(payload.unwrap().session_id, Some("xyz".into()));
    }

    #[tokio::test]
    async fn probe_stdin_empty_returns_none() {
        let mut buf: &[u8] = b"";
        let payload = probe_stdin(&mut buf, 50).await;
        assert!(payload.is_none());
    }

    #[tokio::test]
    async fn probe_stdin_malformed_json_silently_dropped() {
        let mut buf: &[u8] = b"not valid json";
        let payload = probe_stdin(&mut buf, 50).await;
        assert!(payload.is_none());
    }

    #[tokio::test]
    async fn probe_stdin_missing_fields_returns_none() {
        let mut buf: &[u8] = b"{\"unexpected\":123}";
        let payload = probe_stdin(&mut buf, 50).await;
        // Fields optional; payload returned with defaults.
        assert!(payload.is_some());
        let p = payload.unwrap();
        assert_eq!(p.session_id, None);
        assert!(!p.stop_hook_active);
    }

    #[tokio::test]
    async fn probe_stdin_timeout_on_slow_reader() {
        // Use an empty reader that blocks indefinitely; should timeout after 1 ms.
        let mut buf = tokio_test::io::Builder::new()
            .wait(Duration::from_millis(100))
            .build();
        let payload = probe_stdin(&mut buf, 1).await;
        assert!(payload.is_none());
    }

    // ==================================================================
    // Pass behaviour — all passing run resets counter
    // ==================================================================

    #[test]
    fn all_pass_resets_counter_and_emits_no_decision() {
        let tmp = tempfile::TempDir::new().unwrap();
        let sess = make_session(&tmp, "s-pass");
        sess.start().unwrap();
        // Seed counter.
        sess.increment_stop_iterations().unwrap();
        sess.increment_stop_iterations().unwrap();
        assert_eq!(sess.read_stop_iterations().unwrap(), 2);

        let results = vec![passing_result("ts-lint"), passing_result("ts-typecheck")];
        let settings = default_settings();
        let mut stdout: Vec<u8> = Vec::new();
        let mut stderr: Vec<u8> = Vec::new();

        let outcome = run_claude_code_adapter(
            &results,
            &sess,
            &settings,
            &HashMap::new(),
            None,
            &mut stdout,
            &mut stderr,
        )
        .unwrap();

        assert_eq!(
            outcome,
            AdapterOutcome {
                exit_code: 0,
                decision_emitted: false,
            }
        );
        assert_eq!(sess.read_stop_iterations().unwrap(), 0);
        assert!(stdout.is_empty());
        assert!(stderr.is_empty());
    }

    // ==================================================================
    // Fail behaviour — block decision + counter increment
    // ==================================================================

    #[test]
    fn failure_emits_block_decision_and_increments_counter() {
        let tmp = tempfile::TempDir::new().unwrap();
        let sess = make_session(&tmp, "s-block");
        sess.start().unwrap();

        let results = vec![single_lint_failure_result("ts-lint")];
        let settings = default_settings();
        let mut stdout: Vec<u8> = Vec::new();
        let mut stderr: Vec<u8> = Vec::new();

        let outcome = run_claude_code_adapter(
            &results,
            &sess,
            &settings,
            &HashMap::new(),
            None,
            &mut stdout,
            &mut stderr,
        )
        .unwrap();

        assert_eq!(
            outcome,
            AdapterOutcome {
                exit_code: 0,
                decision_emitted: true,
            }
        );
        // Counter should have been incremented from 0 → 1.
        assert_eq!(sess.read_stop_iterations().unwrap(), 1);
        assert!(!stdout.is_empty());
        assert!(stderr.is_empty());

        let json_str = String::from_utf8(stdout.clone()).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json_str).unwrap();
        assert_eq!(parsed["decision"], "block");
        assert!(parsed["reason"].as_str().unwrap().contains("lint error"));
    }

    #[test]
    fn counter_increments_to_two_on_second_failure() {
        let tmp = tempfile::TempDir::new().unwrap();
        let sess = make_session(&tmp, "s-inc");
        sess.start().unwrap();
        // Pre-seed counter at 1.
        sess.increment_stop_iterations().unwrap();
        assert_eq!(sess.read_stop_iterations().unwrap(), 1);

        let results = vec![single_lint_failure_result("ts-lint")];
        let settings = default_settings();
        let mut stdout: Vec<u8> = Vec::new();
        let mut stderr: Vec<u8> = Vec::new();

        run_claude_code_adapter(
            &results,
            &sess,
            &settings,
            &HashMap::new(),
            None,
            &mut stdout,
            &mut stderr,
        )
        .unwrap();
        assert_eq!(sess.read_stop_iterations().unwrap(), 2);
    }

    // ==================================================================
    // Iteration backstop — counter >= max
    // ==================================================================

    #[test]
    fn counter_at_max_gives_up_with_no_decision() {
        let tmp = tempfile::TempDir::new().unwrap();
        let sess = make_session(&tmp, "s-giveup");
        sess.start().unwrap();
        // Seed counter at max (5).
        for _ in 0..5 {
            sess.increment_stop_iterations().unwrap();
        }
        assert_eq!(sess.read_stop_iterations().unwrap(), 5);

        let results = vec![single_lint_failure_result("ts-lint")];
        let settings = default_settings();
        let mut stdout: Vec<u8> = Vec::new();
        let mut stderr: Vec<u8> = Vec::new();

        let outcome = run_claude_code_adapter(
            &results,
            &sess,
            &settings,
            &HashMap::new(),
            None,
            &mut stdout,
            &mut stderr,
        )
        .unwrap();

        assert_eq!(
            outcome,
            AdapterOutcome {
                exit_code: 0,
                decision_emitted: false,
            }
        );
        assert!(stdout.is_empty());
        let stderr_str = String::from_utf8(stderr).unwrap();
        assert!(stderr_str.contains("gave up after 5 attempts"));
    }

    #[test]
    fn counter_above_max_gives_up_too() {
        let tmp = tempfile::TempDir::new().unwrap();
        let sess = make_session(&tmp, "s-above");
        sess.start().unwrap();
        for _ in 0..7 {
            sess.increment_stop_iterations().unwrap();
        }

        let results = vec![single_lint_failure_result("ts-lint")];
        let settings = default_settings();
        let mut stdout: Vec<u8> = Vec::new();
        let mut stderr: Vec<u8> = Vec::new();

        let outcome = run_claude_code_adapter(
            &results,
            &sess,
            &settings,
            &HashMap::new(),
            None,
            &mut stdout,
            &mut stderr,
        )
        .unwrap();

        assert_eq!(outcome.exit_code, 0);
        assert!(!outcome.decision_emitted);
    }

    // ==================================================================
    // Legacy backstop — stop_hook_active with untracked counter
    // ==================================================================

    #[test]
    fn stop_hook_active_untracked_counter_exits_cleanly() {
        let tmp = tempfile::TempDir::new().unwrap();
        let sess = make_session(&tmp, "s-backstop");
        sess.start().unwrap();
        // Counter is 0 after start (never incremented).

        let stdin = StdinPayload {
            session_id: None,
            stop_hook_active: true,
        };

        let results = vec![single_lint_failure_result("ts-lint")];
        let settings = default_settings();
        let mut stdout: Vec<u8> = Vec::new();
        let mut stderr: Vec<u8> = Vec::new();

        let outcome = run_claude_code_adapter(
            &results,
            &sess,
            &settings,
            &HashMap::new(),
            Some(&stdin),
            &mut stdout,
            &mut stderr,
        )
        .unwrap();

        assert_eq!(
            outcome,
            AdapterOutcome {
                exit_code: 0,
                decision_emitted: false,
            }
        );
        assert!(stdout.is_empty());
        assert!(stderr.is_empty());
    }

    #[test]
    fn stop_hook_active_tracked_counter_does_not_backstop() {
        let tmp = tempfile::TempDir::new().unwrap();
        let sess = make_session(&tmp, "s-no-backstop");
        sess.start().unwrap();
        // Pre-increment so counter > 0.
        sess.increment_stop_iterations().unwrap();

        let stdin = StdinPayload {
            session_id: None,
            stop_hook_active: true,
        };

        let results = vec![single_lint_failure_result("ts-lint")];
        let settings = default_settings();
        let mut stdout: Vec<u8> = Vec::new();
        let mut stderr: Vec<u8> = Vec::new();

        let outcome = run_claude_code_adapter(
            &results,
            &sess,
            &settings,
            &HashMap::new(),
            Some(&stdin),
            &mut stdout,
            &mut stderr,
        )
        .unwrap();

        // Counter was non-zero, so legacy backstop does not apply.
        // Normal failure path: increment and emit decision.
        assert!(outcome.decision_emitted);
        assert_eq!(sess.read_stop_iterations().unwrap(), 2);
    }

    // ==================================================================
    // Reason text source
    // ==================================================================

    #[test]
    fn block_reason_equals_agent_formatter_output() {
        let tmp = tempfile::TempDir::new().unwrap();
        let sess = make_session(&tmp, "s-reason");
        sess.start().unwrap();
        sess.track_file("src/main.ts").unwrap();

        let results = vec![single_lint_failure_result("ts-lint")];
        let settings = default_settings();
        let mut tags = HashMap::new();
        tags.insert("ts-lint".into(), vec!["lint".into()]);
        let mut stdout: Vec<u8> = Vec::new();
        let mut stderr: Vec<u8> = Vec::new();

        run_claude_code_adapter(
            &results,
            &sess,
            &settings,
            &tags,
            None,
            &mut stdout,
            &mut stderr,
        )
        .unwrap();

        let json_str = String::from_utf8(stdout.clone()).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(json_str.trim()).unwrap();
        let reason = parsed["reason"].as_str().unwrap();

        // Build the same text via the formatter directly.
        let touched_files = sess.read_touched_files().unwrap();
        let touched_set: HashSet<PathBuf> = touched_files.into_iter().collect();
        let opts = cerberus_formatters::AgentOptions::new(&touched_set, &tags);
        let direct = cerberus_formatters::format_agent(&results, opts);

        assert_eq!(reason, direct);
    }

    // ==================================================================
    // Agent-format tunables passed through
    // ==================================================================

    #[test]
    fn agent_format_settings_propagated() {
        let tmp = tempfile::TempDir::new().unwrap();
        let sess = make_session(&tmp, "s-tunables");
        sess.start().unwrap();

        let mut results = vec![single_lint_failure_result("ts-lint")];
        // Add many issues to trigger truncation.
        for i in 0..20 {
            results[0].issues.push(Issue {
                file: PathBuf::from("src/main.ts"),
                line: Some(i as u32 + 2),
                col: Some(1),
                severity: Severity::Error,
                message: format!("error {i}"),
                rule: None,
                fixable: false,
            });
        }

        let mut settings = default_settings();
        settings.agent_format = Some(AgentFormatSettings {
            max_issues_per_check: 2,
            max_issues_total: 4,
            max_raw_lines: 10,
        });

        let mut stdout: Vec<u8> = Vec::new();
        let mut stderr: Vec<u8> = Vec::new();
        run_claude_code_adapter(
            &results,
            &sess,
            &settings,
            &HashMap::new(),
            None,
            &mut stdout,
            &mut stderr,
        )
        .unwrap();

        let json_str = String::from_utf8(stdout).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(json_str.trim()).unwrap();
        let reason = parsed["reason"].as_str().unwrap();
        // With max_issues_per_check = 2, only 2 issues shown + "... and N more".
        assert!(reason.contains("... and"));
    }
}
