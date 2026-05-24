// cerberus-formatters — human, json, and agent output renderers

use std::fmt::Write;

use cerberus_core::{Issue, Severity};

pub mod agent;
pub mod human;
pub mod json;

#[cfg(test)]
mod fixtures;
#[cfg(test)]
mod tests;

pub use agent::{format_agent, AgentOptions};
pub use human::format_human;
pub use json::format_json;

/// Count severities in a slice of issues.
pub(crate) fn count_severities(issues: &[Issue]) -> (usize, usize, usize) {
    let mut errors = 0;
    let mut warnings = 0;
    let mut infos = 0;
    for issue in issues {
        match issue.severity {
            Severity::Error => errors += 1,
            Severity::Warning => warnings += 1,
            Severity::Info => infos += 1,
        }
    }
    (errors, warnings, infos)
}

/// Format an issue location as `file:line:col` with graceful omission.
pub(crate) fn format_location(issue: &Issue) -> String {
    let mut s = issue.file.display().to_string();
    if let Some(line) = issue.line {
        write!(&mut s, ":{}", line).unwrap();
        if let Some(col) = issue.col {
            write!(&mut s, ":{}", col).unwrap();
        }
    }
    s
}
