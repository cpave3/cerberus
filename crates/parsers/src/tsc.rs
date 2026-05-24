use std::path::PathBuf;

use anyhow::Result;
use cerberus_core::{Issue, Severity};

use crate::traits::OutputParser;

pub struct TscParser;

/// Regex for a tsc diagnostic header:
///   <file>(<line>,<col>): error TS<code>: <message>
///
/// We compile it once lazily via `regex::Regex` … but the workspace deps
/// don't include `regex`. We could add it, or use manual parsing.
/// Let's add `regex` to the workspace deps or do manual parsing.
/// For simplicity and no new dependency, let me do manual parsing with
/// a simple approach. Actually, regex is useful. Let me check if it's
/// already in workspace deps.
///
/// Looking at Cargo.toml, it's not. I'll add it, or just write without.
/// Given the tiny scope, manual parse is fine and avoids a new dep.
impl OutputParser for TscParser {
    fn id(&self) -> &str {
        "tsc"
    }

    fn parse(&self, stdout: &str, _stderr: &str) -> Result<Vec<Issue>> {
        let mut issues = Vec::new();
        let lines: Vec<&str> = stdout.lines().collect();

        let mut i = 0;
        while i < lines.len() {
            let line = lines[i];
            // Try to match header
            if let Some((file, line_no, col, code, message)) = parse_tsc_header(line) {
                let mut full_message = message;
                // Gather continuation lines — subsequent indented lines belong
                // to this diagnostic.
                i += 1;
                while i < lines.len() {
                    let next = lines[i];
                    if next.starts_with("  ") || next.starts_with('\t') {
                        full_message.push(' ');
                        full_message.push_str(next.trim_start());
                        i += 1;
                    } else {
                        break;
                    }
                }

                issues.push(Issue {
                    file: PathBuf::from(file),
                    line: Some(line_no),
                    col: Some(col),
                    severity: Severity::Error,
                    message: full_message,
                    rule: Some(format!("TS{code}")),
                    fixable: false,
                });
                continue;
            }
            i += 1;
        }

        Ok(issues)
    }
}

/// Attempt to parse a tsc header line.
/// Returns `(file, line, col, ts_code, message)` on success.
fn parse_tsc_header(line: &str) -> Option<(&str, u32, u32, &str, String)> {
    // Expected: <file>(<line>,<col>): error TS<code>: <message>
    let line = line.trim_end();

    // Find the first '(' after the file path.
    let paren_start = line.find('(')?;
    let file = &line[..paren_start];
    if file.is_empty() {
        return None;
    }

    let after_paren = &line[paren_start + 1..];
    let paren_end = after_paren.find(')')?;
    let loc = &after_paren[..paren_end];

    let comma = loc.find(',')?;
    let line_no: u32 = loc[..comma].parse().ok()?;
    let col: u32 = loc[comma + 1..].parse().ok()?;

    let after_close = &after_paren[paren_end + 1..];
    // after_close should start with ": error TS"
    let after_close = after_close.strip_prefix(":")?;
    let after_close = after_close.trim_start();
    let after_close = after_close.strip_prefix("error")?;
    let after_close = after_close.trim_start();
    let after_close = after_close.strip_prefix("TS")?;

    let colon = after_close.find(':')?;
    let code = &after_close[..colon];
    let message = after_close[colon + 1..].trim_start().to_string();

    Some((file, line_no, col, code, message))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn parser() -> TscParser {
        TscParser
    }

    #[test]
    fn single_error_parsed() {
        let out =
            "src/api.ts(67,23): error TS2345: Argument of type 'X' is not assignable to 'Y'.\n";
        let issues = parser().parse(out, "").unwrap();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].file, PathBuf::from("src/api.ts"));
        assert_eq!(issues[0].line, Some(67));
        assert_eq!(issues[0].col, Some(23));
        assert_eq!(issues[0].severity, Severity::Error);
        assert_eq!(
            issues[0].message,
            "Argument of type 'X' is not assignable to 'Y'."
        );
        assert_eq!(issues[0].rule, Some("TS2345".into()));
    }

    #[test]
    fn multi_line_diagnostic_consolidated() {
        let out = concat!(
            "src/api.ts(10,5): error TS2322: Type 'string' is not assignable to type 'number'.\n",
            "  The expected type comes from property 'count' which is declared here on type 'Props'\n",
        );
        let issues = parser().parse(out, "").unwrap();
        assert_eq!(issues.len(), 1);
        assert_eq!(
            issues[0].message,
            "Type 'string' is not assignable to type 'number'. The expected type comes from property 'count' which is declared here on type 'Props'"
        );
    }

    #[test]
    fn no_issues_on_blank_stdout() {
        let issues = parser().parse("", "").unwrap();
        assert!(issues.is_empty());
    }
}
