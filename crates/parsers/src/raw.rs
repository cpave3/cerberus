use anyhow::Result;
use cerberus_core::Issue;

use crate::traits::OutputParser;

/// The raw-text fallback parser.
///
/// Produces zero issues; the runner relies on exit code for pass/fail and
/// surfaces `raw_stdout`/`raw_stderr` via the upstream formatter.
pub struct RawParser;

impl OutputParser for RawParser {
    fn id(&self) -> &str {
        "raw"
    }

    fn parse(&self, _stdout: &str, _stderr: &str) -> Result<Vec<Issue>> {
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn always_returns_empty() {
        let parser = RawParser;
        assert!(parser.parse("whatever", "err").unwrap().is_empty());
    }
}
