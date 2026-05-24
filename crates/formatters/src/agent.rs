use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::path::PathBuf;

use cerberus_core::{CheckRunResult, Issue, Severity, Status};

const DEFAULT_MAX_ISSUES_PER_CHECK: usize = 8;
const DEFAULT_MAX_ISSUES_TOTAL: usize = 32;
const DEFAULT_MAX_RAW_LINES: usize = 40;

/// Options for the agent formatter.
#[derive(Debug, Clone)]
pub struct AgentOptions<'a> {
    /// Max parsed issues rendered per check.
    pub max_issues_per_check: usize,
    /// Max parsed issues rendered across all checks.
    pub max_issues_total: usize,
    /// For checks without parsed issues, head-truncate raw output to this many lines.
    pub max_raw_lines: usize,
    /// Files in this session's touched-files log. Issues targeting these are ranked higher.
    pub touched_files: &'a HashSet<PathBuf>,
    /// Mapping from check_id → tags. Used to compute the Fix directive (lint/build/test).
    pub check_tags: &'a HashMap<String, Vec<String>>,
    /// Include `(cached)` suffix when true.
    pub verbose: bool,
}

impl<'a> AgentOptions<'a> {
    /// Create new options with sensible defaults.
    pub fn new(
        touched_files: &'a HashSet<PathBuf>,
        check_tags: &'a HashMap<String, Vec<String>>,
    ) -> Self {
        Self {
            max_issues_per_check: DEFAULT_MAX_ISSUES_PER_CHECK,
            max_issues_total: DEFAULT_MAX_ISSUES_TOTAL,
            max_raw_lines: DEFAULT_MAX_RAW_LINES,
            touched_files,
            check_tags,
            verbose: false,
        }
    }
}

/// Render results as LLM-readable failure text.
pub fn format_agent(results: &[CheckRunResult], opts: AgentOptions) -> String {
    let mut out = String::new();

    let mut total_issues_used: usize = 0;
    let mut any_failed = false;

    for result in results {
        // Skipped checks are omitted entirely.
        if result.status == Status::Skipped {
            continue;
        }

        // Passing checks get a one-line summary.
        let has_issues = !result.issues.is_empty();
        let _is_fail_like = matches!(
            result.status,
            Status::Failed | Status::Error | Status::TimedOut
        );

        if result.status == Status::Passed && !has_issues {
            let _ = writeln!(out, "✅ {} (passed)", result.check_id);
            continue;
        }

        // Failed / error / timed-out, or passed with issues (shouldn't happen but be safe)
        any_failed = true;

        let (errors, warnings, _infos) = crate::count_severities(&result.issues);
        let summary = if !has_issues {
            format!("❌ {}", result.check_id)
        } else if warnings == 0 {
            format!(
                "❌ {} ({} error{})",
                result.check_id,
                errors,
                if errors == 1 { "" } else { "s" }
            )
        } else if errors == 0 {
            format!(
                "❌ {} ({} warning{})",
                result.check_id,
                warnings,
                if warnings == 1 { "" } else { "s" }
            )
        } else {
            format!(
                "❌ {} ({} error{}, {} warning{})",
                result.check_id,
                errors,
                if errors == 1 { "" } else { "s" },
                warnings,
                if warnings == 1 { "" } else { "s" }
            )
        };

        let cached_suffix = if opts.verbose && result.cached {
            " (cached)"
        } else {
            ""
        };

        let _ = writeln!(out, "{}{}", summary, cached_suffix);

        if has_issues {
            // Rank and budget issues.
            let mut issue_vec: Vec<&Issue> = result.issues.iter().collect();
            rank_issues(&mut issue_vec, opts.touched_files);

            let budget = opts
                .max_issues_per_check
                .min(opts.max_issues_total.saturating_sub(total_issues_used));

            let to_show = issue_vec.len().min(budget);
            for issue in &issue_vec[..to_show] {
                render_agent_issue(issue, &mut out);
            }

            total_issues_used += to_show;

            let per_check_remaining = issue_vec.len().saturating_sub(to_show);
            if per_check_remaining > 0 {
                let _ = writeln!(out, "  ... and {} more", per_check_remaining);
            }

            // "Not in touched files" NOTE.
            let foreign_files: Vec<&PathBuf> = issue_vec[..to_show]
                .iter()
                .filter_map(|i| {
                    let f = &i.file;
                    if f.as_os_str().is_empty() || f.as_os_str() == "." {
                        return None;
                    }
                    if !opts.touched_files.contains(f) {
                        Some(f)
                    } else {
                        None
                    }
                })
                .collect();

            if !foreign_files.is_empty() {
                let file_names: Vec<String> = foreign_files
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect();
                let unique: HashSet<String> = file_names.into_iter().collect();
                let mut unique_vec: Vec<String> = unique.into_iter().collect();
                unique_vec.sort();
                let files_str = unique_vec.join(", ");
                let _ = writeln!(out);
                let _ = writeln!(
                    out,
                    "  NOTE: {} not in this session's touched files. This may be a pre-existing error or a concurrent agent's work. Fix if able; otherwise report back to the user.",
                    files_str
                );
            }
        } else {
            // No parsed issues — render raw output head-truncated.
            let combined = format!("{}\n{}", result.raw_stdout, result.raw_stderr);
            let _ = writeln!(
                out,
                "{}",
                head_truncate_lines(&combined, opts.max_raw_lines)
            );
        }

        out.push('\n');
    }

    if !any_failed {
        let _ = writeln!(out, "All checks passing.");
        return out;
    }

    // Computed Fix directive.
    let directive = compute_fix_directive(results, opts.check_tags);
    if !directive.is_empty() {
        let _ = writeln!(out, "{}", directive);
    }

    out
}

fn render_agent_issue(issue: &Issue, out: &mut String) {
    let loc = crate::format_location(issue);
    if let Some(rule) = &issue.rule {
        let _ = writeln!(out, "  {}  {}", loc, rule);
    } else {
        let _ = writeln!(out, "  {}", loc);
    }
    let _ = writeln!(out, "    {}", issue.message);
}

/// Rank issues by (1) severity desc, (2) touched-files first, (3) source order.
fn rank_issues(issues: &mut Vec<&Issue>, touched: &HashSet<PathBuf>) {
    issues.sort_by(|a, b| {
        let sev_a = severity_rank(a.severity);
        let sev_b = severity_rank(b.severity);
        if sev_a != sev_b {
            return sev_a.cmp(&sev_b).reverse();
        }
        let in_touched_a = is_in_touched(a, touched);
        let in_touched_b = is_in_touched(b, touched);
        if in_touched_a != in_touched_b {
            return in_touched_a.cmp(&in_touched_b).reverse();
        }
        // Preserve source order (stable sorting guarantees this when equal).
        std::cmp::Ordering::Equal
    });
}

fn severity_rank(s: Severity) -> u8 {
    match s {
        Severity::Error => 3,
        Severity::Warning => 2,
        Severity::Info => 1,
    }
}

fn is_in_touched(issue: &Issue, touched: &HashSet<PathBuf>) -> bool {
    if issue.file.as_os_str().is_empty() || issue.file.as_os_str() == "." {
        return false;
    }
    touched.contains(&issue.file)
}

fn head_truncate_lines(text: &str, max_lines: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= max_lines {
        return text.into();
    }
    let shown = &lines[..max_lines];
    let skipped = lines.len() - max_lines;
    let mut out = String::new();
    for line in shown {
        out.push_str(line);
        out.push('\n');
    }
    let _ = write!(out, "... {} lines truncated ...", skipped);
    out
}

/// Lower-case display name used in the failing clause.
fn category_display_fail(cat: &str) -> &str {
    match cat {
        "lint" => "lint",
        "build" => "build",
        "test" => "test",
        _ => cat,
    }
}

/// Title-case display name used in the passing clause.
fn category_display_pass(cat: &str) -> &str {
    match cat {
        "lint" => "Lint",
        "build" => "Build",
        "test" => "Tests",
        _ => cat,
    }
}

/// Compute trailing Fix directive from result tags.
fn compute_fix_directive(
    results: &[CheckRunResult],
    check_tags: &HashMap<String, Vec<String>>,
) -> String {
    let well_known = ["lint", "build", "test"];

    let mut failing_categories: HashSet<&str> = HashSet::new();
    let mut passing_categories: HashSet<&str> = HashSet::new();

    for result in results {
        let tags = check_tags
            .get(&result.check_id)
            .map(|v| v.as_slice())
            .unwrap_or(&[]);
        let result_categories: Vec<&str> = tags
            .iter()
            .filter(|t| well_known.contains(&t.as_str()))
            .map(|t| t.as_str())
            .collect();

        let has_fail = matches!(
            result.status,
            Status::Failed | Status::Error | Status::TimedOut
        ) || !result.issues.is_empty();

        if has_fail {
            for &cat in &result_categories {
                failing_categories.insert(cat);
            }
        } else if result.status == Status::Passed && result.issues.is_empty() {
            for &cat in &result_categories {
                passing_categories.insert(cat);
            }
        }
    }

    // Only consider categories that actually appear in any check.
    let mut all_categories: Vec<&str> = Vec::new();
    for &cat in &well_known {
        let any_check_has = results.iter().any(|r| {
            check_tags
                .get(&r.check_id)
                .map(|tags| tags.iter().any(|t| t == cat))
                .unwrap_or(false)
        });
        if any_check_has {
            all_categories.push(cat);
        }
    }

    if all_categories.is_empty() || failing_categories.is_empty() {
        return String::new();
    }

    // Preserve well-known order (lint, build, test) for determinism and readability.
    let fail_names: Vec<String> = well_known
        .iter()
        .filter(|&&c| failing_categories.contains(c))
        .map(|c| category_display_fail(c).to_string())
        .collect();

    let pass_names: Vec<String> = well_known
        .iter()
        .filter(|&&c| passing_categories.contains(c))
        .map(|c| category_display_pass(c).to_string())
        .collect();

    if failing_categories.len() == all_categories.len() {
        return format!("Fix the {} errors.", oxford_join(&fail_names));
    }

    // Verb logic uses the canonical category name because that's what we branched on.
    let pass_canonical: Vec<&str> = well_known
        .iter()
        .copied()
        .filter(|&c| passing_categories.contains(c))
        .collect();

    let pass_verb = if pass_canonical.len() == 1 && pass_canonical[0] == "test" {
        "are"
    } else if pass_canonical.len() == 1 {
        "is"
    } else {
        "are"
    };

    format!(
        "Fix the {} errors. {} {} passing.",
        oxford_join(&fail_names),
        oxford_join(&pass_names),
        pass_verb
    )
}

fn oxford_join(items: &[String]) -> String {
    if items.is_empty() {
        return String::new();
    }
    if items.len() == 1 {
        return items[0].clone();
    }
    if items.len() == 2 {
        return format!("{} and {}", items[0], items[1]);
    }
    let mut s = String::new();
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            s.push_str(", ");
        }
        if i == items.len() - 1 {
            s.push_str("and ");
        }
        s.push_str(item);
    }
    s
}
