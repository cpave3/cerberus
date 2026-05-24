use std::path::PathBuf;

use anyhow::Result;
use cerberus_core::Issue;

/// Trait for tool-specific output parsers.
///
/// Each parser consumes raw stdout (and optionally stderr) and produces
/// a structured list of `Issue`s.  On parse failure the implementation
/// returns `Err` so the runner can fall back to the raw-text fallback.
pub trait OutputParser: Send + Sync {
    /// Human-readable parser identifier (e.g. `"eslint-json"`).
    fn id(&self) -> &str;

    /// Parse `stdout` (and `stderr`) into zero or more `Issue`s.
    fn parse(&self, stdout: &str, stderr: &str) -> Result<Vec<Issue>>;
}

/// Helper: parse `&str` into `PathBuf`, normalising empty strings.
#[allow(dead_code)]
pub(crate) fn parse_path(s: &str) -> PathBuf {
    if s.is_empty() {
        PathBuf::new()
    } else {
        PathBuf::from(s)
    }
}
