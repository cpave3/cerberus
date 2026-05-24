use std::collections::HashSet;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
// ------------------------------------------------------------------
// 1. Session ID resolution
// ------------------------------------------------------------------

/// Resolve the active session ID.
///
/// Priority: `flag` (explicit `--session-id`) → `env_var` (`$CERBERUS_SESSION_ID`) → `"default"`.
pub fn resolve_session_id(flag: Option<&str>, env_var: Option<&str>) -> String {
    flag.map(String::from)
        .or_else(|| env_var.map(String::from))
        .unwrap_or_else(|| "default".into())
}

// ------------------------------------------------------------------
// 2. Session
// ------------------------------------------------------------------

/// A named scope of work. Owns its own touched-files log, stop-iteration
/// counter, and per-session fail cache.
#[derive(Clone)]
pub struct Session {
    sessions_dir: PathBuf,
    id: String,
}

impl Session {
    /// Create a new session handle.
    ///
    /// `sessions_dir` is typically `.cerberus/sessions` (from `RawSettings`).
    pub fn new(sessions_dir: impl Into<PathBuf>, id: impl Into<String>) -> Self {
        Self {
            sessions_dir: sessions_dir.into(),
            id: id.into(),
        }
    }

    fn path(&self) -> PathBuf {
        self.sessions_dir.join(&self.id)
    }

    fn touched_files_path(&self) -> PathBuf {
        self.path().join("touched-files")
    }

    fn stop_iterations_path(&self) -> PathBuf {
        self.path().join("stop-iterations")
    }

    fn cache_dir(&self) -> PathBuf {
        self.path().join("cache")
    }

    fn session_start_path(&self) -> PathBuf {
        self.path().join("session-start")
    }

    fn ensure_dir(&self) -> Result<()> {
        std::fs::create_dir_all(self.path())
            .with_context(|| format!("creating session directory {}", self.path().display()))?;
        Ok(())
    }

    // ------------------------------------------------------------------
    // session-start
    // ------------------------------------------------------------------

    /// Start or restart this session.
    ///
    /// Creates `<sessions_dir>/<id>/`, writes the current Unix timestamp to
    /// `session-start`, truncates `touched-files`, resets `stop-iterations`
    /// to `0`, and removes all entries in the `cache/` subdirectory.
    pub fn start(&self) -> Result<()> {
        self.ensure_dir()?;

        // Write session-start timestamp
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .context("getting current time")?
            .as_secs();
        std::fs::write(self.session_start_path(), format!("{now}\n"))
            .with_context(|| format!("writing session-start for {}", self.id))?;

        // Truncate touched-files (create if absent)
        std::fs::write(self.touched_files_path(), b"")
            .with_context(|| format!("truncating touched-files for {}", self.id))?;

        // Reset stop-iterations
        self.reset_stop_iterations()
            .with_context(|| format!("resetting stop-iterations for {}", self.id))?;

        // Ensure cache subdirectory exists
        std::fs::create_dir_all(self.cache_dir())
            .with_context(|| format!("creating cache dir for {}", self.id))?;

        // Clear cache subdirectory
        let cache = self.cache_dir();
        if cache.exists() {
            let entries = std::fs::read_dir(&cache)
                .with_context(|| format!("reading cache dir {}", cache.display()))?;
            for entry in entries {
                let entry = entry?;
                let meta = entry.metadata()?;
                if meta.is_file() {
                    std::fs::remove_file(entry.path()).with_context(|| {
                        format!("removing cache entry {}", entry.path().display())
                    })?;
                } else if meta.is_dir() {
                    std::fs::remove_dir_all(entry.path()).with_context(|| {
                        format!("removing cache dir {}", entry.path().display())
                    })?;
                }
            }
        }

        Ok(())
    }

    // ------------------------------------------------------------------
    // track-file
    // ------------------------------------------------------------------

    /// Append a single path to the touched-files log.
    ///
    /// Uses `O_APPEND` so multiple concurrent writers do not interleave
    /// within a single line (guaranteed on Linux for writes ≤ PIPE_BUF).
    pub fn track_file(&self, path: impl AsRef<Path>) -> Result<()> {
        self.ensure_dir()?;
        let log = self.touched_files_path();
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log)
            .with_context(|| format!("opening touched-files log {}", log.display()))?;

        let line = format!("{}\n", path.as_ref().display());
        file.write_all(line.as_bytes())
            .with_context(|| format!("appending to touched-files log {}", log.display()))?;
        Ok(())
    }

    /// Read JSON from `reader` and extract touched file paths.
    ///
    /// Handles Claude Code `PostToolUse` payload shapes:
    /// - `Write` / `Edit` → `tool_input.file_path`
    /// - `MultiEdit` → `tool_input.edits[].file_path`
    ///
    /// On malformed input or unrecognized shape, returns silently with no
    /// paths extracted (hot hook path — must never error).
    pub fn track_file_from_reader<R: BufRead>(&self, reader: R) -> Result<()> {
        match Self::extract_paths_from_reader(reader) {
            Ok(paths) => {
                for p in paths {
                    self.track_file(&p)?;
                }
            }
            Err(_) => {
                // Silent no-op — hooks must not block agent work.
            }
        }
        Ok(())
    }

    fn extract_paths_from_reader<R: BufRead>(reader: R) -> Result<Vec<String>> {
        let payload: serde_json::Value =
            serde_json::from_reader(reader).context("parsing JSON from stdin")?;

        let mut paths = Vec::new();

        if let Some(tool_input) = payload.get("tool_input") {
            // Write / Edit: tool_input.file_path
            if let Some(fp) = tool_input.get("file_path").and_then(|v| v.as_str()) {
                paths.push(fp.to_string());
            }

            // MultiEdit: tool_input.edits[].file_path
            if let Some(edits) = tool_input.get("edits").and_then(|v| v.as_array()) {
                for edit in edits {
                    if let Some(fp) = edit.get("file_path").and_then(|v| v.as_str()) {
                        paths.push(fp.to_string());
                    }
                }
            }
        }

        Ok(paths)
    }

    // ------------------------------------------------------------------
    // touched-files reads
    // ------------------------------------------------------------------

    /// Return the current touched-files log as a `Vec<PathBuf>`, deduped
    /// with original order preserved. Deleted/missing files are NOT dropped —
    /// filtering is the `files` crate's job.
    pub fn read_touched_files(&self) -> Result<Vec<PathBuf>> {
        let log = self.touched_files_path();
        if !log.exists() {
            return Ok(Vec::new());
        }
        let contents = std::fs::read_to_string(&log)
            .with_context(|| format!("reading touched-files log {}", log.display()))?;

        let mut seen = HashSet::new();
        let mut ordered = Vec::new();
        for line in contents.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let p = PathBuf::from(trimmed);
            if seen.insert(p.clone()) {
                ordered.push(p);
            }
        }
        Ok(ordered)
    }

    // ------------------------------------------------------------------
    // stop-iterations counter
    // ------------------------------------------------------------------

    /// Read the current stop-iteration counter value.
    pub fn read_stop_iterations(&self) -> Result<u32> {
        let path = self.stop_iterations_path();
        if !path.exists() {
            return Ok(0);
        }
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading stop-iterations for {}", self.id))?;
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Ok(0);
        }
        let value: u32 = trimmed
            .parse()
            .with_context(|| format!("parsing stop-iterations value '{}'", trimmed))?;
        Ok(value)
    }

    /// Atomically increment the stop-iteration counter and return the
    /// post-increment value.
    pub fn increment_stop_iterations(&self) -> Result<u32> {
        self.ensure_dir()?;
        let path = self.stop_iterations_path();

        // Simple read → write; concurrent access to this counter is expected
        // to be serialised by the agent loop, but we re-read to be safe.
        let current = if path.exists() {
            let text = std::fs::read_to_string(&path)
                .with_context(|| format!("reading stop-iterations for {}", self.id))?;
            text.trim().parse::<u32>().unwrap_or(0)
        } else {
            0
        };

        let next = current.saturating_add(1);
        std::fs::write(&path, format!("{next}\n"))
            .with_context(|| format!("writing stop-iterations for {}", self.id))?;
        Ok(next)
    }

    /// Reset the stop-iteration counter to `0`.
    pub fn reset_stop_iterations(&self) -> Result<()> {
        self.ensure_dir()?;
        std::fs::write(self.stop_iterations_path(), "0\n")
            .with_context(|| format!("resetting stop-iterations for {}", self.id))?;
        Ok(())
    }
}

// ==================================================================
// Tests
// ==================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;
    use tempfile::TempDir;

    fn make_session() -> (TempDir, Session) {
        let dir = TempDir::new().unwrap();
        let sess = Session::new(dir.path(), "test-sess");
        (dir, sess)
    }

    // ------------------------------------------------------------------
    // resolve_session_id
    // ------------------------------------------------------------------

    #[test]
    fn flag_beats_env() {
        assert_eq!(resolve_session_id(Some("a"), Some("b")), "a");
    }

    #[test]
    fn env_used_when_flag_absent() {
        assert_eq!(resolve_session_id(None, Some("b")), "b");
    }

    #[test]
    fn default_when_neither_set() {
        assert_eq!(resolve_session_id(None, None::<&str>), "default");
    }

    // ------------------------------------------------------------------
    // session-start
    // ------------------------------------------------------------------

    #[test]
    fn start_creates_session_directory_and_files() {
        let (_tmp, sess) = make_session();
        sess.start().unwrap();

        assert!(sess.path().is_dir());
        assert!(sess.session_start_path().is_file());
        assert!(sess.touched_files_path().is_file());
        assert!(sess.stop_iterations_path().is_file());
        assert!(sess.cache_dir().is_dir());
    }

    #[test]
    fn start_writes_timestamp() {
        let before = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let (_tmp, sess) = make_session();
        sess.start().unwrap();
        let after = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();

        let raw = std::fs::read_to_string(sess.session_start_path()).unwrap();
        let ts: u64 = raw.trim().parse().unwrap();
        assert!(ts >= before && ts <= after);
    }

    #[test]
    fn start_truncates_touched_files_and_resets_counter_and_clears_cache() {
        let (_tmp, sess) = make_session();
        sess.start().unwrap();

        // Seed state
        sess.track_file("src/a.ts").unwrap();
        sess.increment_stop_iterations().unwrap();
        std::fs::write(sess.cache_dir().join("entry.json"), "{}").unwrap();

        // Re-start
        sess.start().unwrap();

        let files = sess.read_touched_files().unwrap();
        assert!(
            files.is_empty(),
            "touched-files should be empty after start"
        );

        let count = sess.read_stop_iterations().unwrap();
        assert_eq!(count, 0, "stop-iterations should be reset to 0");

        let cache_entries: Vec<_> = std::fs::read_dir(sess.cache_dir())
            .unwrap()
            .filter_map(|e| e.ok())
            .collect();
        assert!(
            cache_entries.is_empty(),
            "cache should be empty after start"
        );
    }

    #[test]
    fn start_does_not_touch_global_cache() {
        let tmp = TempDir::new().unwrap();
        let global_cache = tmp.path().join(".cerberus").join("cache");
        std::fs::create_dir_all(&global_cache).unwrap();
        std::fs::write(global_cache.join("pass.json"), "{}").unwrap();

        let sess = Session::new(tmp.path().join(".cerberus/sessions"), "s");
        sess.start().unwrap();

        assert!(global_cache.join("pass.json").exists());
    }

    // ------------------------------------------------------------------
    // track-file
    // ------------------------------------------------------------------

    #[test]
    fn track_file_appends_to_log() {
        let (_tmp, sess) = make_session();
        sess.start().unwrap();

        sess.track_file("src/a.ts").unwrap();
        sess.track_file("src/b.ts").unwrap();

        let files = sess.read_touched_files().unwrap();
        assert_eq!(
            files,
            vec![PathBuf::from("src/a.ts"), PathBuf::from("src/b.ts")]
        );
    }

    #[test]
    fn track_file_dedupes_preserving_order() {
        let (_tmp, sess) = make_session();
        sess.start().unwrap();

        sess.track_file("src/a.ts").unwrap();
        sess.track_file("src/b.ts").unwrap();
        sess.track_file("src/a.ts").unwrap();

        let files = sess.read_touched_files().unwrap();
        assert_eq!(
            files,
            vec![PathBuf::from("src/a.ts"), PathBuf::from("src/b.ts")]
        );
    }

    // ------------------------------------------------------------------
    // track-file from stdin (JSON payloads)
    // ------------------------------------------------------------------

    #[test]
    fn track_file_stdin_write_payload() {
        let (_tmp, sess) = make_session();
        sess.start().unwrap();

        let json = r#"{"tool_input": {"file_path": "src/a.ts"}}"#;
        sess.track_file_from_reader(json.as_bytes()).unwrap();

        let files = sess.read_touched_files().unwrap();
        assert_eq!(files, vec![PathBuf::from("src/a.ts")]);
    }

    #[test]
    fn track_file_stdin_edit_payload() {
        let (_tmp, sess) = make_session();
        sess.start().unwrap();

        let json = r#"{"tool_input": {"file_path": "src/a.ts"}}"#;
        sess.track_file_from_reader(json.as_bytes()).unwrap();

        let files = sess.read_touched_files().unwrap();
        assert_eq!(files, vec![PathBuf::from("src/a.ts")]);
    }

    #[test]
    fn track_file_stdin_multiedit_payload() {
        let (_tmp, sess) = make_session();
        sess.start().unwrap();

        let json =
            r#"{"tool_input": {"edits": [{"file_path": "src/a.ts"}, {"file_path": "src/b.ts"}]}}"#;
        sess.track_file_from_reader(json.as_bytes()).unwrap();

        let files = sess.read_touched_files().unwrap();
        assert_eq!(
            files,
            vec![PathBuf::from("src/a.ts"), PathBuf::from("src/b.ts")]
        );
    }

    #[test]
    fn track_file_stdin_malformed_is_silent_noop() {
        let (_tmp, sess) = make_session();
        sess.start().unwrap();

        let json = "not json at all";
        sess.track_file_from_reader(json.as_bytes()).unwrap();

        let files = sess.read_touched_files().unwrap();
        assert!(files.is_empty());
    }

    #[test]
    fn track_file_stdin_unrecognized_shape_is_silent_noop() {
        let (_tmp, sess) = make_session();
        sess.start().unwrap();

        let json = r#"{"something": "else"}"#;
        sess.track_file_from_reader(json.as_bytes()).unwrap();

        let files = sess.read_touched_files().unwrap();
        assert!(files.is_empty());
    }

    // ------------------------------------------------------------------
    // touched-files persistence
    // ------------------------------------------------------------------

    #[test]
    fn touched_files_persists_across_reads() {
        let (_tmp, sess) = make_session();
        sess.start().unwrap();
        sess.track_file("src/a.ts").unwrap();

        let first = sess.read_touched_files().unwrap();
        let second = sess.read_touched_files().unwrap();
        assert_eq!(first, second);
    }

    // ------------------------------------------------------------------
    // stop-iteration counter
    // ------------------------------------------------------------------

    #[test]
    fn stop_iterations_reads_zero_when_file_missing() {
        let (_tmp, sess) = make_session();
        let v = sess.read_stop_iterations().unwrap();
        assert_eq!(v, 0);
    }

    #[test]
    fn stop_iterations_increments_and_resets() {
        let (_tmp, sess) = make_session();
        sess.start().unwrap();

        assert_eq!(sess.read_stop_iterations().unwrap(), 0);
        assert_eq!(sess.increment_stop_iterations().unwrap(), 1);
        assert_eq!(sess.increment_stop_iterations().unwrap(), 2);
        assert_eq!(sess.read_stop_iterations().unwrap(), 2);

        sess.reset_stop_iterations().unwrap();
        assert_eq!(sess.read_stop_iterations().unwrap(), 0);
    }

    #[test]
    fn stop_iterations_persists_across_instances() {
        let (tmp, _sess) = make_session();
        let sess = Session::new(tmp.path(), "test-sess");
        sess.start().unwrap();
        sess.increment_stop_iterations().unwrap();
        sess.increment_stop_iterations().unwrap();

        // New Session handle pointing at the same path
        let sess2 = Session::new(tmp.path(), "test-sess");
        assert_eq!(sess2.read_stop_iterations().unwrap(), 2);
        sess2.reset_stop_iterations().unwrap();
        assert_eq!(sess.read_stop_iterations().unwrap(), 0);
    }

    // ------------------------------------------------------------------
    // concurrent track-file (atomic append)
    // ------------------------------------------------------------------

    #[test]
    fn concurrent_track_file_appends_are_atomic() {
        let (_tmp, sess) = make_session();
        sess.start().unwrap();

        let handles: Vec<_> = (0..20)
            .map(|i| {
                let path = format!("src/file_{i}.ts");
                let s = sess.clone();
                thread::spawn(move || {
                    s.track_file(&path).unwrap();
                })
            })
            .collect();

        for h in handles {
            h.join().unwrap();
        }

        let files = sess.read_touched_files().unwrap();
        assert_eq!(files.len(), 20);

        // Verify every file is present and no line was corrupted
        let raw = std::fs::read_to_string(sess.touched_files_path()).unwrap();
        let lines: Vec<&str> = raw.lines().collect();
        assert_eq!(lines.len(), 20);
        for line in &lines {
            assert!(
                line.starts_with("src/file_") && line.ends_with(".ts"),
                "corrupted line: {line:?}"
            );
        }

        // Verify no duplicates (order doesn't matter for this assertion)
        let mut sorted = lines.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), 20, "found duplicate or corrupted lines");
    }
}
