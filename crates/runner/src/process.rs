use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cerberus_core::{Check, Issue, Severity, Status};
use cerberus_core::CheckRunResult;
use cerberus_parsers::ParserRegistry;
use tokio::process::Command;
use tokio::sync::Mutex;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

use crate::capture::capture_stream;
use crate::substitution;

/// A per-run handle that owns concurrency-group mutexes lazily.
#[derive(Debug, Clone)]
pub struct ConcurrencyGroups {
    groups: Arc<std::sync::Mutex<HashMap<String, Arc<Mutex<()>>>>>,
}

impl Default for ConcurrencyGroups {
    fn default() -> Self {
        Self::new()
    }
}

impl ConcurrencyGroups {
    pub fn new() -> Self {
        Self {
            groups: Arc::new(std::sync::Mutex::new(HashMap::new())),
        }
    }

    /// Get (or create) the `Arc<Mutex<()>>` for a group.
    pub fn get(&self, name: &str) -> Arc<Mutex<()>> {
        let mut map = self.groups.lock().unwrap();
        map.entry(name.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }
}

/// Per-check execution options.
#[derive(Debug, Clone)]
pub struct RunOptions {
    pub profile: String,
    pub files: Vec<PathBuf>,
    pub max_capture_bytes: usize,
    pub profile_timeout: Option<Duration>,
    pub repo_root: PathBuf,
    pub no_cache: bool,
}

impl Default for RunOptions {
    fn default() -> Self {
        Self {
            profile: "default".into(),
            files: vec![],
            max_capture_bytes: 4 * 1024 * 1024,
            profile_timeout: None,
            repo_root: PathBuf::from("."),
            no_cache: false,
        }
    }
}

/// Run a single check and return its result.
///
/// * `check` — the check to execute.
/// * `opts` — run options (profile name, file list, capture limits, etc.).
/// * `concurrency` — concurrency-group manager.
/// * `registry` — parser registry for structured output.
/// * `cancel` — optional cancellation token.
///
/// On Unix, spawns the child in its own process group via `pre_exec`
/// calling `setpgid(0, 0)`, so that timeout-based kill targets the
/// whole tree.
pub async fn run_check(
    check: &Check,
    opts: &RunOptions,
    concurrency: &ConcurrencyGroups,
    registry: &ParserRegistry,
    cancel: Option<&CancellationToken>,
) -> CheckRunResult {
    let start = Instant::now();

    // -- cancellation before we even start --------------------------------
    if let Some(c) = cancel {
        if c.is_cancelled() {
            return skipped_result(check, opts, start.elapsed(), "cancelled");
        }
    }

    // -- concurrency group -------------------------------------------------
    // We acquire the group lock for the entire body so that two checks
    // in the same group never overlap.
    if let Some(ref group_name) = check.concurrency_group {
        let mutex = concurrency.get(group_name);
        let _guard = mutex.lock().await;
        run_check_body(check, opts, registry, cancel, start).await
    } else {
        run_check_body(check, opts, registry, cancel, start).await
    }
}

async fn run_check_body(
    check: &Check,
    opts: &RunOptions,
    registry: &ParserRegistry,
    cancel: Option<&CancellationToken>,
    start: Instant,
) -> CheckRunResult {
    // -- cancellation check after acquiring lock --------------------------
    if let Some(c) = cancel {
        if c.is_cancelled() {
            return skipped_result(check, opts, start.elapsed(), "cancelled");
        }
    }

    // -- substitute {files} / {files_file} --------------------------------
    let (cmd_str, _tmp) = match substitution::apply(&check.cmd, &opts.files) {
        Ok(v) => v,
        Err(e) => {
            return error_result(check, opts, start.elapsed(), &e.to_string());
        }
    };

    // -- working directory -------------------------------------------------
    let cwd = check
        .working_dir
        .as_ref()
        .map(|wd| opts.repo_root.join(wd))
        .unwrap_or_else(|| opts.repo_root.clone());

    // -- build command (simple shell split) --------------------------------
    let (program, args) = match parse_cmd(&cmd_str) {
        Some(v) => v,
        None => {
            return error_result(check, opts, start.elapsed(), "empty command");
        }
    };

    let mut cmd = Command::new(&program);
    cmd.args(&args)
        .current_dir(&cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    #[cfg(unix)]
    unsafe {
        cmd.pre_exec(|| {
            libc::setpgid(0, 0);
            Ok(())
        });
    }

    // -- spawn -------------------------------------------------------------
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let dur = start.elapsed().as_millis() as u64;
            let msg = e.to_string();
            if msg.contains("No such file") || msg.contains("not found") {
                return CheckRunResult {
                    check_id: check.id.clone(),
                    profile: opts.profile.clone(),
                    status: Status::Skipped,
                    skip_reason: Some(format!("tool not found: {}", program)),
                    duration_ms: dur,
                    files_checked: opts.files.clone(),
                    issues: vec![],
                    raw_stdout: String::new(),
                    raw_stderr: msg,
                    cached: false,
                };
            }
            return error_result(check, opts, start.elapsed(), &msg);
        }
    };

    let pgid = child.id().map(|id| id as i32);

    // -- stream capture tasks ----------------------------------------------
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let max_cap = opts.max_capture_bytes;

    let stdout_task = tokio::spawn(capture_stream(stdout, max_cap));
    let stderr_task = tokio::spawn(capture_stream(stderr, max_cap));

    // -- timeout: per-check + profile total --------------------------------
    let per_check = check.timeout_seconds.map(Duration::from_secs);
    let effective_timeout = match (per_check, opts.profile_timeout) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };

    let wait_result = if let Some(dur) = effective_timeout {
        match timeout(dur, child.wait()).await {
            Ok(Ok(status)) => Ok(status),
            Ok(Err(e)) => Err(RunError::Io(e)),
            Err(_) => Err(RunError::TimedOut),
        }
    } else {
        match child.wait().await {
            Ok(status) => Ok(status),
            Err(e) => Err(RunError::Io(e)),
        }
    };

    let duration = start.elapsed();
    let duration_ms = duration.as_millis() as u64;

    // -- kill / cleanup on timeout -----------------------------------------
    let status = match wait_result {
        Ok(s) => s,
        Err(RunError::TimedOut) => {
            if let Some(pgid_val) = pgid {
                #[cfg(unix)]
                {
                    unsafe {
                        libc::kill(-pgid_val, libc::SIGTERM);
                    }
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    unsafe {
                        libc::kill(-pgid_val, libc::SIGKILL);
                    }
                }
                #[cfg(not(unix))]
                {
                    let _ = child.start_kill();
                }
            }

            // Drain capture tasks (they may still have data)
            let (out, _err) = match futures::try_join!(stdout_task, stderr_task) {
                Ok((o, e)) => (o, e),
                _ => (String::new(), String::new()),
            };

            let mut result = base_result(check, opts);
            result.status = Status::TimedOut;
            result.duration_ms = duration_ms;
            result.raw_stdout = out;
            return result;
        }
        Err(RunError::Io(e)) => {
            let (out, _err) = match futures::try_join!(stdout_task, stderr_task) {
                Ok((o, e)) => (o, e),
                _ => (String::new(), String::new()),
            };
            let mut result = base_result(check, opts);
            result.status = Status::Error;
            result.duration_ms = duration_ms;
            result.raw_stdout = out;
            result.raw_stderr = e.to_string();
            return result;
        }
    };

    // -- collect stdout / stderr -------------------------------------------
    let (raw_stdout, raw_stderr) = match futures::try_join!(stdout_task, stderr_task) {
        Ok((o, e)) => (o, e),
        Err(_) => (String::new(), String::new()),
    };

    // -- determine status --------------------------------------------------
    let exit_code = status.code();
    let mut result = base_result(check, opts);
    result.duration_ms = duration_ms;
    result.raw_stdout = raw_stdout.clone();
    result.raw_stderr = raw_stderr.clone();

    // Exit 127 → Skipped
    if exit_code == Some(127) || looks_like_not_found(&raw_stderr, &program) {
        result.status = Status::Skipped;
        result.skip_reason = Some(format!("tool not found: {}", program));
        return result;
    }

    let success = status.success();

    // -- parse output ------------------------------------------------------
    let parsed_issues = registry.parse(check.output_format.as_deref(), &raw_stdout, &raw_stderr);
    match parsed_issues {
        Ok(issues) => {
            result.issues = issues;
        }
        Err(e) => {
            result.issues = vec![Issue {
                file: PathBuf::new(),
                line: None,
                col: None,
                severity: Severity::Error,
                message: format!("parser error: {}", e),
                rule: Some("cerberus-internal".into()),
                fixable: false,
            }];
        }
    }

    result.status = if success {
        Status::Passed
    } else {
        Status::Failed
    };

    result
}

// ------------------------------------------------------------------
// Command-line parsing (simplified shell-like split)
// ------------------------------------------------------------------

fn parse_cmd(s: &str) -> Option<(String, Vec<String>)> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut escape = false;

    for c in trimmed.chars() {
        if escape {
            current.push(c);
            escape = false;
            continue;
        }
        if c == '\\' && !in_single {
            escape = true;
            continue;
        }
        if c == '\'' && !in_double {
            in_single = !in_single;
            continue;
        }
        if c == '"' && !in_single {
            in_double = !in_double;
            continue;
        }
        if c.is_whitespace() && !in_single && !in_double {
            if !current.is_empty() {
                parts.push(std::mem::take(&mut current));
            }
            continue;
        }
        current.push(c);
    }
    if !current.is_empty() {
        parts.push(current);
    }

    if parts.is_empty() {
        return None;
    }
    let program = parts.remove(0);
    Some((program, parts))
}

// ------------------------------------------------------------------
// Helpers
// ------------------------------------------------------------------

enum RunError {
    TimedOut,
    Io(std::io::Error),
}

fn base_result(check: &Check, opts: &RunOptions) -> CheckRunResult {
    CheckRunResult {
        check_id: check.id.clone(),
        profile: opts.profile.clone(),
        status: Status::Error,
        skip_reason: None,
        duration_ms: 0,
        files_checked: opts.files.clone(),
        issues: vec![],
        raw_stdout: String::new(),
        raw_stderr: String::new(),
        cached: false,
    }
}

fn skipped_result(
    check: &Check,
    opts: &RunOptions,
    dur: std::time::Duration,
    reason: &str,
) -> CheckRunResult {
    CheckRunResult {
        check_id: check.id.clone(),
        profile: opts.profile.clone(),
        status: Status::Skipped,
        skip_reason: Some(reason.to_string()),
        duration_ms: dur.as_millis() as u64,
        files_checked: opts.files.clone(),
        issues: vec![],
        raw_stdout: String::new(),
        raw_stderr: String::new(),
        cached: false,
    }
}

fn error_result(
    check: &Check,
    opts: &RunOptions,
    dur: std::time::Duration,
    msg: &str,
) -> CheckRunResult {
    CheckRunResult {
        check_id: check.id.clone(),
        profile: opts.profile.clone(),
        status: Status::Error,
        skip_reason: None,
        duration_ms: dur.as_millis() as u64,
        files_checked: opts.files.clone(),
        issues: vec![Issue {
            file: PathBuf::new(),
            line: None,
            col: None,
            severity: Severity::Error,
            message: msg.to_string(),
            rule: Some("cerberus-internal".into()),
            fixable: false,
        }],
        raw_stdout: String::new(),
        raw_stderr: String::new(),
        cached: false,
    }
}

fn looks_like_not_found(stderr: &str, program: &str) -> bool {
    let stderr_lc = stderr.to_lowercase();
    let patterns = [
        "command not found",
        "is not recognized",
        "no such file or directory",
        "cannot find the file",
        "was not found",
    ];
    patterns.iter().any(|p| stderr_lc.contains(p))
        || stderr_lc.contains(&format!("{}: not found", program).to_lowercase())
}

// ------------------------------------------------------------------
// Tests
// ------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_simple_cmd() {
        assert_eq!(
            parse_cmd("echo hello world"),
            Some(("echo".into(), vec!["hello".into(), "world".into()]))
        );
    }

    #[test]
    fn parse_quoted_cmd() {
        assert_eq!(
            parse_cmd("echo 'hello world'"),
            Some(("echo".into(), vec!["hello world".into()]))
        );
    }

    #[test]
    fn parse_empty_returns_none() {
        assert_eq!(parse_cmd(""), None);
        assert_eq!(parse_cmd("   "), None);
    }

    #[test]
    fn looks_like_not_found_detection() {
        assert!(looks_like_not_found("eslint: command not found", "eslint"));
        assert!(looks_like_not_found("'eslint' is not recognized", "eslint"));
        assert!(!looks_like_not_found("some random error", "eslint"));
    }
}
