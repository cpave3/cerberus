// cerberus-config — YAML loading, validation, and profile composition

use std::collections::{BTreeMap, HashSet};
use std::env;
use std::io;
use std::path::{Path, PathBuf};

use cerberus_core::{
    AgentFormatSettings, Check, Profile, RawConfig, RawSettings, Scope, TagSelector,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

// ------------------------------------------------------------------
// Errors
// ------------------------------------------------------------------

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("no `.cerberus/config.yaml` found (walked up from {cwd})")]
    NotFound { cwd: String },

    #[error("failed to read config at {path}: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },

    #[error("failed to parse config YAML: {0}")]
    Parse(#[from] serde_yaml::Error),

    #[error("duplicate check id: {id}")]
    DuplicateCheckId { id: String },

    #[error("check `{id}` has scope `project` but its cmd contains `{{{placeholder}}}`")]
    ProjectScopeWithFilesPlaceholder { id: String, placeholder: String },

    #[error("check `{id}` cmd contains both `{{files}}` and `{{files_file}}` placeholders")]
    BothPlaceholders { id: String },

    #[error("profile `{profile}` references unknown check id `{check_id}` in `{field}`")]
    UnknownCheckId {
        profile: String,
        field: String,
        check_id: String,
    },

    #[error("profile `{profile}` references unknown profile `{included}` in `include_profiles`")]
    UnknownProfile { profile: String, included: String },

    #[error("cycle detected in profile includes: {chain}")]
    ProfileCycle { chain: String },
}

// ------------------------------------------------------------------
// Settings with fully resolved defaults
// ------------------------------------------------------------------

/// Resolved settings with every default applied.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub parallel: bool,
    pub cache: bool,
    pub cache_dir: PathBuf,
    pub sessions_dir: PathBuf,
    pub max_stop_iterations: u32,
    pub max_capture_bytes: usize,
    pub agent_format: AgentFormatSettings,
}

fn default_agent_format_settings() -> AgentFormatSettings {
    AgentFormatSettings {
        max_issues_per_check: 8,
        max_issues_total: 32,
        max_raw_lines: 40,
    }
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            parallel: true,
            cache: true,
            cache_dir: PathBuf::from(".cerberus/cache"),
            sessions_dir: PathBuf::from(".cerberus/sessions"),
            max_stop_iterations: 5,
            max_capture_bytes: 4 * 1024 * 1024,
            agent_format: default_agent_format_settings(),
        }
    }
}

impl From<RawSettings> for Settings {
    fn from(raw: RawSettings) -> Self {
        // When the `settings:` block is completely missing, serde uses `RawSettings::default()`,
        // which produces empty strings and zeroes. Detect this and return fully defaulted Settings.
        let defaults_applied = !raw.cache_dir.is_empty();
        if defaults_applied {
            Settings {
                parallel: raw.parallel,
                cache: raw.cache,
                cache_dir: PathBuf::from(raw.cache_dir),
                sessions_dir: PathBuf::from(raw.sessions_dir),
                max_stop_iterations: raw.max_stop_iterations,
                max_capture_bytes: raw.max_capture_bytes,
                agent_format: raw
                    .agent_format
                    .unwrap_or_else(default_agent_format_settings),
            }
        } else {
            Settings::default()
        }
    }
}

// ------------------------------------------------------------------
// Resolved profile
// ------------------------------------------------------------------

/// A fully resolved profile: concrete checks plus the profile's execution settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResolvedProfile {
    pub name: String,
    pub description: Option<String>,
    pub checks: Vec<Check>,
    pub timeout_seconds: Option<u64>,
    pub fail_fast: bool,
    pub parallel: bool,
    pub cache: bool,
    pub scope_override: Option<String>,
}

// ------------------------------------------------------------------
// Config + discovery
// ------------------------------------------------------------------

/// Loaded, validated configuration with a stable hash.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Config {
    pub repo_root: PathBuf,
    pub checks: Vec<Check>,
    /// BTreeMap: see `RawConfig.profiles` for rationale (deterministic config_hash).
    pub profiles: BTreeMap<String, Profile>,
    pub settings: Settings,
    pub hash: String,
}

/// Discover repo root by walking up from `start` looking for `.cerberus/` or `.git`.
pub fn discover_repo_root(start: &Path) -> Option<PathBuf> {
    let mut dir = if start.is_absolute() {
        start.to_path_buf()
    } else {
        env::current_dir().ok()?.join(start)
    };

    loop {
        if dir.join(".cerberus").exists() || dir.join(".git").exists() {
            return Some(dir.canonicalize().unwrap_or(dir));
        }
        if !dir.pop() {
            break;
        }
    }
    None
}

/// Load and validate configuration from disk.
pub fn load_config() -> Result<Config, ConfigError> {
    let cwd = env::current_dir().map_err(|e| ConfigError::Read {
        path: PathBuf::from("."),
        source: e,
    })?;
    let repo_root = discover_repo_root(&cwd).ok_or_else(|| ConfigError::NotFound {
        cwd: cwd.display().to_string(),
    })?;
    load_config_from(&repo_root)
}

/// Load and validate configuration from a specific repo root.
pub fn load_config_from(repo_root: &Path) -> Result<Config, ConfigError> {
    let config_path = repo_root.join(".cerberus").join("config.yaml");
    let bytes = std::fs::read(&config_path).map_err(|e| ConfigError::Read {
        path: config_path.clone(),
        source: e,
    })?;
    let raw: RawConfig = serde_yaml::from_slice(&bytes)?;
    validate(&raw)?;

    // Canonical hash: re-serialize to YAML, then SHA-256
    let canonical = serde_yaml::to_string(&raw).expect("RawConfig serializes");
    let mut hasher = Sha256::new();
    hasher.update(canonical.as_bytes());
    let hash = format!("{:x}", hasher.finalize());

    Ok(Config {
        repo_root: repo_root.to_path_buf(),
        checks: raw.checks.clone(),
        profiles: raw.profiles.clone(),
        settings: raw.settings.into(),
        hash,
    })
}

/// Load configuration from an in-memory YAML string (for tests).
pub fn load_config_from_str(repo_root: &Path, yaml: &str) -> Result<Config, ConfigError> {
    let raw: RawConfig = serde_yaml::from_str(yaml)?;
    validate(&raw)?;

    let canonical = serde_yaml::to_string(&raw).expect("RawConfig serializes");
    let mut hasher = Sha256::new();
    hasher.update(canonical.as_bytes());
    let hash = format!("{:x}", hasher.finalize());

    Ok(Config {
        repo_root: repo_root.to_path_buf(),
        checks: raw.checks.clone(),
        profiles: raw.profiles.clone(),
        settings: raw.settings.into(),
        hash,
    })
}

// ------------------------------------------------------------------
// Validation
// ------------------------------------------------------------------

fn validate(raw: &RawConfig) -> Result<(), ConfigError> {
    let mut seen: HashSet<&str> = HashSet::new();
    for check in &raw.checks {
        // Duplicate IDs
        if !seen.insert(&check.id) {
            return Err(ConfigError::DuplicateCheckId {
                id: check.id.clone(),
            });
        }

        // Placeholder rules
        let has_files = check.cmd.contains("{files}");
        let has_files_file = check.cmd.contains("{files_file}");
        if has_files && has_files_file {
            return Err(ConfigError::BothPlaceholders {
                id: check.id.clone(),
            });
        }
        if check.scope == Scope::Project {
            if has_files {
                return Err(ConfigError::ProjectScopeWithFilesPlaceholder {
                    id: check.id.clone(),
                    placeholder: "files".to_string(),
                });
            }
            if has_files_file {
                return Err(ConfigError::ProjectScopeWithFilesPlaceholder {
                    id: check.id.clone(),
                    placeholder: "files_file".to_string(),
                });
            }
        }
    }

    // Profile references to unknown check ids
    let valid_check_ids: HashSet<&str> = raw.checks.iter().map(|c| c.id.as_str()).collect();

    for (profile_name, profile) in &raw.profiles {
        // tags.include and tags.exclude don't reference checks directly — they reference tags
        // But additional_checks, excluded_checks, and checks reference check ids
        for id in &profile.additional_checks {
            if !valid_check_ids.contains(id.as_str()) {
                return Err(ConfigError::UnknownCheckId {
                    profile: profile_name.clone(),
                    field: "additional_checks".to_string(),
                    check_id: id.clone(),
                });
            }
        }
        for id in &profile.excluded_checks {
            if !valid_check_ids.contains(id.as_str()) {
                return Err(ConfigError::UnknownCheckId {
                    profile: profile_name.clone(),
                    field: "excluded_checks".to_string(),
                    check_id: id.clone(),
                });
            }
        }
        for id in &profile.checks {
            if !valid_check_ids.contains(id.as_str()) {
                return Err(ConfigError::UnknownCheckId {
                    profile: profile_name.clone(),
                    field: "checks".to_string(),
                    check_id: id.clone(),
                });
            }
        }

        // include_profiles references must be valid profile names
        for included in &profile.include_profiles {
            if !raw.profiles.contains_key(included) {
                return Err(ConfigError::UnknownProfile {
                    profile: profile_name.clone(),
                    included: included.clone(),
                });
            }
        }
    }

    Ok(())
}

// ------------------------------------------------------------------
// Profile resolution
// ------------------------------------------------------------------

/// Resolve a profile name into a concrete `ResolvedProfile`.
pub fn resolve_profile(
    config: &Config,
    profile_name: &str,
) -> Result<ResolvedProfile, ConfigError> {
    let profile = config
        .profiles
        .get(profile_name)
        .ok_or_else(|| ConfigError::UnknownProfile {
            profile: "(requested)".to_string(),
            included: profile_name.to_string(),
        })?;

    let mut visited: HashSet<String> = HashSet::new();
    let mut chain: Vec<String> = Vec::new();

    let check_ids = resolve_profile_inner(config, profile_name, &mut visited, &mut chain)?;

    let mut check_ids: Vec<String> = check_ids.into_iter().collect();
    check_ids.sort();

    let checks: Vec<Check> = check_ids
        .into_iter()
        .map(|id| {
            config
                .checks
                .iter()
                .find(|c| c.id == id)
                .cloned()
                .expect("validated check id must exist")
        })
        .collect();

    Ok(ResolvedProfile {
        name: profile_name.to_string(),
        description: profile.description.clone(),
        checks,
        timeout_seconds: profile.timeout_seconds,
        fail_fast: profile.fail_fast,
        parallel: profile.parallel,
        cache: profile.cache,
        scope_override: profile.scope_override.clone(),
    })
}

fn resolve_profile_inner(
    config: &Config,
    profile_name: &str,
    visited: &mut HashSet<String>,
    chain: &mut Vec<String>,
) -> Result<HashSet<String>, ConfigError> {
    // Cycle check must come BEFORE visited to catch back-edges.
    if chain.contains(&profile_name.to_string()) {
        let chain_str = chain
            .iter()
            .chain(std::iter::once(&profile_name.to_string()))
            .cloned()
            .collect::<Vec<_>>()
            .join(" -> ");
        return Err(ConfigError::ProfileCycle { chain: chain_str });
    }

    if visited.contains(profile_name) {
        // Already resolved this profile in a prior branch — safe to return empty
        // (the union handles duplicates)
        return Ok(HashSet::new());
    }

    let profile = config
        .profiles
        .get(profile_name)
        .ok_or_else(|| ConfigError::UnknownProfile {
            profile: "(resolved)".to_string(),
            included: profile_name.to_string(),
        })?;

    chain.push(profile_name.to_string());
    visited.insert(profile_name.to_string());

    let mut selected = HashSet::new();

    // Explicit checks enumeration (highest priority, bypasses tags)
    if !profile.checks.is_empty() {
        for id in &profile.checks {
            selected.insert(id.clone());
        }
    } else {
        // Tag-driven selection
        for check in &config.checks {
            if check_matches_tags(check, &profile.tags) {
                selected.insert(check.id.clone());
            }
        }
    }

    // Union with included profiles
    for included in &profile.include_profiles {
        let included_set = resolve_profile_inner(config, included, visited, chain)?;
        selected.extend(included_set);
    }

    // additional_checks escape hatch
    for id in &profile.additional_checks {
        selected.insert(id.clone());
    }

    // excluded_checks escape hatch
    for id in &profile.excluded_checks {
        selected.remove(id);
    }

    chain.pop();
    Ok(selected)
}

fn check_matches_tags(check: &Check, tags: &TagSelector) -> bool {
    // include: match iff check has every tag in include, OR include is empty
    let include_matches =
        tags.include.is_empty() || tags.include.iter().all(|t| check.tags.contains(t));

    // exclude: match iff check has no tag in exclude
    let exclude_matches = !tags.exclude.iter().any(|t| check.tags.contains(t));

    include_matches && exclude_matches
}

// ------------------------------------------------------------------
// Tests
// ------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    // ------------------------------------------------------------------
    // Helpers
    // ------------------------------------------------------------------

    fn temp_repo() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let repo_root = dir.path().to_path_buf();
        std::fs::create_dir_all(repo_root.join(".cerberus")).unwrap();
        (dir, repo_root)
    }

    fn minimal_yaml() -> &'static str {
        r#"
checks:
  - id: lint
    match: ["**/*.ts"]
    cmd: "eslint {files}"
    scope: files
    tags: [lint]

profiles:
  quick:
    tags:
      include: [lint]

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
"#
    }

    // ------------------------------------------------------------------
    // Discovery
    // ------------------------------------------------------------------

    #[test]
    fn discover_from_subdir_finds_repo_root() {
        let (_dir, repo_root) = temp_repo();
        let subdir = repo_root.join("src").join("auth");
        std::fs::create_dir_all(&subdir).unwrap();

        let found = discover_repo_root(&subdir).unwrap();
        assert_eq!(found, repo_root.canonicalize().unwrap_or(repo_root));
    }

    #[test]
    fn discover_from_cwd_with_git() {
        let dir2 = tempfile::tempdir().unwrap();
        let root = dir2.path().to_path_buf();
        std::fs::create_dir_all(root.join(".git")).unwrap();

        let found = discover_repo_root(&root).unwrap();
        assert_eq!(found, root.canonicalize().unwrap_or(root));
    }

    #[test]
    fn discover_missing_returns_none() {
        let dir = tempfile::tempdir().unwrap();
        let found = discover_repo_root(dir.path());
        assert!(found.is_none());
    }

    // ------------------------------------------------------------------
    // Loading
    // ------------------------------------------------------------------

    #[test]
    fn load_config_from_str_ok() {
        let (_dir, repo_root) = temp_repo();
        let config = load_config_from_str(&repo_root, minimal_yaml()).unwrap();
        assert_eq!(config.checks.len(), 1);
        assert_eq!(config.checks[0].id, "lint");
        assert_eq!(config.settings.max_stop_iterations, 5);
        assert!(!config.hash.is_empty());
    }

    #[test]
    fn load_config_file_not_found() {
        let dir = tempfile::tempdir().unwrap();
        let result = load_config_from(dir.path());
        assert!(matches!(result, Err(ConfigError::Read { .. })));
    }

    #[test]
    fn load_config_missing_settings_applies_defaults() {
        let (_dir, repo_root) = temp_repo();
        let yaml = r#"
checks:
  - id: lint
    match: ["**/*.ts"]
    cmd: "eslint {files}"
    scope: files

profiles:
  quick:
    tags:
      include: [lint]
"#;
        let config = load_config_from_str(&repo_root, yaml).unwrap();
        assert!(config.settings.parallel);
        assert!(config.settings.cache);
        assert_eq!(config.settings.max_stop_iterations, 5);
        assert_eq!(config.settings.max_capture_bytes, 4 * 1024 * 1024);
        assert_eq!(config.settings.agent_format.max_issues_per_check, 8);
        assert_eq!(config.settings.agent_format.max_issues_total, 32);
        assert_eq!(config.settings.agent_format.max_raw_lines, 40);
    }

    // ------------------------------------------------------------------
    // Validation: duplicate check ids
    // ------------------------------------------------------------------

    #[test]
    fn duplicate_check_ids_rejected() {
        let (_dir, repo_root) = temp_repo();
        let yaml = r#"
checks:
  - id: lint
    match: ["**/*.ts"]
    cmd: "eslint {files}"
    scope: files
  - id: lint
    match: ["**/*.js"]
    cmd: "eslint {files}"
    scope: files
"#;
        let err = load_config_from_str(&repo_root, yaml).unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("duplicate check id: lint"), "msg was: {msg}");
    }

    // ------------------------------------------------------------------
    // Validation: project scope with {files} placeholder
    // ------------------------------------------------------------------

    #[test]
    fn project_scope_with_files_placeholder_rejected() {
        let (_dir, repo_root) = temp_repo();
        let yaml = r#"
checks:
  - id: typecheck
    match: ["**/*.ts"]
    cmd: "tsc --noEmit {files}"
    scope: project
"#;
        let err = load_config_from_str(&repo_root, yaml).unwrap_err();
        let msg = format!("{err}");
        assert!(
            msg.contains("scope `project` but its cmd contains `{files}`"),
            "msg was: {msg}"
        );
    }

    #[test]
    fn project_scope_with_files_file_placeholder_rejected() {
        let (_dir, repo_root) = temp_repo();
        let yaml = r#"
checks:
  - id: typecheck
    match: ["**/*.ts"]
    cmd: "tsc --noEmit @{files_file}"
    scope: project
"#;
        let err = load_config_from_str(&repo_root, yaml).unwrap_err();
        let msg = format!("{err}");
        assert!(
            msg.contains("scope `project` but its cmd contains `{files_file}`"),
            "msg was: {msg}"
        );
    }

    #[test]
    fn both_placeholders_rejected() {
        let (_dir, repo_root) = temp_repo();
        let yaml = r#"
checks:
  - id: bad
    match: ["**/*.ts"]
    cmd: "eslint {files} and {files_file}"
    scope: files
"#;
        let err = load_config_from_str(&repo_root, yaml).unwrap_err();
        let msg = format!("{err}");
        assert!(
            msg.contains("contains both `{files}` and `{files_file}`"),
            "msg was: {msg}"
        );
    }

    #[test]
    fn files_scope_with_files_placeholder_allowed() {
        let (_dir, repo_root) = temp_repo();
        let yaml = r#"
checks:
  - id: lint
    match: ["**/*.ts"]
    cmd: "eslint {files}"
    scope: files
"#;
        let result = load_config_from_str(&repo_root, yaml);
        assert!(result.is_ok());
    }

    // ------------------------------------------------------------------
    // Validation: unknown check references
    // ------------------------------------------------------------------

    #[test]
    fn unknown_scope_value_rejected() {
        let (_dir, repo_root) = temp_repo();
        let yaml = r#"
checks:
  - id: bad
    match: ["**/*.ts"]
    cmd: "echo"
    scope: unknown
"#;
        let err = load_config_from_str(&repo_root, yaml).unwrap_err();
        let msg = format!("{err}");
        // serde should produce an unknown variant error
        assert!(
            msg.to_lowercase().contains("unknown")
                || msg.to_lowercase().contains("invalid")
                || msg.to_lowercase().contains("enum"),
            "expected human error about unknown scope, got: {msg}"
        );
    }

    #[test]
    fn unknown_check_in_additional_checks_rejected() {
        let (_dir, repo_root) = temp_repo();
        let yaml = r#"
checks:
  - id: lint
    match: ["**/*.ts"]
    cmd: "eslint {files}"
    scope: files

profiles:
  quick:
    tags:
      include: [lint]
    additional_checks: [nonexistent]
"#;
        let err = load_config_from_str(&repo_root, yaml).unwrap_err();
        let msg = format!("{err}");
        assert!(
            msg.contains("references unknown check id `nonexistent` in `additional_checks`"),
            "msg was: {msg}"
        );
    }

    #[test]
    fn unknown_check_in_excluded_checks_rejected() {
        let (_dir, repo_root) = temp_repo();
        let yaml = r#"
checks:
  - id: lint
    match: ["**/*.ts"]
    cmd: "eslint {files}"
    scope: files

profiles:
  quick:
    tags:
      include: [lint]
    excluded_checks: [nonexistent]
"#;
        let err = load_config_from_str(&repo_root, yaml).unwrap_err();
        let msg = format!("{err}");
        assert!(
            msg.contains("references unknown check id `nonexistent` in `excluded_checks`"),
            "msg was: {msg}"
        );
    }

    #[test]
    fn unknown_check_in_checks_rejected() {
        let (_dir, repo_root) = temp_repo();
        let yaml = r#"
checks:
  - id: lint
    match: ["**/*.ts"]
    cmd: "eslint {files}"
    scope: files

profiles:
  quick:
    checks: [nonexistent]
"#;
        let err = load_config_from_str(&repo_root, yaml).unwrap_err();
        let msg = format!("{err}");
        assert!(
            msg.contains("references unknown check id `nonexistent` in `checks`"),
            "msg was: {msg}"
        );
    }

    #[test]
    fn unknown_profile_in_include_profiles_rejected() {
        let (_dir, repo_root) = temp_repo();
        let yaml = r#"
checks:
  - id: lint
    match: ["**/*.ts"]
    cmd: "eslint {files}"
    scope: files

profiles:
  quick:
    include_profiles: [nonexistent]
"#;
        let err = load_config_from_str(&repo_root, yaml).unwrap_err();
        let msg = format!("{err}");
        assert!(
            msg.contains("references unknown profile `nonexistent` in `include_profiles`"),
            "msg was: {msg}"
        );
    }

    // ------------------------------------------------------------------
    // Profile resolution: tag-driven selection
    // ------------------------------------------------------------------

    #[test]
    fn include_filter_requires_every_tag() {
        let (_dir, repo_root) = temp_repo();
        let yaml = r#"
checks:
  - id: a
    match: ["**/*.ts"]
    cmd: "eslint {files}"
    scope: files
    tags: [lint]
  - id: b
    match: ["**/*.ts"]
    cmd: "eslint {files}"
    scope: files
    tags: [lint, typescript]

profiles:
  quick:
    tags:
      include: [lint, typescript]
"#;
        let config = load_config_from_str(&repo_root, yaml).unwrap();
        let resolved = resolve_profile(&config, "quick").unwrap();
        let ids: Vec<&str> = resolved.checks.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, vec!["b"]);
    }

    #[test]
    fn empty_include_matches_all_not_excluded() {
        let (_dir, repo_root) = temp_repo();
        let yaml = r#"
checks:
  - id: a
    match: ["**/*.ts"]
    cmd: "eslint {files}"
    scope: files
    tags: [lint]
  - id: b
    match: ["**/*.ts"]
    cmd: "eslint {files}"
    scope: files
    tags: [slow]

profiles:
  quick:
    tags:
      exclude: [slow]
"#;
        let config = load_config_from_str(&repo_root, yaml).unwrap();
        let resolved = resolve_profile(&config, "quick").unwrap();
        let ids: Vec<&str> = resolved.checks.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, vec!["a"]);
    }

    #[test]
    fn exclude_removes_matching_check() {
        let (_dir, repo_root) = temp_repo();
        let yaml = r#"
checks:
  - id: a
    match: ["**/*.ts"]
    cmd: "eslint {files}"
    scope: files
    tags: [lint, slow]

profiles:
  quick:
    tags:
      include: [lint]
      exclude: [slow]
"#;
        let config = load_config_from_str(&repo_root, yaml).unwrap();
        let resolved = resolve_profile(&config, "quick").unwrap();
        assert!(resolved.checks.is_empty());
    }

    #[test]
    fn include_profiles_unions_resolved_sets() {
        let (_dir, repo_root) = temp_repo();
        let yaml = r#"
checks:
  - id: a
    match: ["**/*.ts"]
    cmd: "eslint {files}"
    scope: files
    tags: [lint]
  - id: b
    match: ["**/*.ts"]
    cmd: "eslint {files}"
    scope: files
    tags: [build]
  - id: c
    match: ["**/*.ts"]
    cmd: "eslint {files}"
    scope: files
    tags: [test]

profiles:
  full:
    tags:
      include: [lint, build]
  ci:
    include_profiles: [full]
    additional_checks: [c]
"#;
        let config = load_config_from_str(&repo_root, yaml).unwrap();
        let resolved = resolve_profile(&config, "ci").unwrap();
        let ids: Vec<&str> = resolved.checks.iter().map(|c| c.id.as_str()).collect();
        assert!(ids.contains(&"a"));
        assert!(ids.contains(&"b"));
        assert!(ids.contains(&"c"));
    }

    #[test]
    fn additional_checks_adds_check_bypassing_tags() {
        let (_dir, repo_root) = temp_repo();
        let yaml = r#"
checks:
  - id: lint
    match: ["**/*.ts"]
    cmd: "eslint {files}"
    scope: files
    tags: [lint]
  - id: rust-test
    match: ["**/*.rs"]
    cmd: "cargo test"
    scope: project
    tags: [test]

profiles:
  quick:
    tags:
      include: [lint]
    additional_checks: [rust-test]
"#;
        let config = load_config_from_str(&repo_root, yaml).unwrap();
        let resolved = resolve_profile(&config, "quick").unwrap();
        let ids: Vec<&str> = resolved.checks.iter().map(|c| c.id.as_str()).collect();
        assert!(ids.contains(&"lint"));
        assert!(ids.contains(&"rust-test"));
    }

    #[test]
    fn excluded_checks_removes_from_resolved_set() {
        let (_dir, repo_root) = temp_repo();
        let yaml = r#"
checks:
  - id: a
    match: ["**/*.ts"]
    cmd: "eslint {files}"
    scope: files
    tags: [lint]
  - id: b
    match: ["**/*.ts"]
    cmd: "eslint {files}"
    scope: files
    tags: [lint]
  - id: c
    match: ["**/*.ts"]
    cmd: "eslint {files}"
    scope: files
    tags: [lint]

profiles:
  quick:
    tags:
      include: [lint]
    excluded_checks: [b]
"#;
        let config = load_config_from_str(&repo_root, yaml).unwrap();
        let resolved = resolve_profile(&config, "quick").unwrap();
        let ids: Vec<&str> = resolved.checks.iter().map(|c| c.id.as_str()).collect();
        assert!(ids.contains(&"a"));
        assert!(!ids.contains(&"b"));
        assert!(ids.contains(&"c"));
    }

    #[test]
    fn include_profiles_cycle_rejected() {
        let (_dir, repo_root) = temp_repo();
        let yaml = r#"
checks:
  - id: a
    match: ["**/*.ts"]
    cmd: "eslint {files}"
    scope: files

profiles:
  a:
    include_profiles: [b]
  b:
    include_profiles: [a]
"#;
        let config = load_config_from_str(&repo_root, yaml).unwrap();
        let err = resolve_profile(&config, "a").unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("cycle detected"), "msg was: {msg}");
    }

    #[test]
    fn profile_level_cache_false_disables_caching() {
        let (_dir, repo_root) = temp_repo();
        let yaml = r#"
checks:
  - id: a
    match: ["**/*.ts"]
    cmd: "eslint {files}"
    scope: files

profiles:
  ci:
    tags:
      include: []
    cache: false
"#;
        let config = load_config_from_str(&repo_root, yaml).unwrap();
        let resolved = resolve_profile(&config, "ci").unwrap();
        assert!(!resolved.cache);
    }

    #[test]
    fn scope_override_carried_through() {
        let (_dir, repo_root) = temp_repo();
        let yaml = r#"
checks:
  - id: a
    match: ["**/*.ts"]
    cmd: "eslint {files}"
    scope: files

profiles:
  pre-commit:
    tags:
      include: []
    scope_override: staged
"#;
        let config = load_config_from_str(&repo_root, yaml).unwrap();
        let resolved = resolve_profile(&config, "pre-commit").unwrap();
        assert_eq!(resolved.scope_override, Some("staged".to_string()));
    }

    // ------------------------------------------------------------------
    // Config hash
    // ------------------------------------------------------------------

    #[test]
    fn hash_is_stable_and_changes_with_content() {
        let (_dir, repo_root) = temp_repo();
        let yaml1 = r#"
checks:
  - id: a
    match: ["**/*.ts"]
    cmd: "eslint {files}"
    scope: files
"#;
        let yaml2 = r#"
checks:
  - id: a
    match: ["**/*.ts"]
    cmd: "eslint {files}"
    scope: files

profiles:
  quick:
    tags:
      include: []
"#;

        let config1 = load_config_from_str(&repo_root, yaml1).unwrap();
        let config2 = load_config_from_str(&repo_root, yaml2).unwrap();
        assert_ne!(config1.hash, config2.hash);

        // Re-loading identical YAML should give identical hash
        let config1b = load_config_from_str(&repo_root, yaml1).unwrap();
        assert_eq!(config1.hash, config1b.hash);
    }

    #[test]
    fn whitespace_does_not_change_hash() {
        let (_dir, repo_root) = temp_repo();
        let yaml1 = r#"
checks:
  - id: a
    match: ["**/*.ts"]
    cmd: "eslint {files}"
    scope: files
"#;
        let yaml2 = r#"
checks:
  - id: a
    match:
    - "**/*.ts"
    cmd: "eslint {files}"
    scope: files
"#;

        let config1 = load_config_from_str(&repo_root, yaml1).unwrap();
        let config2 = load_config_from_str(&repo_root, yaml2).unwrap();
        // Wait, these actually deserialize to the same value but re-serialize differently?
        // The hash is canonical yaml re-serialization, so the roundtrip produces canonical form.
        // These are semantically identical and should serialize to the same canonical YAML.
        assert_eq!(config1.hash, config2.hash);
    }

    #[test]
    fn hash_is_stable_regardless_of_profile_declaration_order() {
        // Regression pin: `RawConfig.profiles` is a BTreeMap so canonical YAML
        // re-serialization is deterministic. If someone reverts to HashMap (or
        // adds a HashMap field elsewhere in RawConfig), profile keys serialize
        // in hash-iteration order and config_hash drifts between runs — which
        // silently breaks cache lookups (see crates/cli e2e
        // `cache_hit_second_run_shows_cached_in_plan`).
        let (_dir, repo_root) = temp_repo();
        let yaml_qs = r#"
checks:
  - id: a
    match: ["**/*.ts"]
    cmd: "eslint {files}"
    scope: files
    tags: [lint]

profiles:
  quick:
    tags:
      include: [lint]
  standard:
    tags:
      include: [lint]
"#;
        let yaml_sq = r#"
checks:
  - id: a
    match: ["**/*.ts"]
    cmd: "eslint {files}"
    scope: files
    tags: [lint]

profiles:
  standard:
    tags:
      include: [lint]
  quick:
    tags:
      include: [lint]
"#;

        let c1 = load_config_from_str(&repo_root, yaml_qs).unwrap();
        let c2 = load_config_from_str(&repo_root, yaml_sq).unwrap();
        assert_eq!(
            c1.hash, c2.hash,
            "config_hash must be stable across profile declaration order"
        );
    }

    #[test]
    fn explicit_checks_bypasses_tag_filter() {
        let (_dir, repo_root) = temp_repo();
        let yaml = r#"
checks:
  - id: a
    match: ["**/*.ts"]
    cmd: "eslint {files}"
    scope: files
    tags: [lint]
  - id: b
    match: ["**/*.rs"]
    cmd: "cargo clippy"
    scope: project
    tags: [build]

profiles:
  explicit:
    checks: [a, b]
"#;
        let config = load_config_from_str(&repo_root, yaml).unwrap();
        let resolved = resolve_profile(&config, "explicit").unwrap();
        let ids: Vec<&str> = resolved.checks.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids.len(), 2);
        assert!(ids.contains(&"a"));
        assert!(ids.contains(&"b"));
    }

    // ------------------------------------------------------------------
    // Order preservation: resolved checks order should be deterministic
    // ------------------------------------------------------------------

    #[test]
    fn resolved_checks_are_sorted() {
        let (_dir, repo_root) = temp_repo();
        let yaml = r#"
checks:
  - id: charlie
    match: ["**/*.ts"]
    cmd: "eslint {files}"
    scope: files
    tags: [a]
  - id: alpha
    match: ["**/*.ts"]
    cmd: "eslint {files}"
    scope: files
    tags: [a]
  - id: bravo
    match: ["**/*.ts"]
    cmd: "eslint {files}"
    scope: files
    tags: [a]

profiles:
  quick:
    tags:
      include: [a]
"#;
        let config = load_config_from_str(&repo_root, yaml).unwrap();
        let resolved = resolve_profile(&config, "quick").unwrap();
        let ids: Vec<&str> = resolved.checks.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, vec!["alpha", "bravo", "charlie"]);
    }
}
