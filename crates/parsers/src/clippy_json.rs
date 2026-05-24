use std::path::PathBuf;

use anyhow::Result;
use cerberus_core::{Issue, Severity};
use serde::Deserialize;

use crate::traits::OutputParser;

pub struct ClippyJsonParser;

#[derive(Debug, Deserialize)]
struct CargoMessage {
    reason: String,
    message: ClippyDiagnostic,
}

#[derive(Debug, Deserialize)]
struct ClippyDiagnostic {
    level: String,
    message: String,
    #[serde(default)]
    spans: Vec<Span>,
    code: Option<DiagnosticCode>,
}

#[derive(Debug, Deserialize)]
struct Span {
    file_name: String,
    line_start: u32,
    column_start: u32,
    is_primary: bool,
}

#[derive(Debug, Deserialize)]
struct DiagnosticCode {
    code: Option<String>,
}

impl OutputParser for ClippyJsonParser {
    fn id(&self) -> &str {
        "clippy-json"
    }

    fn parse(&self, stdout: &str, _stderr: &str) -> Result<Vec<Issue>> {
        let mut issues = Vec::new();

        for line in stdout.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let msg: CargoMessage = match serde_json::from_str(line) {
                Ok(m) => m,
                Err(_) => continue,
            };

            if msg.reason != "compiler-message" {
                continue;
            }

            let diag = msg.message;
            let severity = match diag.level.as_str() {
                "error" => Severity::Error,
                "warning" => Severity::Warning,
                _ => continue,
            };

            // Find the first primary span for file/line/col.
            let span = diag.spans.iter().find(|s| s.is_primary);
            let (file, line_no, col) = match span {
                Some(s) => (
                    PathBuf::from(&s.file_name),
                    Some(s.line_start),
                    Some(s.column_start),
                ),
                None => (PathBuf::new(), None, None),
            };

            let rule = diag.code.as_ref().and_then(|c| c.code.clone());

            issues.push(Issue {
                file,
                line: line_no,
                col,
                severity,
                message: diag.message,
                rule,
                fixable: false,
            });
        }

        Ok(issues)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn parser() -> ClippyJsonParser {
        ClippyJsonParser
    }

    #[test]
    fn warning_produces_warning_issue() {
        let json = r#"{"reason":"compiler-message","message":{"level":"warning","spans":[{"file_name":"src/lib.rs","line_start":3,"column_start":5,"is_primary":true}],"message":"unused variable: 'x'","code":{"code":"clippy::unused_variables"}}}"#;
        let issues = parser().parse(json, "").unwrap();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].file, PathBuf::from("src/lib.rs"));
        assert_eq!(issues[0].line, Some(3));
        assert_eq!(issues[0].col, Some(5));
        assert_eq!(issues[0].severity, Severity::Warning);
        assert_eq!(issues[0].rule, Some("clippy::unused_variables".into()));
    }

    #[test]
    fn error_produces_error_issue() {
        let json = r#"{"reason":"compiler-message","message":{"level":"error","spans":[{"file_name":"src/lib.rs","line_start":1,"column_start":1,"is_primary":true}],"message":"cannot find value","code":{"code":"E0425"}}}"#;
        let issues = parser().parse(json, "").unwrap();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].severity, Severity::Error);
        assert_eq!(issues[0].rule, Some("E0425".into()));
    }

    #[test]
    fn non_compiler_message_skipped() {
        let json = r#"{"reason":"compiler-artifact","package_id":"foo 0.1.0","target":{"kind":["lib"],"name":"foo","src_path":"/foo.rs"}}"#;
        let issues = parser().parse(json, "").unwrap();
        assert!(issues.is_empty());
    }

    #[test]
    fn multiline_input() {
        let json = concat!(
            "{\"reason\":\"compiler-message\",\"message\":{\"level\":\"warning\",\"spans\":[{\"file_name\":\"src/lib.rs\",\"line_start\":3,\"column_start\":5,\"is_primary\":true}],\"message\":\"unused variable: 'x'\",\"code\":{\"code\":\"clippy::unused_variables\"}}}\n",
            "{\"reason\":\"compiler-artifact\",\"package_id\":\"foo 0.1.0\"}\n",
        );
        let issues = parser().parse(json, "").unwrap();
        assert_eq!(issues.len(), 1);
    }

    #[test]
    fn malformed_line_skipped() {
        let json = "not-json\n";
        let issues = parser().parse(json, "").unwrap();
        assert!(issues.is_empty());
    }

    #[test]
    fn empty_input_produces_zero_issues() {
        let issues = parser().parse("", "").unwrap();
        assert!(issues.is_empty());
    }
}
