// cerberus-files — affected-files resolution (git, session log, explicit)

use std::path::{Path, PathBuf};

use cerberus_core::{Check, Scope};
use git2::{Delta, Repository};
use thiserror::Error;

// ------------------------------------------------------------------
// Errors
// ------------------------------------------------------------------

#[derive(Debug, Error)]
pub enum FilesError {
    #[error("not inside a git repository")]
    NotARepo,
    #[error("git error: {0}")]
    Git(git2::Error),
    #[error("invalid scope override '{0}': expected 'staged' or 'changed'")]
    InvalidScopeOverride(String),
}

impl From<git2::Error> for FilesError {
    fn from(e: git2::Error) -> Self {
        if e.code() == git2::ErrorCode::NotFound {
            FilesError::NotARepo
        } else {
            FilesError::Git(e)
        }
    }
}

// ------------------------------------------------------------------
// CLI flag representation
// ------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CliFlag {
    Staged,
    Changed,
}

// ------------------------------------------------------------------
// Priority resolution
// ------------------------------------------------------------------

/// Resolve the affected file set following the strict priority order.
///
/// 1. `explicit_files` — always wins, even if empty.
/// 2. `scope_override` — profile setting (`"staged"` or `"changed"`).
/// 3. `cli_flag` — `--staged` or `--changed`.
/// 4. `session_files` — non-empty touched-files log.
/// 5. Default → `--changed`.
///
/// Git operations are run with CWD set to the discovered repository root.
/// Deleted files are **not** dropped by this function — call
/// [`drop_deleted`] after resolution if desired.
pub fn resolve(
    start_dir: &Path,
    explicit_files: Option<Vec<PathBuf>>,
    scope_override: Option<&str>,
    cli_flag: Option<CliFlag>,
    session_files: Vec<PathBuf>,
) -> Result<Vec<PathBuf>, FilesError> {
    // 1. Explicit files always win
    if let Some(files) = explicit_files {
        return Ok(files);
    }

    // 2. Profile scope override (first non-empty source)
    if let Some(override_val) = scope_override {
        let files = resolve_git(start_dir, override_val)?;
        if !files.is_empty() {
            return Ok(files);
        }
    }

    // 3. CLI flag (first non-empty source)
    if let Some(flag) = cli_flag {
        let files = match flag {
            CliFlag::Changed => git_changed(start_dir)?,
            CliFlag::Staged => git_staged(start_dir)?,
        };
        if !files.is_empty() {
            return Ok(files);
        }
    }

    // 4. Session touched-files log (non-empty)
    if !session_files.is_empty() {
        return Ok(session_files);
    }

    // 5. Default: --changed
    git_changed(start_dir).map_err(Into::into)
}

fn resolve_git(start_dir: &Path, scope: &str) -> Result<Vec<PathBuf>, FilesError> {
    match scope {
        "staged" => git_staged(start_dir),
        "changed" => git_changed(start_dir),
        other => Err(FilesError::InvalidScopeOverride(other.to_string())),
    }
}

fn open_repo(start_dir: &Path) -> Result<Repository, FilesError> {
    Repository::discover(start_dir).map_err(Into::into)
}

fn git_changed(start_dir: &Path) -> Result<Vec<PathBuf>, FilesError> {
    let repo = open_repo(start_dir)?;
    let head = repo.head()?.peel_to_tree()?;
    let diff = repo.diff_tree_to_workdir_with_index(Some(&head), None)?;
    Ok(collect_non_deleted_paths(&diff)?)
}

fn git_staged(start_dir: &Path) -> Result<Vec<PathBuf>, FilesError> {
    let repo = open_repo(start_dir)?;
    let head = repo.head()?.peel_to_tree()?;
    let diff = repo.diff_tree_to_index(Some(&head), None, None)?;
    Ok(collect_non_deleted_paths(&diff)?)
}

fn collect_non_deleted_paths(diff: &git2::Diff) -> Result<Vec<PathBuf>, git2::Error> {
    let mut files = Vec::new();
    diff.foreach(
        &mut |delta, _| {
            if delta.status() != Delta::Deleted {
                // For non-deleted deltas the relevant path is in new_file.
                if let Some(path) = delta.new_file().path() {
                    files.push(path.to_path_buf());
                }
            }
            true
        },
        None,
        None,
        None,
    )?;
    Ok(files)
}

/// Drop files that no longer exist on disk.
pub fn drop_deleted(files: &[PathBuf]) -> Vec<PathBuf> {
    files.iter().filter(|p| p.exists()).cloned().collect()
}

// ------------------------------------------------------------------
// Glob filtering
// ------------------------------------------------------------------

/// Build a single [`globset::GlobSet`] that matches any pattern declared by
/// any of the supplied checks.
pub fn build_combined_globset(checks: &[Check]) -> globset::GlobSet {
    let mut builder = globset::GlobSetBuilder::new();
    for check in checks {
        for pattern in &check.match_patterns {
            if let Ok(glob) = globset::Glob::new(pattern) {
                builder.add(glob);
            }
        }
    }
    builder.build().unwrap_or_else(|_| globset::GlobSet::empty())
}

/// Retain only files that match at least one check's globs.
pub fn filter_by_check_globs(files: &[PathBuf], checks: &[Check]) -> Vec<PathBuf> {
    let combined = build_combined_globset(checks);
    files
        .iter()
        .filter(|p| combined.is_match(p))
        .cloned()
        .collect()
}

// ------------------------------------------------------------------
// Per-check matching
// ------------------------------------------------------------------

/// Result of matching a resolved file set against a single check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PerCheckMatch {
    /// For `files` scope: the subset of resolved files matching this check.
    pub files_in_scope: Vec<PathBuf>,
    /// For `project` scope: `true` if at least one resolved file matches.
    pub applicable: bool,
    /// If the check should be skipped, the reason.
    pub skip_reason: Option<String>,
}

/// Match a resolved file set against a single check.
///
/// * `files` scope → returns the subset of resolved files that match the
///   check's globs. If empty a skip reason is populated.
/// * `project` scope → returns an applicability boolean. If no resolved file
///   matches the check's globs a skip reason is populated.
pub fn match_per_check(resolved_files: &[PathBuf], check: &Check) -> PerCheckMatch {
    let check_globset = build_check_globset(check);

    match check.scope {
        Scope::Files => {
            let matched: Vec<PathBuf> = resolved_files
                .iter()
                .filter(|p| check_globset.is_match(p))
                .cloned()
                .collect();
            let skip_reason = if matched.is_empty() {
                Some("no matched files".to_string())
            } else {
                None
            };
            PerCheckMatch {
                files_in_scope: matched,
                applicable: true,
                skip_reason,
            }
        }
        Scope::Project => {
            let applicable = resolved_files.iter().any(|p| check_globset.is_match(p));
            let skip_reason = if !applicable {
                Some("project scope: no files match".to_string())
            } else {
                None
            };
            PerCheckMatch {
                files_in_scope: Vec::new(),
                applicable,
                skip_reason,
            }
        }
    }
}

/// Build a GlobSet from a single check's `match_patterns`.
pub fn build_check_globset(check: &Check) -> globset::GlobSet {
    let mut builder = globset::GlobSetBuilder::new();
    for pattern in &check.match_patterns {
        if let Ok(glob) = globset::Glob::new(pattern) {
            builder.add(glob);
        }
    }
    builder.build().unwrap_or_else(|_| globset::GlobSet::empty())
}

// ------------------------------------------------------------------
// Convenience helpers
// ------------------------------------------------------------------

/// Discover the repository root starting from `start_dir`.
pub fn discover_repo_root(start_dir: &Path) -> Result<PathBuf, FilesError> {
    let repo = open_repo(start_dir)?;
    Ok(repo
        .workdir()
        .unwrap_or(start_dir)
        .to_path_buf())
}

// ==================================================================
// Tests
// ==================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use git2::{IndexAddOption, Signature};
    use tempfile::TempDir;

    // ------------------------------------------------------------------
    // Git fixture helpers
    // ------------------------------------------------------------------

    fn make_repo() -> (TempDir, PathBuf, Repository) {
        let dir = TempDir::new().unwrap();
        let root = dir.path().to_path_buf();
        let repo = Repository::init(&root).unwrap();

        // Configure repo so commits work
        {
            let mut cfg = repo.config().unwrap();
            cfg.set_str("user.name", "Test").unwrap();
            cfg.set_str("user.email", "test@example.com").unwrap();
        }

        // Create an initial file and commit it
        fs::write(root.join("committed.txt"), "committed").unwrap();
        {
            let mut index = repo.index().unwrap();
            index
                .add_all(&["."], IndexAddOption::DEFAULT, None)
                .unwrap();
            index.write().unwrap();
        }
        let tree_id = repo.index().unwrap().write_tree().unwrap();
        {
            let tree = repo.find_tree(tree_id).unwrap();
            let sig = Signature::now("Test", "test@example.com").unwrap();
            repo.commit(Some("HEAD"), &sig, &sig, "initial", &tree, &[])
                .unwrap();
        }

        (dir, root, repo)
    }

    #[allow(dead_code)]
    fn add_and_commit(repo: &Repository, root: &Path, path: &str, content: &str) {
        let full = root.join(path);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&full, content).unwrap();
        {
            let mut index = repo.index().unwrap();
            index.add_path(Path::new(path)).unwrap();
            index.write().unwrap();
        }
        let tree_id = repo.index().unwrap().write_tree().unwrap();
        {
            let tree = repo.find_tree(tree_id).unwrap();
            let parent = repo.find_commit(repo.head().unwrap().target().unwrap()).unwrap();
            let sig = Signature::now("Test", "test@example.com").unwrap();
            repo.commit(Some("HEAD"), &sig, &sig, "commit", &tree, &[&parent])
                .unwrap();
        }
    }

    fn stage_file(repo: &Repository, path: &str) {
        let mut index = repo.index().unwrap();
        index.add_path(Path::new(path)).unwrap();
        index.write().unwrap();
    }

    // ------------------------------------------------------------------
    // Scenario: Explicit --files wins over every other source
    // ------------------------------------------------------------------

    #[test]
    fn explicit_files_wins_over_everything() {
        let (_dir, root, repo) = make_repo();
        // Create a staged change
        fs::write(root.join("staged.txt"), "staged").unwrap();
        stage_file(&repo, "staged.txt");

        let explicit = Some(vec![PathBuf::from("explicit.txt")]);
        let result = resolve(
            &root,
            explicit,
            Some("changed"),
            Some(CliFlag::Changed),
            vec![PathBuf::from("session.txt")],
        )
        .unwrap();

        assert_eq!(result, vec![PathBuf::from("explicit.txt")]);
    }

    #[test]
    fn explicit_files_empty_list_wins() {
        let (_dir, root, _repo) = make_repo();
        let explicit = Some(vec![]);
        let result = resolve(
            &root,
            explicit,
            Some("changed"),
            Some(CliFlag::Changed),
            vec![PathBuf::from("session.txt")],
        )
        .unwrap();

        assert!(result.is_empty());
    }

    // ------------------------------------------------------------------
    // Scenario: Profile scope_override beats CLI flag
    // ------------------------------------------------------------------

    #[test]
    fn profile_scope_override_beats_cli_flag() {
        let (_dir, root, repo) = make_repo();
        // Stage a file
        fs::write(root.join("staged.txt"), "staged").unwrap();
        stage_file(&repo, "staged.txt");
        // Create an unstaged file
        fs::write(root.join("unstaged.txt"), "unstaged").unwrap();

        // scope_override=staged should return only staged.txt
        let result = resolve(
            &root,
            None,
            Some("staged"),
            Some(CliFlag::Changed),
            vec![],
        )
        .unwrap();

        assert_eq!(result, vec![PathBuf::from("staged.txt")]);
    }

    // ------------------------------------------------------------------
    // Scenario: Session log used when no CLI flag and log is non-empty
    // ------------------------------------------------------------------

    #[test]
    fn session_log_used_when_no_flags() {
        let (_dir, root, _repo) = make_repo();
        let session_files = vec![
            PathBuf::from("a.ts"),
            PathBuf::from("b.ts"),
        ];

        let result = resolve(&root, None, None, None, session_files.clone()).unwrap();
        assert_eq!(result, session_files);
    }

    // ------------------------------------------------------------------
    // Scenario: Default --changed used when nothing else applies
    // ------------------------------------------------------------------

    #[test]
    fn default_changed_when_session_empty() {
        let (_dir, root, _repo) = make_repo();
        // committed.txt exists and was committed → no changes
        let result = resolve(&root, None, None, None, vec![]).unwrap();
        // Nothing was changed since the initial commit
        assert!(result.is_empty());
    }

    #[test]
    fn default_changed_finds_staged_and_workdir_changes() {
        let (_dir, root, repo) = make_repo();
        // committed.txt already exists and is tracked (created in make_repo)
        // Modify it on disk without staging → unstaged change
        fs::write(root.join("committed.txt"), "modified-unstaged").unwrap();

        // Modify again and stage → staged change (same file, staged wins)
        fs::write(root.join("committed.txt"), "modified-staged").unwrap();
        stage_file(&repo, "committed.txt");

        let result = resolve(&root, None, None, None, vec![]).unwrap();
        // staged + unstaged on same file → diff_tree_to_workdir_with_index shows it once
        assert_eq!(result, vec![PathBuf::from("committed.txt")]);
    }

    // ------------------------------------------------------------------
    // Scenario: Git errors surface as clear diagnostics
    // ------------------------------------------------------------------

    #[test]
    fn not_a_git_repo_errors() {
        let dir = TempDir::new().unwrap();
        let result = resolve(
            dir.path(),
            None,
            Some("changed"),
            None,
            vec![],
        );
        assert!(result.is_err());
        let msg = format!("{}", result.unwrap_err());
        assert!(msg.contains("not inside a git repository"), "msg: {msg}");
    }

    #[test]
    fn valid_git_repo_does_not_error() {
        let (_dir, root, _repo) = make_repo();
        let result = resolve(
            &root,
            None,
            Some("changed"),
            None,
            vec![],
        );
        assert!(result.is_ok());
    }

    // ------------------------------------------------------------------
    // Scenario: Deleted files are excluded from the set
    // ------------------------------------------------------------------

    #[test]
    fn deleted_files_excluded() {
        let (_dir, root, repo) = make_repo();
        // committed.txt is tracked; delete it without staging
        fs::remove_file(root.join("committed.txt")).unwrap();

        let changed = git_changed(&root).unwrap();
        // Should be empty because the only change is a deletion
        assert!(changed.is_empty(), "got: {:?}", changed);
    }

    #[test]
    fn deleted_files_excluded_staged_too() {
        let (_dir, root, repo) = make_repo();
        // committed.txt is tracked; stage its deletion
        fs::remove_file(root.join("committed.txt")).unwrap();
        {
            let mut index = repo.index().unwrap();
            index.remove_path(Path::new("committed.txt")).unwrap();
            index.write().unwrap();
        }

        let staged = git_staged(&root).unwrap();
        assert!(staged.is_empty(), "got: {:?}", staged);
    }

    // ------------------------------------------------------------------
    // Scenario: File not matching any glob is dropped
    // ------------------------------------------------------------------

    #[test]
    fn file_not_matching_any_glob_is_dropped() {
        let files = vec![
            PathBuf::from("notes.md"),
            PathBuf::from("src/main.ts"),
        ];
        let checks = vec![Check {
            id: "ts-lint".into(),
            match_patterns: vec!["**/*.ts".into()],
            cmd: "eslint {files}".into(),
            fix_cmd: None,
            scope: Scope::Files,
            output_format: None,
            tags: vec![],
            concurrency_group: None,
            working_dir: None,
            timeout_seconds: None,
        }];

        let filtered = filter_by_check_globs(&files, &checks);
        assert_eq!(filtered, vec![PathBuf::from("src/main.ts")]);
    }

    // ------------------------------------------------------------------
    // Scenario: file-scoped check with no matching files is skipped
    // ------------------------------------------------------------------

    #[test]
    fn file_scoped_no_match() {
        let resolved = vec![PathBuf::from("foo.go")];
        let check = Check {
            id: "ts-lint".into(),
            match_patterns: vec!["**/*.ts".into()],
            cmd: "eslint {files}".into(),
            fix_cmd: None,
            scope: Scope::Files,
            output_format: None,
            tags: vec![],
            concurrency_group: None,
            working_dir: None,
            timeout_seconds: None,
        };

        let result = match_per_check(&resolved, &check);
        assert!(result.files_in_scope.is_empty());
        assert_eq!(result.skip_reason, Some("no matched files".to_string()));
    }

    #[test]
    fn file_scoped_with_match() {
        let resolved = vec![PathBuf::from("foo.ts")];
        let check = Check {
            id: "ts-lint".into(),
            match_patterns: vec!["**/*.ts".into()],
            cmd: "eslint {files}".into(),
            fix_cmd: None,
            scope: Scope::Files,
            output_format: None,
            tags: vec![],
            concurrency_group: None,
            working_dir: None,
            timeout_seconds: None,
        };

        let result = match_per_check(&resolved, &check);
        assert_eq!(result.files_in_scope, vec![PathBuf::from("foo.ts")]);
        assert_eq!(result.skip_reason, None);
    }

    // ------------------------------------------------------------------
    // Scenario: project-scoped check with at least one matching file runs
    // ------------------------------------------------------------------

    #[test]
    fn project_scoped_with_match() {
        let resolved = vec![PathBuf::from("foo.ts")];
        let check = Check {
            id: "tsc".into(),
            match_patterns: vec!["**/*.ts".into()],
            cmd: "tsc --noEmit".into(),
            fix_cmd: None,
            scope: Scope::Project,
            output_format: None,
            tags: vec![],
            concurrency_group: None,
            working_dir: None,
            timeout_seconds: None,
        };

        let result = match_per_check(&resolved, &check);
        assert!(result.applicable);
        assert_eq!(result.skip_reason, None);
        assert!(result.files_in_scope.is_empty());
    }

    // ------------------------------------------------------------------
    // Scenario: project-scoped check with no matching files is skipped
    // ------------------------------------------------------------------

    #[test]
    fn project_scoped_no_match() {
        let resolved = vec![PathBuf::from("foo.rs")];
        let check = Check {
            id: "tsc".into(),
            match_patterns: vec!["**/*.ts".into()],
            cmd: "tsc --noEmit".into(),
            fix_cmd: None,
            scope: Scope::Project,
            output_format: None,
            tags: vec![],
            concurrency_group: None,
            working_dir: None,
            timeout_seconds: None,
        };

        let result = match_per_check(&resolved, &check);
        assert!(!result.applicable);
        assert_eq!(
            result.skip_reason,
            Some("project scope: no files match".to_string())
        );
    }

    // ------------------------------------------------------------------
    // drop_deleted
    // ------------------------------------------------------------------

    #[test]
    fn drop_deleted_removes_missing_files() {
        let tmp = TempDir::new().unwrap();
        let existing = tmp.path().join("exists.txt");
        fs::write(&existing, "hi").unwrap();
        let missing = tmp.path().join("gone.txt");

        let files = vec![existing.clone(), missing];
        let kept = drop_deleted(&files);
        assert_eq!(kept, vec![existing]);
    }

    // ------------------------------------------------------------------
    // discover_repo_root
    // ------------------------------------------------------------------

    #[test]
    fn discover_from_subdir() {
        let (_dir, root, _repo) = make_repo();
        let subdir = root.join("src").join("deep");
        fs::create_dir_all(&subdir).unwrap();
        let found = discover_repo_root(&subdir).unwrap();
        assert_eq!(found, root);
    }

    // ------------------------------------------------------------------
    // --staged vs --changed
    // ------------------------------------------------------------------

    #[test]
    fn staged_returns_only_staged_files() {
        let (_dir, root, repo) = make_repo();
        fs::write(root.join("staged.txt"), "staged").unwrap();
        stage_file(&repo, "staged.txt");
        fs::write(root.join("unstaged.txt"), "unstaged").unwrap();

        let result = git_staged(&root).unwrap();
        assert_eq!(result, vec![PathBuf::from("staged.txt")]);
    }

    #[test]
    fn changed_returns_staged_and_workdir_changes() {
        let (_dir, root, repo) = make_repo();
        // committed.txt is already tracked from the initial commit
        // Modify on disk → unstaged change
        fs::write(root.join("committed.txt"), "modified-unstaged").unwrap();
        stage_file(&repo, "committed.txt");

        let result = git_changed(&root).unwrap();
        assert_eq!(result, vec![PathBuf::from("committed.txt")]);
    }

    #[test]
    fn changed_does_not_include_untracked_files() {
        let (_dir, root, _repo) = make_repo();
        // Untracked file is NOT reported by git_changed
        fs::write(root.join("newfile.txt"), "new").unwrap();
        let result = git_changed(&root).unwrap();
        assert!(
            !result.contains(&PathBuf::from("newfile.txt")),
            "untracked files should not appear: {:?}",
            result
        );
    }

    #[test]
    fn invalid_scope_override_errors() {
        let (_dir, root, _repo) = make_repo();
        let err = resolve(&root, None, Some("bogus"), None, vec![]).unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("invalid scope override 'bogus'"), "msg: {msg}");
    }

    #[test]
    fn combined_globset_matches_any_check() {
        let checks = vec![
            Check {
                id: "a".into(),
                match_patterns: vec!["**/*.ts".into()],
                cmd: "cmd".into(),
                fix_cmd: None,
                scope: Scope::Files,
                output_format: None,
                tags: vec![],
                concurrency_group: None,
                working_dir: None,
                timeout_seconds: None,
            },
            Check {
                id: "b".into(),
                match_patterns: vec!["**/*.rs".into()],
                cmd: "cmd".into(),
                fix_cmd: None,
                scope: Scope::Files,
                output_format: None,
                tags: vec![],
                concurrency_group: None,
                working_dir: None,
                timeout_seconds: None,
            },
        ];

        let files = vec![
            PathBuf::from("a.ts"),
            PathBuf::from("b.rs"),
            PathBuf::from("c.md"),
        ];

        let filtered = filter_by_check_globs(&files, &checks);
        assert_eq!(
            filtered,
            vec![PathBuf::from("a.ts"), PathBuf::from("b.rs")]
        );
    }
}
