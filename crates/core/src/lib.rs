// cerberus-core — canonical internal types for Cerberus
//
// This crate defines the type surface every other crate consumes:
//   Severity, Status, Issue, CheckRunResult, Scope, Check, Profile,
//   RawConfig (on-disk YAML shape), Plan, PlanEntry, and CERBERUS_SCHEMA_VERSION.

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

// ------------------------------------------------------------------
// 1. Schema version
// ------------------------------------------------------------------

/// Version string carried in every JSON envelope.
pub const CERBERUS_SCHEMA_VERSION: u32 = 1;

// ------------------------------------------------------------------
// 2. Simple enums
// ------------------------------------------------------------------

/// Per-issue severity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
    Info,
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Severity::Error => write!(f, "error"),
            Severity::Warning => write!(f, "warning"),
            Severity::Info => write!(f, "info"),
        }
    }
}

/// Overall check outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum Status {
    Passed,
    Failed,
    Skipped,
    TimedOut,
    Error,
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Status::Passed => write!(f, "passed"),
            Status::Failed => write!(f, "failed"),
            Status::Skipped => write!(f, "skipped"),
            Status::TimedOut => write!(f, "timed out"),
            Status::Error => write!(f, "error"),
        }
    }
}

/// Whether a check runs against a file list or the whole project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    #[serde(rename = "files")]
    Files,
    #[serde(rename = "project")]
    Project,
}

// ------------------------------------------------------------------
// 3. Issue
// ------------------------------------------------------------------

/// A single structured problem extracted from a tool's output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Issue {
    #[serde(default)]
    pub file: PathBuf,
    pub line: Option<u32>,
    pub col: Option<u32>,
    pub severity: Severity,
    pub message: String,
    pub rule: Option<String>,
    #[serde(default)]
    pub fixable: bool,
}

// ------------------------------------------------------------------
// 4. CheckRunResult
// ------------------------------------------------------------------

/// Canonical internal representation of one check's outcome.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CheckRunResult {
    pub check_id: String,
    pub profile: String,
    pub status: Status,
    pub skip_reason: Option<String>,
    pub duration_ms: u64,
    #[serde(default)]
    pub files_checked: Vec<PathBuf>,
    pub issues: Vec<Issue>,
    pub raw_stdout: String,
    pub raw_stderr: String,
    #[serde(default)]
    pub cached: bool,
}

// ------------------------------------------------------------------
// 5. Check
// ------------------------------------------------------------------

/// A single executable verification step declared in config.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Check {
    pub id: String,
    #[serde(rename = "match")]
    pub match_patterns: Vec<String>,
    pub cmd: String,
    pub fix_cmd: Option<String>,
    pub scope: Scope,
    pub output_format: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub concurrency_group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_dir: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_seconds: Option<u64>,
}

// ------------------------------------------------------------------
// 6. Profile
// ------------------------------------------------------------------

/// Tag-driven selector within a profile.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagSelector {
    #[serde(default)]
    pub include: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
}

/// A named bundle of checks with execution settings.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub description: Option<String>,
    #[serde(default)]
    pub tags: TagSelector,
    #[serde(default)]
    pub include_profiles: Vec<String>,
    #[serde(default)]
    pub additional_checks: Vec<String>,
    #[serde(default)]
    pub excluded_checks: Vec<String>,
    #[serde(default)]
    pub checks: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope_override: Option<String>,
    #[serde(default)]
    pub timeout_seconds: Option<u64>,
    #[serde(default)]
    pub fail_fast: bool,
    #[serde(default)]
    pub parallel: bool,
    #[serde(default = "default_cache")]
    pub cache: bool,
}

// ------------------------------------------------------------------
// 7. RawConfig — the on-disk YAML shape
// ------------------------------------------------------------------

/// The shape of `.cerberus/config.yaml` as deserialized by serde.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RawConfig {
    #[serde(default)]
    pub checks: Vec<Check>,
    /// Profile map. Uses BTreeMap so canonical YAML re-serialization
    /// is deterministic — keeps `config_hash` stable across runs so
    /// cache keys don't drift on otherwise-identical configs.
    #[serde(default)]
    pub profiles: BTreeMap<String, Profile>,
    #[serde(default)]
    pub settings: RawSettings,
}

/// Top-level settings block in the config file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RawSettings {
    #[serde(default = "default_parallel")]
    pub parallel: bool,
    #[serde(default = "default_cache")]
    pub cache: bool,
    #[serde(default = "default_cache_dir")]
    pub cache_dir: String,
    #[serde(default = "default_sessions_dir")]
    pub sessions_dir: String,
    #[serde(default = "default_max_stop_iterations")]
    pub max_stop_iterations: u32,
    #[serde(default = "default_max_capture_bytes")]
    pub max_capture_bytes: usize,
    pub agent_format: Option<AgentFormatSettings>,
}

fn default_parallel() -> bool {
    true
}
fn default_cache() -> bool {
    true
}
fn default_cache_dir() -> String {
    ".cerberus/cache".into()
}
fn default_sessions_dir() -> String {
    ".cerberus/sessions".into()
}
fn default_max_stop_iterations() -> u32 {
    5
}
fn default_max_capture_bytes() -> usize {
    4 * 1024 * 1024
}

/// Agent-formatter tunables.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentFormatSettings {
    #[serde(default = "default_max_issues_per_check")]
    pub max_issues_per_check: usize,
    #[serde(default = "default_max_issues_total")]
    pub max_issues_total: usize,
    #[serde(default = "default_max_raw_lines")]
    pub max_raw_lines: usize,
}

fn default_max_issues_per_check() -> usize {
    8
}
fn default_max_issues_total() -> usize {
    32
}
fn default_max_raw_lines() -> usize {
    40
}

// ------------------------------------------------------------------
// 8. Plan
// ------------------------------------------------------------------

/// Whether a plan entry can be satisfied from cache.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum CacheStatus {
    /// Entry is not in cache (or cache lookup was not attempted).
    Miss,
    /// Entry was found in cache; the stored result body is embedded.
    Hit {
        #[serde(rename = "result")]
        result: Box<CheckRunResult>,
    },
    /// Cache lookups and writes are disabled for this run (--no-cache).
    Bypassed,
}

/// A single entry in the execution plan.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlanEntry {
    pub check_id: String,
    #[serde(default)]
    pub files_in_scope: Vec<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub concurrency_group: Option<String>,
    pub cache_status: CacheStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_key: Option<String>,
}

/// The full deterministic ordered set of checks to run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    #[serde(default)]
    pub entries: Vec<PlanEntry>,
}

// ------------------------------------------------------------------
// 9. JSON envelope
// ------------------------------------------------------------------

/// Top-level JSON output envelope for the `json` formatter.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JsonEnvelope {
    pub cerberus_schema_version: u32,
    pub profile: String,
    pub duration_ms: u64,
    pub files_resolved: Vec<PathBuf>,
    pub results: Vec<CheckRunResult>,
}

// ==================================================================
// Tests
// ==================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_version_is_one() {
        assert_eq!(CERBERUS_SCHEMA_VERSION, 1);
    }

    #[test]
    fn severity_roundtrip_json() {
        let e = Severity::Error;
        let j = serde_json::to_string(&e).unwrap();
        assert_eq!(j, "\"error\"");
        let e2: Severity = serde_json::from_str(&j).unwrap();
        assert_eq!(e, e2);
    }

    #[test]
    fn status_roundtrip_json() {
        let s = Status::TimedOut;
        let j = serde_json::to_string(&s).unwrap();
        assert_eq!(j, "\"TimedOut\"");
        let s2: Status = serde_json::from_str(&j).unwrap();
        assert_eq!(s, s2);
    }

    #[test]
    fn scope_roundtrip_json() {
        let s = Scope::Project;
        let j = serde_json::to_string(&s).unwrap();
        assert_eq!(j, "\"project\"");
        let s2: Scope = serde_json::from_str(&j).unwrap();
        assert_eq!(s, s2);
    }

    #[test]
    fn issue_roundtrip_serde() {
        let issue = Issue {
            file: PathBuf::from("src/auth/session.ts"),
            line: Some(42),
            col: Some(5),
            severity: Severity::Error,
            message: "token is unused".into(),
            rule: Some("@typescript-eslint/no-unused-vars".into()),
            fixable: true,
        };
        let json = serde_json::to_string(&issue).unwrap();
        let issue2: Issue = serde_json::from_str(&json).unwrap();
        assert_eq!(issue, issue2);
    }

    #[test]
    fn check_run_result_roundtrip_serde() {
        let result = CheckRunResult {
            check_id: "ts-lint".into(),
            profile: "quick".into(),
            status: Status::Failed,
            skip_reason: None,
            duration_ms: 1200,
            files_checked: vec![PathBuf::from("src/auth/session.ts")],
            issues: vec![Issue {
                file: PathBuf::from("src/auth/session.ts"),
                line: Some(42),
                col: Some(5),
                severity: Severity::Error,
                message: "token is unused".into(),
                rule: Some("@typescript-eslint/no-unused-vars".into()),
                fixable: true,
            }],
            raw_stdout: "".into(),
            raw_stderr: "".into(),
            cached: false,
        };
        let json = serde_json::to_string(&result).unwrap();
        let result2: CheckRunResult = serde_json::from_str(&json).unwrap();
        assert_eq!(result, result2);
    }

    #[test]
    fn check_roundtrip_serde() {
        let check = Check {
            id: "ts-typecheck".into(),
            match_patterns: vec!["**/*.ts".into(), "**/*.tsx".into()],
            cmd: "pnpm tsc --noEmit".into(),
            fix_cmd: None,
            scope: Scope::Project,
            output_format: Some("tsc".into()),
            tags: vec!["build".into(), "typescript".into()],
            concurrency_group: Some("ts".into()),
            working_dir: None,
            timeout_seconds: Some(120),
        };
        let json = serde_json::to_string(&check).unwrap();
        let check2: Check = serde_json::from_str(&json).unwrap();
        assert_eq!(check, check2);
    }

    #[test]
    fn raw_config_roundtrip_yaml() {
        let yaml = r#"
checks:
  - id: ts-lint
    match: ["**/*.ts", "**/*.tsx"]
    cmd: "pnpm eslint {files}"
    fix_cmd: "pnpm eslint --fix {files}"
    scope: files
    output_format: eslint-json
    tags: [lint, typescript, fast]

profiles:
  quick:
    description: "Fast checks"
    tags:
      include: [lint]
      exclude: [slow]
    timeout_seconds: 15
    fail_fast: true
    parallel: true

settings:
  parallel: true
  cache: true
  cache_dir: .cerberus/cache
  sessions_dir: .cerberus/sessions
  max_stop_iterations: 5
  max_capture_bytes: 4194304
  agent_format:
    max_issues_per_check: 8
    max_issues_total: 32
    max_raw_lines: 40
"#;
        let config: RawConfig = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(config.checks.len(), 1);
        assert_eq!(config.checks[0].id, "ts-lint");
        assert_eq!(config.profiles.len(), 1);
        assert!(config.profiles.contains_key("quick"));
        assert_eq!(config.settings.max_stop_iterations, 5);

        let yaml2 = serde_yaml::to_string(&config).unwrap();
        let config2: RawConfig = serde_yaml::from_str(&yaml2).unwrap();
        assert_eq!(config, config2);
    }

    #[test]
    fn plan_entry_miss_roundtrip_serde() {
        let entry = PlanEntry {
            check_id: "ts-lint".into(),
            files_in_scope: vec![PathBuf::from("src/main.ts")],
            concurrency_group: Some("lint".into()),
            cache_status: CacheStatus::Miss,
            skip_reason: None,
            cache_key: Some("abc123".into()),
        };
        let json = serde_json::to_string(&entry).unwrap();
        let entry2: PlanEntry = serde_json::from_str(&json).unwrap();
        assert_eq!(entry, entry2);
    }

    #[test]
    fn plan_entry_hit_roundtrip_serde() {
        let entry = PlanEntry {
            check_id: "ts-lint".into(),
            files_in_scope: vec![PathBuf::from("src/main.ts")],
            concurrency_group: Some("lint".into()),
            cache_status: CacheStatus::Hit {
                result: Box::new(CheckRunResult {
                    check_id: "ts-lint".into(),
                    profile: "quick".into(),
                    status: Status::Passed,
                    skip_reason: None,
                    duration_ms: 1000,
                    files_checked: vec![PathBuf::from("src/main.ts")],
                    issues: vec![],
                    raw_stdout: "".into(),
                    raw_stderr: "".into(),
                    cached: true,
                }),
            },
            skip_reason: None,
            cache_key: Some("abc123".into()),
        };
        let json = serde_json::to_string(&entry).unwrap();
        let entry2: PlanEntry = serde_json::from_str(&json).unwrap();
        assert_eq!(entry, entry2);
    }

    #[test]
    fn plan_entry_bypassed_roundtrip_serde() {
        let entry = PlanEntry {
            check_id: "ts-lint".into(),
            files_in_scope: vec![PathBuf::from("src/main.ts")],
            concurrency_group: Some("lint".into()),
            cache_status: CacheStatus::Bypassed,
            skip_reason: None,
            cache_key: Some("abc123".into()),
        };
        let json = serde_json::to_string(&entry).unwrap();
        let entry2: PlanEntry = serde_json::from_str(&json).unwrap();
        assert_eq!(entry, entry2);
    }

    #[test]
    fn cache_status_json_tag_discrimination() {
        let miss = CacheStatus::Miss;
        let hit = CacheStatus::Hit {
            result: Box::new(CheckRunResult {
                check_id: "a".into(),
                profile: "p".into(),
                status: Status::Passed,
                skip_reason: None,
                duration_ms: 0,
                files_checked: vec![],
                issues: vec![],
                raw_stdout: "".into(),
                raw_stderr: "".into(),
                cached: true,
            }),
        };
        let bypassed = CacheStatus::Bypassed;

        let miss_json = serde_json::to_string(&miss).unwrap();
        let hit_json = serde_json::to_string(&hit).unwrap();
        let bypassed_json = serde_json::to_string(&bypassed).unwrap();

        assert!(miss_json.contains("\"kind\":\"miss\""), "miss: {miss_json}");
        assert!(hit_json.contains("\"kind\":\"hit\""), "hit: {hit_json}");
        assert!(
            bypassed_json.contains("\"kind\":\"bypassed\""),
            "bypassed: {bypassed_json}"
        );

        let miss2: CacheStatus = serde_json::from_str(&miss_json).unwrap();
        let hit2: CacheStatus = serde_json::from_str(&hit_json).unwrap();
        let bypassed2: CacheStatus = serde_json::from_str(&bypassed_json).unwrap();

        assert_eq!(miss, miss2);
        assert_eq!(hit, hit2);
        assert_eq!(bypassed, bypassed2);
    }

    #[test]
    fn json_envelope_roundtrip_serde() {
        let envelope = JsonEnvelope {
            cerberus_schema_version: CERBERUS_SCHEMA_VERSION,
            profile: "quick".into(),
            duration_ms: 5000,
            files_resolved: vec![PathBuf::from("src/main.ts")],
            results: vec![CheckRunResult {
                check_id: "ts-lint".into(),
                profile: "quick".into(),
                status: Status::Passed,
                skip_reason: None,
                duration_ms: 1000,
                files_checked: vec![PathBuf::from("src/main.ts")],
                issues: vec![],
                raw_stdout: "".into(),
                raw_stderr: "".into(),
                cached: false,
            }],
        };
        let json = serde_json::to_string(&envelope).unwrap();
        let envelope2: JsonEnvelope = serde_json::from_str(&json).unwrap();
        assert_eq!(envelope, envelope2);
    }

    #[test]
    fn severity_display() {
        assert_eq!(format!("{}", Severity::Error), "error");
        assert_eq!(format!("{}", Severity::Warning), "warning");
        assert_eq!(format!("{}", Severity::Info), "info");
    }

    #[test]
    fn status_display() {
        assert_eq!(format!("{}", Status::Passed), "passed");
        assert_eq!(format!("{}", Status::Failed), "failed");
        assert_eq!(format!("{}", Status::Skipped), "skipped");
        assert_eq!(format!("{}", Status::TimedOut), "timed out");
        assert_eq!(format!("{}", Status::Error), "error");
    }
}
