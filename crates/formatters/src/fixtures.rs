//! Shared test fixtures for formatters.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use cerberus_core::{CheckRunResult, Issue, Severity, Status};

/// All checks pass — no issues, no failures.
pub fn all_pass() -> Vec<CheckRunResult> {
    vec![
        CheckRunResult {
            check_id: "ts-lint".into(),
            profile: "quick".into(),
            status: Status::Passed,
            skip_reason: None,
            duration_ms: 1200,
            files_checked: vec![PathBuf::from("src/main.ts")],
            issues: vec![],
            raw_stdout: "".into(),
            raw_stderr: "".into(),
            cached: false,
        },
        CheckRunResult {
            check_id: "ts-typecheck".into(),
            profile: "quick".into(),
            status: Status::Passed,
            skip_reason: None,
            duration_ms: 3400,
            files_checked: vec![],
            issues: vec![],
            raw_stdout: "".into(),
            raw_stderr: "".into(),
            cached: false,
        },
    ]
}

/// Single lint failure with multiple issues (some on touched files, some not).
pub fn single_lint_failure() -> Vec<CheckRunResult> {
    vec![
        CheckRunResult {
            check_id: "ts-lint".into(),
            profile: "standard".into(),
            status: Status::Failed,
            skip_reason: None,
            duration_ms: 1500,
            files_checked: vec![
                PathBuf::from("src/auth/session.ts"),
                PathBuf::from("src/auth/login.ts"),
            ],
            issues: vec![
                Issue {
                    file: PathBuf::from("src/auth/session.ts"),
                    line: Some(42),
                    col: Some(5),
                    severity: Severity::Error,
                    message: "'token' is declared but never read.".into(),
                    rule: Some("@typescript-eslint/no-unused-vars".into()),
                    fixable: true,
                },
                Issue {
                    file: PathBuf::from("src/auth/session.ts"),
                    line: Some(58),
                    col: Some(12),
                    severity: Severity::Error,
                    message: "Avoid 'any' type.".into(),
                    rule: Some("@typescript-eslint/no-explicit-any".into()),
                    fixable: true,
                },
                Issue {
                    file: PathBuf::from("src/api.ts"),
                    line: Some(67),
                    col: Some(23),
                    severity: Severity::Error,
                    message: "Unexpected any. Specify a different type.".into(),
                    rule: Some("@typescript-eslint/no-explicit-any".into()),
                    fixable: true,
                },
                Issue {
                    file: PathBuf::from("src/auth/login.ts"),
                    line: Some(3),
                    col: None,
                    severity: Severity::Warning,
                    message: "Missing return type on function.".into(),
                    rule: Some("@typescript-eslint/explicit-function-return-type".into()),
                    fixable: false,
                },
            ],
            raw_stdout: "".into(),
            raw_stderr: "".into(),
            cached: false,
        },
    ]
}

/// Mixed lint + build + test — some pass, some fail.
pub fn mixed_lint_build_test() -> Vec<CheckRunResult> {
    vec![
        CheckRunResult {
            check_id: "ts-lint".into(),
            profile: "standard".into(),
            status: Status::Failed,
            skip_reason: None,
            duration_ms: 1200,
            files_checked: vec![PathBuf::from("src/main.ts")],
            issues: vec![Issue {
                file: PathBuf::from("src/main.ts"),
                line: Some(10),
                col: Some(1),
                severity: Severity::Error,
                message: "'x' is never reassigned. Use 'const' instead.".into(),
                rule: Some("prefer-const".into()),
                fixable: true,
            }],
            raw_stdout: "".into(),
            raw_stderr: "".into(),
            cached: false,
        },
        CheckRunResult {
            check_id: "ts-typecheck".into(),
            profile: "standard".into(),
            status: Status::Failed,
            skip_reason: None,
            duration_ms: 3100,
            files_checked: vec![],
            issues: vec![Issue {
                file: PathBuf::from("src/types.ts"),
                line: Some(22),
                col: Some(15),
                severity: Severity::Error,
                message: "Type 'string' is not assignable to type 'number'.".into(),
                rule: Some("TS2345".into()),
                fixable: false,
            }],
            raw_stdout: "".into(),
            raw_stderr: "".into(),
            cached: false,
        },
        CheckRunResult {
            check_id: "ts-test-unit".into(),
            profile: "standard".into(),
            status: Status::Passed,
            skip_reason: None,
            duration_ms: 5000,
            files_checked: vec![PathBuf::from("src/main.ts")],
            issues: vec![],
            raw_stdout: "Tests: 12 passed, 12 total".into(),
            raw_stderr: "".into(),
            cached: false,
        },
    ]
}

/// A check with raw output (no parsed issues).
pub fn raw_output_only() -> Vec<CheckRunResult> {
    vec![CheckRunResult {
        check_id: "rust-test".into(),
        profile: "standard".into(),
        status: Status::Failed,
        skip_reason: None,
        duration_ms: 800,
        files_checked: vec![],
        issues: vec![],
        raw_stdout: "running 3 tests\ntest it_works ... ok\ntest it_fails ... FAILED\ntest another ... ok".into(),
        raw_stderr: " failures:\n    it_fails\n        assertion failed\n        at src/lib.rs:42".into(),
        cached: false,
    }]
}

/// A skipped check.
pub fn with_skipped() -> Vec<CheckRunResult> {
    vec![
        CheckRunResult {
            check_id: "ts-lint".into(),
            profile: "quick".into(),
            status: Status::Passed,
            skip_reason: None,
            duration_ms: 1200,
            files_checked: vec![PathBuf::from("src/main.ts")],
            issues: vec![],
            raw_stdout: "".into(),
            raw_stderr: "".into(),
            cached: false,
        },
        CheckRunResult {
            check_id: "ts-typecheck".into(),
            profile: "quick".into(),
            status: Status::Skipped,
            skip_reason: Some("tool not found: tsc".into()),
            duration_ms: 0,
            files_checked: vec![],
            issues: vec![],
            raw_stdout: "".into(),
            raw_stderr: "".into(),
            cached: false,
        },
        CheckRunResult {
            check_id: "ts-test-unit".into(),
            profile: "quick".into(),
            status: Status::Failed,
            skip_reason: None,
            duration_ms: 3000,
            files_checked: vec![PathBuf::from("src/main.ts")],
            issues: vec![Issue {
                file: PathBuf::from("src/main.ts"),
                line: Some(20),
                col: Some(5),
                severity: Severity::Error,
                message: "expected true, got false".into(),
                rule: None,
                fixable: false,
            }],
            raw_stdout: "".into(),
            raw_stderr: "".into(),
            cached: false,
        },
    ]
}

/// Budget stress test: 15 issues in one check.
pub fn budget_stress_single_check() -> Vec<CheckRunResult> {
    let issues: Vec<Issue> = (0..15)
        .map(|i| Issue {
            file: PathBuf::from("src/main.ts"),
            line: Some(i as u32 + 1),
            col: Some(1),
            severity: if i < 10 {
                Severity::Error
            } else {
                Severity::Warning
            },
            message: format!("issue {}", i + 1),
            rule: None,
            fixable: false,
        })
        .collect();

    vec![CheckRunResult {
        check_id: "ts-lint".into(),
        profile: "standard".into(),
        status: Status::Failed,
        skip_reason: None,
        duration_ms: 1000,
        files_checked: vec![PathBuf::from("src/main.ts")],
        issues,
        raw_stdout: "".into(),
        raw_stderr: "".into(),
        cached: false,
    }]
}

/// Budget stress test: 4 checks with 12 issues each.
pub fn budget_stress_multi_check() -> Vec<CheckRunResult> {
    let mut results = Vec::new();
    for check_idx in 0..4 {
        let issues: Vec<Issue> = (0..12)
            .map(|i| Issue {
                file: PathBuf::from("src/main.ts"),
                line: Some(i as u32 + 1),
                col: Some(1),
                severity: if i % 2 == 0 {
                    Severity::Error
                } else {
                    Severity::Warning
                },
                message: format!("check {} issue {}", check_idx + 1, i + 1),
                rule: None,
                fixable: false,
            })
            .collect();

        results.push(CheckRunResult {
            check_id: format!("check-{}", check_idx + 1),
            profile: "standard".into(),
            status: Status::Failed,
            skip_reason: None,
            duration_ms: 100,
            files_checked: vec![PathBuf::from("src/main.ts")],
            issues,
            raw_stdout: "".into(),
            raw_stderr: "".into(),
            cached: false,
        });
    }
    results
}

/// Issue ranking test: mix of errors and warnings, some in touched files.
pub fn issue_ranking() -> Vec<CheckRunResult> {
    vec![CheckRunResult {
        check_id: "ts-lint".into(),
        profile: "standard".into(),
        status: Status::Failed,
        skip_reason: None,
        duration_ms: 1000,
        files_checked: vec![
            PathBuf::from("src/a.ts"),
            PathBuf::from("src/b.ts"),
        ],
        issues: vec![
            Issue {
                file: PathBuf::from("src/b.ts"),
                line: Some(1),
                col: Some(1),
                severity: Severity::Warning,
                message: "b warning".into(),
                rule: None,
                fixable: false,
            },
            Issue {
                file: PathBuf::from("src/a.ts"),
                line: Some(1),
                col: Some(1),
                severity: Severity::Error,
                message: "a error".into(),
                rule: None,
                fixable: false,
            },
            Issue {
                file: PathBuf::from("src/b.ts"),
                line: Some(2),
                col: Some(2),
                severity: Severity::Error,
                message: "b error".into(),
                rule: None,
                fixable: false,
            },
            Issue {
                file: PathBuf::from("src/a.ts"),
                line: Some(2),
                col: Some(2),
                severity: Severity::Warning,
                message: "a warning".into(),
                rule: None,
                fixable: false,
            },
        ],
        raw_stdout: "".into(),
        raw_stderr: "".into(),
        cached: false,
    }]
}

/// Issue without column.
pub fn issue_without_col() -> Vec<CheckRunResult> {
    vec![CheckRunResult {
        check_id: "ts-lint".into(),
        profile: "standard".into(),
        status: Status::Failed,
        skip_reason: None,
        duration_ms: 1000,
        files_checked: vec![PathBuf::from("src/a.ts")],
        issues: vec![Issue {
            file: PathBuf::from("src/a.ts"),
            line: Some(42),
            col: None,
            severity: Severity::Error,
            message: "something is wrong".into(),
            rule: Some("no-such-rule".into()),
            fixable: false,
        }],
        raw_stdout: "".into(),
        raw_stderr: "".into(),
        cached: false,
    }]
}

/// Build the default `check_tags` mapping for fixtures.
pub fn default_check_tags() -> HashMap<String, Vec<String>> {
    let mut map = HashMap::new();
    map.insert("ts-lint".into(), vec!["lint".into(), "typescript".into()]);
    map.insert("ts-typecheck".into(), vec!["build".into(), "typescript".into()]);
    map.insert("ts-test-unit".into(), vec!["test".into(), "typescript".into()]);
    map.insert("rust-test".into(), vec!["test".into(), "rust".into()]);
    map
}

/// Default touched-files set (just `src/a.ts` and `src/auth/session.ts`).
pub fn default_touched_files() -> HashSet<PathBuf> {
    let mut set = HashSet::new();
    set.insert(PathBuf::from("src/a.ts"));
    set.insert(PathBuf::from("src/auth/session.ts"));
    set
}
