#[cfg(test)]
// The inner `mod tests` name is part of the recorded insta snapshot paths
// (`cerberus_formatters__tests__tests__golden_*.snap`). Renaming breaks them.
#[allow(clippy::module_inception)]
mod tests {
    use std::collections::{HashMap, HashSet};
    use std::path::PathBuf;

    use cerberus_core::Status;

    use crate::agent::{format_agent, AgentOptions};
    use crate::fixtures::*;
    use crate::human::{format_human, HumanOptions};
    use crate::json::format_json;

    // ------------------------------------------------------------------
    // JSON formatter
    // ------------------------------------------------------------------

    #[test]
    fn json_formatter_is_valid_and_complete() {
        let results = single_lint_failure();
        let out = format_json(
            "standard",
            5000,
            &[PathBuf::from("src/auth/session.ts")],
            &results,
        )
        .unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(parsed["profile"], "standard");
        assert_eq!(parsed["duration_ms"], 5000);
        assert!(parsed["results"].as_array().unwrap().len() == 1);
        assert_eq!(
            parsed["cerberus_schema_version"],
            cerberus_core::CERBERUS_SCHEMA_VERSION
        );
    }

    #[test]
    fn json_includes_raw_stdout_and_stderr() {
        let results = raw_output_only();
        let out = format_json("standard", 1000, &[], &results).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&out).unwrap();
        let first = &parsed["results"][0];
        assert_eq!(
            first["raw_stdout"],
            "running 3 tests\ntest it_works ... ok\ntest it_fails ... FAILED\ntest another ... ok"
        );
        assert!(first["raw_stderr"].as_str().unwrap().contains("failures:"));
    }

    #[test]
    fn json_formatter_pure_on_inputs() {
        let results = all_pass();
        let a = format_json("quick", 1000, &[], &results).unwrap();
        let b = format_json("quick", 1000, &[], &results).unwrap();
        assert_eq!(a, b);
    }

    // ------------------------------------------------------------------
    // Human formatter
    // ------------------------------------------------------------------

    #[test]
    fn human_shows_skipped_with_reason() {
        let results = with_skipped();
        let out = format_human(
            &results,
            HumanOptions {
                color: Some(false),
                verbose: false,
                max_raw_lines: 40,
            },
        );
        assert!(out.contains("ts-typecheck"));
        assert!(out.contains("tool not found: tsc"));
    }

    #[test]
    fn human_formatter_pure_on_inputs() {
        let results = all_pass();
        let opts = HumanOptions {
            color: Some(false),
            verbose: false,
            max_raw_lines: 40,
        };
        let a = format_human(&results, opts.clone());
        let b = format_human(&results, opts.clone());
        assert_eq!(a, b);
    }

    // ------------------------------------------------------------------
    // Agent formatter — overall shape
    // ------------------------------------------------------------------

    #[test]
    fn agent_skipped_checks_omitted() {
        let results = with_skipped();
        let tags = default_check_tags();
        let touched = default_touched_files();
        let opts = AgentOptions::new(&touched, &tags);
        let out = format_agent(&results, opts);

        assert!(out.contains("ts-lint"));
        assert!(out.contains("ts-test-unit"));
        assert!(!out.contains("ts-typecheck"));
        assert!(!out.contains("Skipped"));
    }

    #[test]
    fn agent_all_pass_yields_acknowledgement() {
        let results = all_pass();
        let tags = default_check_tags();
        let touched = default_touched_files();
        let opts = AgentOptions::new(&touched, &tags);
        let out = format_agent(&results, opts);
        assert!(out.contains("All checks passing."));
    }

    #[test]
    fn agent_formatter_pure_on_inputs() {
        let results = single_lint_failure();
        let tags = default_check_tags();
        let touched = default_touched_files();
        let opts = AgentOptions::new(&touched, &tags);
        let a = format_agent(&results, opts.clone());
        let b = format_agent(&results, opts.clone());
        assert_eq!(a, b);
    }

    // ------------------------------------------------------------------
    // Agent formatter — issue budgeting
    // ------------------------------------------------------------------

    #[test]
    fn agent_per_check_budget_enforced() {
        let results = budget_stress_single_check();
        let tags = default_check_tags();
        let touched = default_touched_files();
        let opts = AgentOptions::new(&touched, &tags);
        let out = format_agent(&results, opts);
        assert!(out.contains("... and 7 more"));
    }

    #[test]
    fn agent_total_budget_enforced_across_checks() {
        let results = budget_stress_multi_check();
        let tags = default_check_tags();
        let touched = default_touched_files();
        let mut opts = AgentOptions::new(&touched, &tags);
        opts.max_issues_total = 32;
        let out = format_agent(&results, opts);
        // Total should stop at 32; each check gets up to 8.
        // With 4 checks x 12 issues, max per-check = 8, total = 32 means
        // first 4 checks each get 8 = 32 total. No "and N more" on the last
        // check because per-check budget is also 8. But let's verify the
        // later checks are not fully shown.
        assert!(out.contains("... and 4 more"));
    }

    // ------------------------------------------------------------------
    // Agent formatter — issue ranking
    // ------------------------------------------------------------------

    #[test]
    fn agent_errors_render_before_warnings() {
        let results = issue_ranking();
        let tags = default_check_tags();
        let touched = default_touched_files();
        let mut opts = AgentOptions::new(&touched, &tags);
        opts.max_issues_per_check = 2;
        let out = format_agent(&results, opts);

        let _lines: Vec<&str> = out.lines().collect();
        // The two shown issues should both be errors.
        assert!(out.contains("a error"));
        assert!(out.contains("b error"));
        assert!(!out.contains("a warning"));
        assert!(!out.contains("b warning"));
        assert!(out.contains("... and 2 more"));
    }

    #[test]
    fn agent_touched_files_come_first() {
        let results = issue_ranking();
        let tags = default_check_tags();
        // Only src/a.ts is touched.
        let mut touched = HashSet::new();
        touched.insert(PathBuf::from("src/a.ts"));
        let mut opts = AgentOptions::new(&touched, &tags);
        opts.max_issues_per_check = 2;
        let out = format_agent(&results, opts);

        // Both shown should be errors; among errors, a.ts (touched) comes before b.ts.
        let lines: Vec<&str> = out.lines().collect();
        let a_error_line = lines.iter().position(|l| l.contains("a error"));
        let b_error_line = lines.iter().position(|l| l.contains("b error"));
        assert!(
            a_error_line < b_error_line,
            "touched-file issue should appear first"
        );
    }

    // ------------------------------------------------------------------
    // Agent formatter — file:line:col format
    // ------------------------------------------------------------------

    #[test]
    fn agent_issue_with_full_coordinates() {
        let results = single_lint_failure();
        let tags = default_check_tags();
        let touched = default_touched_files();
        let opts = AgentOptions::new(&touched, &tags);
        let out = format_agent(&results, opts);
        assert!(out.contains("src/auth/session.ts:42:5  @typescript-eslint/no-unused-vars"));
    }

    #[test]
    fn agent_issue_without_column() {
        let results = issue_without_col();
        let tags = default_check_tags();
        let touched = default_touched_files();
        let opts = AgentOptions::new(&touched, &tags);
        let out = format_agent(&results, opts);
        assert!(out.contains("src/a.ts:42  no-such-rule"));
        assert!(!out.contains("src/a.ts:42:"));
    }

    // ------------------------------------------------------------------
    // Agent formatter — "not in touched files" annotation
    // ------------------------------------------------------------------

    #[test]
    fn agent_foreign_file_note_present() {
        let results = single_lint_failure();
        let tags = default_check_tags();
        let touched = default_touched_files();
        let opts = AgentOptions::new(&touched, &tags);
        let out = format_agent(&results, opts);
        assert!(out.contains("NOTE:"));
        assert!(out.contains("src/api.ts"));
        assert!(out.contains("not in this session's touched files"));
    }

    #[test]
    fn agent_no_note_when_all_in_touched() {
        let mut results = single_lint_failure();
        // Remove issues not in touched files (api.ts and login.ts).
        results[0].issues.retain(|i| {
            let p = i.file.as_os_str().to_string_lossy();
            !p.ends_with("api.ts") && !p.ends_with("login.ts")
        });
        let tags = default_check_tags();
        let touched = default_touched_files();
        let opts = AgentOptions::new(&touched, &tags);
        let out = format_agent(&results, opts);
        assert!(!out.contains("NOTE:"));
    }

    // ------------------------------------------------------------------
    // Agent formatter — computed Fix directive
    // ------------------------------------------------------------------

    #[test]
    fn agent_mixed_pass_fail_directive() {
        let results = mixed_lint_build_test();
        let mut tags = HashMap::new();
        tags.insert("ts-lint".into(), vec!["lint".into()]);
        tags.insert("ts-typecheck".into(), vec!["build".into()]);
        tags.insert("ts-test-unit".into(), vec!["test".into()]);
        let touched = default_touched_files();
        let opts = AgentOptions::new(&touched, &tags);
        let out = format_agent(&results, opts);
        assert!(out.contains("Fix the lint and build errors."));
        assert!(out.contains("Tests are passing."));
    }

    #[test]
    fn agent_all_categories_failing_no_passing_clause() {
        let mut results = mixed_lint_build_test();
        // Make tests fail too.
        results[2].status = Status::Failed;
        results[2].issues.push(cerberus_core::Issue {
            file: PathBuf::from("src/main.ts"),
            line: Some(1),
            col: Some(1),
            severity: cerberus_core::Severity::Error,
            message: "test failed".into(),
            rule: None,
            fixable: false,
        });
        let mut tags = HashMap::new();
        tags.insert("ts-lint".into(), vec!["lint".into()]);
        tags.insert("ts-typecheck".into(), vec!["build".into()]);
        tags.insert("ts-test-unit".into(), vec!["test".into()]);
        let touched = default_touched_files();
        let opts = AgentOptions::new(&touched, &tags);
        let out = format_agent(&results, opts);
        assert!(
            out.contains("Fix the lint, build, and test errors."),
            "expected well-known order but got:\n{}",
            out
        );
        assert!(
            !out.contains("passing"),
            "should not contain passing clause but got:\n{}",
            out
        );
    }

    // ------------------------------------------------------------------
    // Agent formatter — raw output truncation
    // ------------------------------------------------------------------

    #[test]
    fn agent_long_raw_output_head_truncated() {
        let mut results = raw_output_only();
        // Generate 50 lines of raw output.
        let long_lines: Vec<String> = (0..50).map(|i| format!("line {}", i)).collect();
        results[0].raw_stdout = long_lines.join("\n");
        let mut tags = HashMap::new();
        tags.insert("rust-test".into(), vec!["test".into()]);
        let touched = default_touched_files();
        let mut opts = AgentOptions::new(&touched, &tags);
        opts.max_raw_lines = 10;
        let out = format_agent(&results, opts);

        assert!(out.contains("line 0"));
        assert!(out.contains("line 9"));
        assert!(!out.contains("line 49"));
        assert!(out.contains("lines truncated"));
    }

    // ------------------------------------------------------------------
    // Agent formatter — cached rendering
    // ------------------------------------------------------------------

    #[test]
    fn agent_cached_no_suffix_by_default() {
        let mut results = single_lint_failure();
        results[0].cached = true;
        let tags = default_check_tags();
        let touched = default_touched_files();
        let opts = AgentOptions::new(&touched, &tags);
        let out = format_agent(&results, opts);
        assert!(!out.contains("(cached)"));
    }

    #[test]
    fn agent_cached_suffix_when_verbose() {
        let mut results = single_lint_failure();
        results[0].cached = true;
        let tags = default_check_tags();
        let touched = default_touched_files();
        let mut opts = AgentOptions::new(&touched, &tags);
        opts.verbose = true;
        let out = format_agent(&results, opts);
        assert!(out.contains("(cached)"));
    }

    // ------------------------------------------------------------------
    // Golden-file tests
    // ------------------------------------------------------------------

    #[test]
    fn golden_agent_all_pass() {
        let results = all_pass();
        let tags = default_check_tags();
        let touched = default_touched_files();
        let out = format_agent(&results, AgentOptions::new(&touched, &tags));
        insta::assert_snapshot!(out);
    }

    #[test]
    fn golden_agent_single_lint_failure() {
        let results = single_lint_failure();
        let tags = default_check_tags();
        let touched = default_touched_files();
        let out = format_agent(&results, AgentOptions::new(&touched, &tags));
        insta::assert_snapshot!(out);
    }

    #[test]
    fn golden_agent_mixed_lint_build_test() {
        let results = mixed_lint_build_test();
        let mut tags = HashMap::new();
        tags.insert("ts-lint".into(), vec!["lint".into()]);
        tags.insert("ts-typecheck".into(), vec!["build".into()]);
        tags.insert("ts-test-unit".into(), vec!["test".into()]);
        let touched = default_touched_files();
        let out = format_agent(&results, AgentOptions::new(&touched, &tags));
        insta::assert_snapshot!(out);
    }

    #[test]
    fn golden_json_all_pass() {
        let results = all_pass();
        let out = format_json("quick", 1000, &[], &results).unwrap();
        insta::assert_snapshot!(out);
    }

    #[test]
    fn golden_json_single_lint_failure() {
        let results = single_lint_failure();
        let out = format_json(
            "standard",
            5000,
            &[PathBuf::from("src/auth/session.ts")],
            &results,
        )
        .unwrap();
        insta::assert_snapshot!(out);
    }

    #[test]
    fn golden_json_mixed_lint_build_test() {
        let results = mixed_lint_build_test();
        let out = format_json(
            "standard",
            9300,
            &[PathBuf::from("src/main.ts"), PathBuf::from("src/types.ts")],
            &results,
        )
        .unwrap();
        insta::assert_snapshot!(out);
    }
}
