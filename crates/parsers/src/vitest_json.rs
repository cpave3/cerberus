use std::path::PathBuf;

use anyhow::Result;
use cerberus_core::{Issue, Severity};
use serde::Deserialize;

use crate::traits::OutputParser;

pub struct VitestJsonParser;

#[derive(Debug, Deserialize)]
#[allow(non_snake_case)]
struct VitestReport {
    #[serde(default)]
    testResults: Vec<VitestTestResult>,
}

#[derive(Debug, Deserialize)]
#[allow(non_snake_case)]
struct VitestTestResult {
    name: String,
    #[serde(default)]
    assertionResults: Vec<VitestAssertion>,
}

#[derive(Debug, Deserialize)]
#[allow(non_snake_case)]
struct VitestAssertion {
    status: String,
    #[serde(default)]
    failureMessages: Vec<String>,
    #[serde(default)]
    location: Option<VitestLocation>,
}

#[derive(Debug, Deserialize)]
struct VitestLocation {
    #[serde(default)]
    line: Option<u32>,
    #[serde(default)]
    column: Option<u32>,
}

impl OutputParser for VitestJsonParser {
    fn id(&self) -> &str {
        "vitest-json"
    }

    fn parse(&self, stdout: &str, _stderr: &str) -> Result<Vec<Issue>> {
        let report: VitestReport = serde_json::from_str(stdout)?;

        let mut issues = Vec::new();
        for result in report.testResults {
            let path = PathBuf::from(&result.name);
            for assertion in result.assertionResults {
                if assertion.status == "failed" {
                    let message = assertion.failureMessages.join("; ");
                    let (line, col) = match assertion.location {
                        Some(loc) => (loc.line, loc.column),
                        None => (None, None),
                    };

                    issues.push(Issue {
                        file: path.clone(),
                        line,
                        col,
                        severity: Severity::Error,
                        message,
                        rule: None,
                        fixable: false,
                    });
                }
            }
        }

        Ok(issues)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn parser() -> VitestJsonParser {
        VitestJsonParser
    }

    #[test]
    fn failing_test_produces_error_issue() {
        let json = r#"{"testResults":[{"name":"src/foo.test.ts","assertionResults":[{"status":"failed","failureMessages":["expected 5 to be 4"],"location":{"line":12,"column":5}}]}]}"#;
        let issues = parser().parse(json, "").unwrap();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].file, PathBuf::from("src/foo.test.ts"));
        assert_eq!(issues[0].line, Some(12));
        assert_eq!(issues[0].col, Some(5));
        assert_eq!(issues[0].severity, Severity::Error);
        assert_eq!(issues[0].message, "expected 5 to be 4");
    }

    #[test]
    fn passing_tests_produce_zero_issues() {
        let json = r#"{"testResults":[{"name":"src/foo.test.ts","assertionResults":[{"status":"passed","failureMessages":[],"location":{"line":5,"column":3}}]}]}"#;
        let issues = parser().parse(json, "").unwrap();
        assert!(issues.is_empty());
    }

    #[test]
    fn multiple_failure_messages_joined() {
        let json = r#"{"testResults":[{"name":"src/foo.test.ts","assertionResults":[{"status":"failed","failureMessages":["first","second"],"location":null}]}]}"#;
        let issues = parser().parse(json, "").unwrap();
        assert_eq!(issues[0].message, "first; second");
    }

    #[test]
    fn malformed_json_returns_error() {
        let result = parser().parse("not json", "");
        assert!(result.is_err());
    }
}
