pub mod claude_code;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::io::Write;

pub use claude_code::{
    probe_stdin, resolve_session_id, run_claude_code_adapter, AdapterOutcome, StdinPayload,
};

use cerberus_core::{CheckRunResult, RawSettings};
use cerberus_sessions::Session;

/// Errors raised by the adapter dispatch table.
#[derive(thiserror::Error, Debug, Clone, PartialEq, Eq)]
pub enum AdapterError {
    #[error("unknown agent adapter '{name}'; available: {available}")]
    UnknownAgent { name: String, available: String },
}

/// Adapter selection result.
pub type AdapterResult<T> = std::result::Result<T, AdapterError>;

/// Adapter dispatch table.
///
/// v1 supports exactly one adapter: `claude-code`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentAdapter {
    ClaudeCode,
}

impl AgentAdapter {
    /// The v1 dispatch table.
    pub fn from_name(name: &str) -> AdapterResult<Self> {
        match name {
            "claude-code" => Ok(AgentAdapter::ClaudeCode),
            _ => Err(AdapterError::UnknownAgent {
                name: name.to_string(),
                available: "claude-code".to_string(),
            }),
        }
    }

    /// Run the adapter after the runner has produced results.
    ///
    /// Returns the exit code and whether a decision JSON was emitted.
    #[allow(clippy::too_many_arguments)]
    pub fn run(
        &self,
        results: &[CheckRunResult],
        session: &Session,
        settings: &RawSettings,
        check_tags: &HashMap<String, Vec<String>>,
        stdin_payload: Option<&StdinPayload>,
        stdout: &mut dyn Write,
        stderr: &mut dyn Write,
    ) -> anyhow::Result<AdapterOutcome> {
        match self {
            AgentAdapter::ClaudeCode => run_claude_code_adapter(
                results,
                session,
                settings,
                check_tags,
                stdin_payload,
                stdout,
                stderr,
            ),
        }
    }
}
