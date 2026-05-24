use std::path::PathBuf;

use anyhow::Result;
use serde_json;

use cerberus_core::{CheckRunResult, JsonEnvelope};

/// Render results as a single JSON envelope.
pub fn format_json(
    profile: &str,
    duration_ms: u64,
    files_resolved: &[PathBuf],
    results: &[CheckRunResult],
) -> Result<String> {
    let envelope = JsonEnvelope {
        cerberus_schema_version: cerberus_core::CERBERUS_SCHEMA_VERSION,
        profile: profile.into(),
        duration_ms,
        files_resolved: files_resolved.into(),
        results: results.into(),
    };
    Ok(serde_json::to_string_pretty(&envelope)?)
}
