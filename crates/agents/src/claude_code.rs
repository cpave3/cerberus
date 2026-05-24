use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

use cerberus_core::{CheckRunResult, RawSettings, Status};
use cerberus_formatters::{format_agent, AgentOptions};
use cerberus_sessions::Session;

/// Payload extracted from Claude Code's stdin JSON envelope.
#[derive(Debug, Clone, Default)]
pub struct StdinPayload {
    /// Forwarded session id from the hook payload.
    pub session_id: Option<String>,
    /// Hard backstop flag from the hook payload.
    pub stop_hook_active: bool,
}

/// Resolve the active session ID using the precedence chain:
/// `--session-id` flag → `$CERBERUS_SESSION_ID` → stdin `session_id` → `"default"`.
pub fn resolve_session_id(
    flag: Option<&str>,
    env_var: Option<&str>,
    stdin_payload: Option<&StdinPayload>,
) -> String {
    flag.map(String::from)
        .or_else(|| env_var.map(String::from))
        .or_else(|| stdin_payload.and_then(|p| p.session_id.clone()))
        .unwrap_or_else(|| "default".into())
}

/// Non-blocking probe of `reader`: attempt to read within `timeout_ms`.
///
/// On success (non-empty), parses the JSON and extracts `session_id` and
/// `stop_hook_active`. On timeout, empty read, or malformed JSON returns `None`.
/// Malformed JSON is silently dropped — hooks must not block agent work.
pub async fn probe_stdin<R: tokio::io::AsyncRead + Unpin>(
    reader: &mut R,
    timeout_ms: u64,
) -> Option<StdinPayload> {
    let mut buf = Vec::with_capacity(4096);
    let duration = Duration::from_millis(timeout_ms);
    let result = tokio::time::timeout(
        duration,
        tokio::io::AsyncReadExt::read_to_end(reader, &mut buf),
    )
    .await;
    match result {
        Ok(Ok(0)) => None,
        Ok(Ok(_)) => {
            let value: serde_json::Value = serde_json::from_slice(&buf).ok()?;
            Some(StdinPayload {
                session_id: value
                    .get("session_id")
                    .and_then(|v| v.as_str())
                    .map(String::from),
                stop_hook_active: value
                    .get("stop_hook_active")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
            })
        }
        Ok(Err(_)) => None,
        Err(_) => None,
    }
}

/// Outcome returned by the `claude_code` adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdapterOutcome {
    /// The exit code the CLI should use.
    pub exit_code: i32,
    /// Whether a decision JSON object was written to stdout.
    pub decision_emitted: bool,
}

/// Run the `claude-code` adapter post-runner.
///
/// Behaviour:
/// * All checks passed → exit 0, no decision, **resets** `stop-iterations`.
/// * Any failure with `counter < max_stop_iterations` → increment counter,
///   emit `{decision:"block",reason:<agent-text>}` to `stdout`, exit 0.
/// * `counter >= max_stop_iterations` → exit 0, emit "gave up" to `stderr`,
///   no decision JSON.
/// * `stop_hook_active: true` in stdin and counter == 0 → exit 0, no decision.
///
/// # Arguments
/// * `results` — check outcomes from the runner.
/// * `session` — the already-resolved session.
/// * `settings` — parsed `RawSettings` (for `max_stop_iterations` and `agent_format`).
/// * `check_tags` — mapping from check id to tag list, used by the agent formatter.
/// * `stdin_payload` — optional payload extracted from stdin.
/// * `stdout` — writer for the decision JSON envelope.
/// * `stderr` — writer for the "gave up" notice.
pub fn run_claude_code_adapter(
    results: &[CheckRunResult],
    session: &Session,
    settings: &RawSettings,
    check_tags: &HashMap<String, Vec<String>>,
    stdin_payload: Option<&StdinPayload>,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> anyhow::Result<AdapterOutcome> {
    // Legacy backstop: stop_hook_active true with a counter that has never
    // been incremented (reads as 0).
    if let Some(payload) = stdin_payload {
        if payload.stop_hook_active {
            let counter = session.read_stop_iterations()?;
            if counter == 0 {
                return Ok(AdapterOutcome {
                    exit_code: 0,
                    decision_emitted: false,
                });
            }
        }
    }

    let any_failed = results
        .iter()
        .any(|r| !matches!(r.status, Status::Passed | Status::Skipped));

    if !any_failed {
        // All passed: reset counter, exit 0, no decision JSON.
        session.reset_stop_iterations()?;
        return Ok(AdapterOutcome {
            exit_code: 0,
            decision_emitted: false,
        });
    }

    // Failure path: consult the stop-iteration counter.
    let counter = session.read_stop_iterations()?;
    let max = settings.max_stop_iterations;

    if counter >= max {
        // Counter has reached maximum — give up cleanly.
        writeln!(
            stderr,
            "Cerberus: gave up after {counter} attempts. Final state above."
        )?;
        return Ok(AdapterOutcome {
            exit_code: 0,
            decision_emitted: false,
        });
    }

    // Increment counter and emit a block decision.
    session.increment_stop_iterations()?;

    // Format the agent-readable failure text.
    let touched = session.read_touched_files()?;
    let touched_set: HashSet<PathBuf> = touched.into_iter().collect();
    let mut opts = AgentOptions::new(&touched_set, check_tags);
    if let Some(fmt) = &settings.agent_format {
        opts.max_issues_per_check = fmt.max_issues_per_check;
        opts.max_issues_total = fmt.max_issues_total;
        opts.max_raw_lines = fmt.max_raw_lines;
    }
    let reason = format_agent(results, opts);

    let envelope = serde_json::json!({ "decision": "block", "reason": reason });
    writeln!(stdout, "{}", envelope)?;

    Ok(AdapterOutcome {
        exit_code: 0,
        decision_emitted: true,
    })
}
