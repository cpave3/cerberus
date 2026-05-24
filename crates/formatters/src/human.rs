use std::fmt::Write;
use std::io::{self, IsTerminal};

use cerberus_core::{CheckRunResult, Issue, Severity, Status};
use owo_colors::OwoColorize;

/// Options for the human formatter.
#[derive(Debug, Clone, Default)]
pub struct HumanOptions {
    /// Force color on/off. If `None`, auto-detect via `is_terminal`.
    pub color: Option<bool>,
    /// Append `(cached)` to cached results.
    pub verbose: bool,
    /// Tail-truncate raw output to this many lines.
    pub max_raw_lines: usize,
}

fn use_color(opts: &HumanOptions) -> bool {
    match opts.color {
        Some(c) => c,
        None => io::stdout().is_terminal(),
    }
}

/// Render results as colored terminal output.
pub fn format_human(results: &[CheckRunResult], opts: HumanOptions) -> String {
    let color = use_color(&opts);
    let mut out = String::new();

    for result in results {
        render_result(result, &mut out, color, &opts);
    }

    out
}

fn render_result(result: &CheckRunResult, out: &mut String, color: bool, opts: &HumanOptions) {
    let check_label = if color {
        result.check_id.bold().to_string()
    } else {
        result.check_id.clone()
    };

    match result.status {
        Status::Passed => {
            if color {
                let _ = writeln!(out, "{} {}", "✓".green(), check_label.green());
            } else {
                let _ = writeln!(out, "✓ {}", check_label);
            }
        }
        Status::Failed | Status::Error | Status::TimedOut => {
            let symbol = if color {
                "✗".red().to_string()
            } else {
                "✗".into()
            };
            let suffix = if opts.verbose && result.cached {
                " (cached)"
            } else {
                ""
            };
            let _ = writeln!(out, "{} {}{}", symbol, check_label, suffix);
        }
        Status::Skipped => {
            let symbol = if color {
                "⊘".yellow().to_string()
            } else {
                "⊘".into()
            };
            let reason = result.skip_reason.as_deref().unwrap_or("skipped");
            let _ = writeln!(out, "{} {} — {}", symbol, check_label, reason);
        }
    }

    // Render issues
    for issue in &result.issues {
        render_issue(issue, out, color);
    }

    // Fallback raw rendering
    if result.issues.is_empty() && !result.raw_stdout.is_empty() {
        let raw = tail_truncate_lines(&result.raw_stdout, opts.max_raw_lines);
        let _ = writeln!(out, "{}", raw);
    }
    if result.issues.is_empty() && !result.raw_stderr.is_empty() {
        let raw = tail_truncate_lines(&result.raw_stderr, opts.max_raw_lines);
        let _ = writeln!(out, "{}", raw);
    }

    out.push('\n');
}

fn render_issue(issue: &Issue, out: &mut String, color: bool) {
    let loc = crate::format_location(issue);
    let sev = format!("{}", issue.severity);
    let rule = issue.rule.as_deref().unwrap_or("");

    let severity_str = if color {
        match issue.severity {
            Severity::Error => sev.red().bold().to_string(),
            Severity::Warning => sev.yellow().to_string(),
            Severity::Info => sev.cyan().to_string(),
        }
    } else {
        sev
    };

    let loc_str = if color { loc.bold().to_string() } else { loc };
    let rule_str = if color && !rule.is_empty() {
        rule.dimmed().to_string()
    } else {
        rule.into()
    };

    if rule_str.is_empty() {
        let _ = writeln!(out, "  {} {}", loc_str, severity_str);
    } else {
        let _ = writeln!(out, "  {} {} {}", loc_str, severity_str, rule_str);
    }
    let _ = writeln!(out, "    {}", issue.message);
}

fn tail_truncate_lines(text: &str, max_lines: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= max_lines {
        return text.into();
    }
    let skipped = lines.len() - max_lines;
    let mut out = format!("... {} lines truncated ...\n", skipped);
    for line in &lines[lines.len().saturating_sub(max_lines)..] {
        out.push_str(line);
        out.push('\n');
    }
    out
}
