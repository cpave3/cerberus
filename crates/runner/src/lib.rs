// cerberus-runner — process execution, timeout, capture, concurrency groups,
// {files} substitution, bounded output capture, and fail-fast cancellation.

mod capture;
mod process;
mod runner;
mod substitution;

pub use capture::capture_stream;
pub use process::{run_check, ConcurrencyGroups, RunOptions};
pub use runner::{run_plan, ExecutionMode};
pub use substitution::{apply as apply_substitution, validate_no_placeholders, uses_substitution};

// Re-export shell_quote for CLI / config integration tests.
pub use capture::shell_quote;
