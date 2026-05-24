use std::path::PathBuf;

use anyhow::Result;
use cerberus_core::{Issue, Severity};
use serde::Deserialize;

use crate::traits::OutputParser;

pub struct EslintJsonParser;

#[derive(Debug, Deserialize)]
#[allow(non_snake_case, dead_code)]
struct EslintFile {
    filePath: String,
    messages: Vec<EslintMessage>,
    #[serde(default)]
    suppressedMessages: Vec<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
#[allow(non_snake_case, dead_code)]
struct EslintMessage {
    #[serde(default)]
    ruleId: Option<String>,
    severity: u8,
    message: String,
    #[serde(default)]
    line: Option<u32>,
    #[serde(default)]
    column: Option<u32>,
    #[serde(default)]
    fix: Option<serde_json::Value>,
    #[serde(default)]
    suggestions: Vec<serde_json::Value>,
}

impl OutputParser for EslintJsonParser {
    fn id(&self) -> &str {
        "eslint-json"
    }

    fn parse(&self, stdout: &str, _stderr: &str) -> Result<Vec<Issue>> {
        let files: Vec<EslintFile> = serde_json::from_str(stdout)?;

        let mut issues = Vec::new();
        for file in files {
            let path = PathBuf::from(&file.filePath);
            for msg in file.messages {
                let severity = match msg.severity {
                    1 => Severity::Warning,
                    _ => Severity::Error,
                };

                issues.push(Issue {
                    file: path.clone(),
                    line: msg.line,
                    col: msg.column,
                    severity,
                    message: msg.message,
                    rule: msg.ruleId,
                    fixable: msg.fix.is_some(),
                });
            }
        }

        Ok(issues)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn parser() -> EslintJsonParser {
        EslintJsonParser
    }

    #[test]
    fn single_error() {
        let json = r#"[{"filePath":"a.ts","messages":[{"severity":2,"line":1,"column":1,"message":"x","ruleId":"r"}]}]"#;
        let issues = parser().parse(json, "").unwrap();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].file, PathBuf::from("a.ts"));
        assert_eq!(issues[0].line, Some(1));
        assert_eq!(issues[0].col, Some(1));
        assert_eq!(issues[0].severity, Severity::Error);
        assert_eq!(issues[0].message, "x");
        assert_eq!(issues[0].rule, Some("r".into()));
    }

    #[test]
    fn single_warning() {
        let json = r#"[{"filePath":"a.ts","messages":[{"severity":1,"line":1,"column":1,"message":"x","ruleId":"r"}]}]"#;
        let issues = parser().parse(json, "").unwrap();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].severity, Severity::Warning);
    }

    #[test]
    fn empty_array_produces_zero_issues() {
        let issues = parser().parse("[]", "").unwrap();
        assert!(issues.is_empty());
    }

    #[test]
    fn fixable_flag_set_when_fix_present() {
        let json = r#"[{"filePath":"a.ts","messages":[{"severity":2,"line":1,"column":1,"message":"x","ruleId":"r","fix":{"range":[0,1],"text":"y"}}]}]"#;
        let issues = parser().parse(json, "").unwrap();
        assert!(issues[0].fixable);
    }

    #[test]
    fn malformed_json_returns_error() {
        let result = parser().parse("not json", "");
        assert!(result.is_err());
    }
}
