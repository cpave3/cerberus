// cerberus-cache — hash-based cache with pass-global / fail-per-session split

use std::fs::OpenOptions;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use cerberus_core::{CheckRunResult, Status};

// ------------------------------------------------------------------
// Public types
// ------------------------------------------------------------------

/// Whether cache is active for this run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CachePolicy {
    /// Read cache and write results.
    Enabled,
    /// Skip reads and do not write.
    Disabled,
}

/// Summary returned by [`Cache::info`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CacheInfo {
    pub pass: CacheBucketInfo,
    pub sessions: Vec<SessionCacheInfo>,
}

/// Statistics for one cache bucket.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CacheBucketInfo {
    pub entries: usize,
    pub total_bytes: u64,
}

/// Per-session fail-cache statistics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionCacheInfo {
    pub session_id: String,
    pub info: CacheBucketInfo,
}

/// Result of [`Cache::clear`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CacheClearResult {
    pub pass_entries_removed: usize,
    pub session_entries_removed: usize,
}

// ------------------------------------------------------------------
// Cache
// ------------------------------------------------------------------

/// Pass-global / fail-per-session cache.
#[derive(Debug, Clone)]
pub struct Cache {
    pass_dir: PathBuf,
    fail_dir: PathBuf,
    policy: CachePolicy,
    max_entries: usize,
}

impl Cache {
    /// Create a new cache handle.
    ///
    /// `cache_dir` is the global pass-cache directory (e.g. `.cerberus/cache`).
    /// `sessions_dir` is the sessions root (e.g. `.cerberus/sessions`).
    /// `session_id` names the active session for fail-cache reads/writes.
    pub fn new(
        cache_dir: impl Into<PathBuf>,
        sessions_dir: impl Into<PathBuf>,
        session_id: &str,
        policy: CachePolicy,
        max_entries: usize,
    ) -> Self {
        let pass_dir = cache_dir.into();
        let fail_dir = sessions_dir.into().join(session_id).join("cache");
        Self {
            pass_dir,
            fail_dir,
            policy,
            max_entries,
        }
    }

    /// Convenience: create with default 10_000 max entries.
    pub fn with_default_max(
        cache_dir: impl Into<PathBuf>,
        sessions_dir: impl Into<PathBuf>,
        session_id: &str,
        policy: CachePolicy,
    ) -> Self {
        Self::new(cache_dir, sessions_dir, session_id, policy, 10_000)
    }

    // ------------------------------------------------------------------
    // Lookup
    // ------------------------------------------------------------------

    /// Look up a cache entry.
    ///
    /// Order: pass cache first, then session fail cache. On a hit,
    /// `cached` is set to `true` and the file modification time is
    /// updated.
    pub fn lookup(&self, key: &str) -> Option<CheckRunResult> {
        if self.policy == CachePolicy::Disabled {
            return None;
        }

        let pass_path = self.pass_dir.join(format!("{key}.json"));
        if let Some(mut result) = read_cache_file(&pass_path) {
            let _ = touch_mtime(&pass_path);
            result.cached = true;
            return Some(result);
        }

        let fail_path = self.fail_dir.join(format!("{key}.json"));
        if let Some(mut result) = read_cache_file(&fail_path) {
            let _ = touch_mtime(&fail_path);
            result.cached = true;
            return Some(result);
        }

        None
    }

    // ------------------------------------------------------------------
    // Store
    // ------------------------------------------------------------------

    /// Write a `CheckRunResult` into the appropriate cache.
    ///
    /// * `Passed` → pass cache.
    /// * `Failed` → fail cache (per-session).
    /// * Anything else (Skipped / TimedOut / Error) → no-op.
    ///
    /// Writes are atomic (tmp + rename) and followed by LRU pruning
    /// when the pass-cache size exceeds `max_entries`.
    pub fn store(&self, key: &str, result: &CheckRunResult) -> io::Result<()> {
        if self.policy == CachePolicy::Disabled {
            return Ok(());
        }

        let target_dir = match result.status {
            Status::Passed => &self.pass_dir,
            Status::Failed => &self.fail_dir,
            _ => return Ok(()),
        };

        std::fs::create_dir_all(target_dir)?;

        let path = target_dir.join(format!("{key}.json"));
        atomic_write_json(&path, result)?;

        if matches!(result.status, Status::Passed) {
            prune_pass_cache(&self.pass_dir, self.max_entries)?;
        }

        Ok(())
    }

    // ------------------------------------------------------------------
    // Clear
    // ------------------------------------------------------------------

    /// Remove every entry from the pass cache and every session's fail
    /// cache while preserving non-cache session files
    /// (`session-start`, `touched-files`, `stop-iterations`).
    pub fn clear(&self) -> io::Result<CacheClearResult> {
        let pass_entries_removed = remove_all_entries_in_dir(&self.pass_dir)?;

        let sessions_root = self.fail_dir.parent().and_then(|p| p.parent());
        let mut session_entries_removed = 0usize;

        if let Some(root) = sessions_root {
            for entry in std::fs::read_dir(root)? {
                let entry = entry?;
                let session_cache = entry.path().join("cache");
                if session_cache.is_dir() {
                    session_entries_removed += remove_all_entries_in_dir(&session_cache)?;
                }
            }
        }

        Ok(CacheClearResult {
            pass_entries_removed,
            session_entries_removed,
        })
    }

    // ------------------------------------------------------------------
    // Info
    // ------------------------------------------------------------------

    /// Gather entry counts and sizes for the pass cache and every
    /// session's fail cache.
    pub fn info(&self) -> io::Result<CacheInfo> {
        let pass = gather_bucket_info(&self.pass_dir)?;

        let sessions_root = self.fail_dir.parent().and_then(|p| p.parent());
        let mut sessions = Vec::new();

        if let Some(root) = sessions_root {
            if root.is_dir() {
                for entry in std::fs::read_dir(root)? {
                    let entry = entry?;
                    if entry.file_type()?.is_dir() {
                        let session_id = entry.file_name().to_string_lossy().into_owned();
                        let info = gather_bucket_info(&entry.path().join("cache"))?;
                        sessions.push(SessionCacheInfo { session_id, info });
                    }
                }
            }
        }

        sessions.sort_by(|a, b| a.session_id.cmp(&b.session_id));

        Ok(CacheInfo { pass, sessions })
    }
}

// ------------------------------------------------------------------
// Key computation
// ------------------------------------------------------------------

/// Compute a cache key from file contents, the command string, and the
/// config hash.
///
/// The key is the SHA-256 hex digest of:
///   concat( sorted file content digests (32 bytes each)
///         ‖ cmd.as_bytes()
///         ‖ config_hash.as_bytes() )
///
/// `files` are sorted lexicographically by path; each file's content
/// is hashed with SHA-256.
pub fn compute_cache_key(files: &[PathBuf], cmd: &str, config_hash: &str) -> String {
    let mut sorted = files.to_vec();
    sorted.sort();

    let mut hasher = Sha256::new();
    for path in &sorted {
        let file_digest = hash_file_contents(path);
        hasher.update(&file_digest);
    }
    hasher.update(cmd.as_bytes());
    hasher.update(config_hash.as_bytes());

    hex::encode(&hasher.finalize())
}

fn hash_file_contents(path: &Path) -> Vec<u8> {
    let mut file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(_) => return vec![0u8; 32],
    };
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 8192];
    loop {
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => hasher.update(&buf[..n]),
            Err(_) => break,
        }
    }
    hasher.finalize().to_vec()
}

// ------------------------------------------------------------------
// Helpers
// ------------------------------------------------------------------

fn read_cache_file(path: &Path) -> Option<CheckRunResult> {
    if !path.is_file() {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn atomic_write_json(path: &Path, value: &CheckRunResult) -> io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    let json = serde_json::to_vec_pretty(value)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    std::fs::write(&tmp, json)?;
    std::fs::rename(&tmp, path)
}

fn touch_mtime(path: &Path) -> io::Result<()> {
    let f = OpenOptions::new().write(true).open(path)?;
    let times = std::fs::FileTimes::new().set_modified(SystemTime::now());
    f.set_times(times)
}

/// Remove every file under `dir` (non-recursively). Returns the count
/// of removed files.
fn remove_all_entries_in_dir(dir: &Path) -> io::Result<usize> {
    if !dir.is_dir() {
        return Ok(0);
    }
    let mut count = 0usize;
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            std::fs::remove_file(entry.path())?;
            count += 1;
        }
    }
    Ok(count)
}

fn gather_bucket_info(dir: &Path) -> io::Result<CacheBucketInfo> {
    if !dir.is_dir() {
        return Ok(CacheBucketInfo {
            entries: 0,
            total_bytes: 0,
        });
    }
    let mut entries = 0usize;
    let mut total_bytes = 0u64;
    for item in std::fs::read_dir(dir)? {
        let item = match item {
            Ok(e) => e,
            Err(_) => continue,
        };
        let ft = match item.file_type() {
            Ok(t) => t,
            Err(_) => continue,
        };
        if ft.is_file() {
            entries += 1;
            total_bytes += item.metadata().map(|m| m.len()).unwrap_or(0);
        }
    }
    Ok(CacheBucketInfo {
        entries,
        total_bytes,
    })
}

fn prune_pass_cache(pass_dir: &Path, max_entries: usize) -> io::Result<()> {
    if !pass_dir.is_dir() {
        return Ok(());
    }

    let mut files: Vec<(PathBuf, SystemTime)> = Vec::new();
    for entry in std::fs::read_dir(pass_dir)? {
        let entry = entry?;
        let ft = entry.file_type()?;
        if !ft.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".json") {
            continue;
        }
        let mtime = entry
            .metadata()?
            .modified()
            .unwrap_or(SystemTime::UNIX_EPOCH);
        files.push((entry.path(), mtime));
    }

    if files.len() <= max_entries {
        return Ok(());
    }

    files.sort_by(|a, b| a.1.cmp(&b.1));
    let to_remove = files.len() - max_entries;
    for (path, _) in files.into_iter().take(to_remove) {
        let _ = std::fs::remove_file(&path);
    }

    Ok(())
}

// ------------------------------------------------------------------
// Hex encoding (no-dep, inline, constant-time-ish)
// ------------------------------------------------------------------

mod hex {
    const HEX: &[u8; 16] = b"0123456789abcdef";

    pub fn encode(bytes: &[u8]) -> String {
        let mut out = vec![0u8; bytes.len() * 2];
        for (i, &b) in bytes.iter().enumerate() {
            out[i * 2] = HEX[(b >> 4) as usize];
            out[i * 2 + 1] = HEX[(b & 0x0f) as usize];
        }
        // SAFETY: hex digits are valid UTF-8
        unsafe { String::from_utf8_unchecked(out) }
    }
}

// ==================================================================
// Tests
// ==================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use tempfile::TempDir;

    fn make_result(status: Status) -> CheckRunResult {
        CheckRunResult {
            check_id: "test-check".into(),
            profile: "quick".into(),
            status,
            skip_reason: None,
            duration_ms: 42,
            files_checked: vec![PathBuf::from("src/main.rs")],
            issues: vec![],
            raw_stdout: "stdout".into(),
            raw_stderr: "stderr".into(),
            cached: false,
        }
    }

    #[test]
    fn cache_key_same_inputs_same_key() {
        let tmp = TempDir::new().unwrap();
        let a = tmp.path().join("a.txt");
        let b = tmp.path().join("b.txt");
        fs::write(&a, "alpha").unwrap();
        fs::write(&b, "beta").unwrap();

        let files = vec![a.clone(), b.clone()];
        let key1 = compute_cache_key(&files, "echo hello", "cfg123");
        let key2 = compute_cache_key(&files, "echo hello", "cfg123");
        assert_eq!(key1, key2);
        assert_eq!(key1.len(), 64);
    }

    #[test]
    fn cache_key_different_cmd_different_key() {
        let tmp = TempDir::new().unwrap();
        let a = tmp.path().join("a.txt");
        fs::write(&a, "alpha").unwrap();

        let files = vec![a];
        let key1 = compute_cache_key(&files, "echo hello", "cfg");
        let key2 = compute_cache_key(&files, "echo world", "cfg");
        assert_ne!(key1, key2);
    }

    #[test]
    fn cache_key_different_config_different_key() {
        let tmp = TempDir::new().unwrap();
        let a = tmp.path().join("a.txt");
        fs::write(&a, "alpha").unwrap();

        let files = vec![a];
        let key1 = compute_cache_key(&files, "echo hello", "cfg1");
        let key2 = compute_cache_key(&files, "echo hello", "cfg2");
        assert_ne!(key1, key2);
    }

    #[test]
    fn cache_key_order_independent() {
        let tmp = TempDir::new().unwrap();
        let a = tmp.path().join("a.txt");
        let b = tmp.path().join("b.txt");
        fs::write(&a, "alpha").unwrap();
        fs::write(&b, "beta").unwrap();

        let key_ab = compute_cache_key(&[a.clone(), b.clone()], "cmd", "cfg");
        let key_ba = compute_cache_key(&[b, a], "cmd", "cfg");
        assert_eq!(key_ab, key_ba);
    }

    #[test]
    fn cache_key_different_content_different_key() {
        let tmp = TempDir::new().unwrap();
        let a = tmp.path().join("a.txt");
        let b = tmp.path().join("b.txt");
        fs::write(&a, "alpha").unwrap();
        fs::write(&b, "beta").unwrap();

        let key1 = compute_cache_key(&[a.clone(), b.clone()], "cmd", "cfg");
        fs::write(&a, "ALPHA").unwrap();
        let key2 = compute_cache_key(&[a, b], "cmd", "cfg");
        assert_ne!(key1, key2);
    }

    #[test]
    fn pass_cache_shared_across_sessions() {
        let tmp = TempDir::new().unwrap();
        let cache_dir = tmp.path().join("cache");
        let sessions_dir = tmp.path().join("sessions");

        let cache_a = Cache::new(
            &cache_dir,
            &sessions_dir,
            "sess-a",
            CachePolicy::Enabled,
            100,
        );
        let cache_b = Cache::new(
            &cache_dir,
            &sessions_dir,
            "sess-b",
            CachePolicy::Enabled,
            100,
        );

        let key = "abc123";
        let result = make_result(Status::Passed);

        cache_a.store(key, &result).unwrap();
        let hit = cache_b.lookup(key);
        assert!(hit.is_some());
        assert!(hit.unwrap().cached);
    }

    #[test]
    fn fail_cache_not_shared_across_sessions() {
        let tmp = TempDir::new().unwrap();
        let cache_dir = tmp.path().join("cache");
        let sessions_dir = tmp.path().join("sessions");

        let cache_a = Cache::new(
            &cache_dir,
            &sessions_dir,
            "sess-a",
            CachePolicy::Enabled,
            100,
        );
        let cache_b = Cache::new(
            &cache_dir,
            &sessions_dir,
            "sess-b",
            CachePolicy::Enabled,
            100,
        );

        let key = "def456";
        let result = make_result(Status::Failed);

        cache_a.store(key, &result).unwrap();
        assert!(cache_b.lookup(key).is_none());
    }

    #[test]
    fn pass_cache_beats_fail_cache() {
        let tmp = TempDir::new().unwrap();
        let cache_dir = tmp.path().join("cache");
        let sessions_dir = tmp.path().join("sessions");

        let cache = Cache::new(&cache_dir, &sessions_dir, "sess", CachePolicy::Enabled, 100);

        let key = "overlap";
        let pass_result = make_result(Status::Passed);
        let mut fail_result = make_result(Status::Failed);
        fail_result.raw_stdout = "fail-stdout".into();

        cache.store(key, &fail_result).unwrap();
        cache.store(key, &pass_result).unwrap();

        let hit = cache.lookup(key).unwrap();
        assert_eq!(hit.status, Status::Passed);
    }

    #[test]
    fn skipped_not_cached() {
        let tmp = TempDir::new().unwrap();
        let cache_dir = tmp.path().join("cache");
        let sessions_dir = tmp.path().join("sessions");

        let cache = Cache::new(&cache_dir, &sessions_dir, "sess", CachePolicy::Enabled, 100);
        let key = "skip-me";
        let result = make_result(Status::Skipped);

        cache.store(key, &result).unwrap();
        assert!(cache.lookup(key).is_none());
        assert!(!cache_dir.join(format!("{key}.json")).exists());
    }

    #[test]
    fn timed_out_not_cached() {
        let tmp = TempDir::new().unwrap();
        let cache_dir = tmp.path().join("cache");
        let sessions_dir = tmp.path().join("sessions");

        let cache = Cache::new(&cache_dir, &sessions_dir, "sess", CachePolicy::Enabled, 100);
        let key = "timeout-me";
        let result = make_result(Status::TimedOut);

        cache.store(key, &result).unwrap();
        assert!(cache.lookup(key).is_none());
    }

    #[test]
    fn error_not_cached() {
        let tmp = TempDir::new().unwrap();
        let cache_dir = tmp.path().join("cache");
        let sessions_dir = tmp.path().join("sessions");

        let cache = Cache::new(&cache_dir, &sessions_dir, "sess", CachePolicy::Enabled, 100);
        let key = "error-me";
        let result = make_result(Status::Error);

        cache.store(key, &result).unwrap();
        assert!(cache.lookup(key).is_none());
    }

    #[test]
    fn no_cache_disables_read_and_write() {
        let tmp = TempDir::new().unwrap();
        let cache_dir = tmp.path().join("cache");
        let sessions_dir = tmp.path().join("sessions");

        let cache = Cache::new(
            &cache_dir,
            &sessions_dir,
            "sess",
            CachePolicy::Disabled,
            100,
        );
        let key = "no-cache";
        let result = make_result(Status::Passed);

        cache.store(key, &result).unwrap();
        assert!(cache.lookup(key).is_none());
        assert!(!cache_dir.join(format!("{key}.json")).exists());
    }

    #[test]
    fn clear_removes_entries_preserves_session_files() {
        let tmp = TempDir::new().unwrap();
        let cache_dir = tmp.path().join("cache");
        let sessions_dir = tmp.path().join("sessions");
        let sess = sessions_dir.join("sess-a");
        fs::create_dir_all(&sess).unwrap();

        // Session state files that must survive clear
        fs::write(sess.join("session-start"), "start").unwrap();
        fs::write(sess.join("touched-files"), "tf").unwrap();
        fs::write(sess.join("stop-iterations"), "0").unwrap();

        let cache = Cache::new(
            &cache_dir,
            &sessions_dir,
            "sess-a",
            CachePolicy::Enabled,
            100,
        );
        let pass = make_result(Status::Passed);
        let fail = make_result(Status::Failed);

        cache.store("k1", &pass).unwrap();
        cache.store("k2", &fail).unwrap();

        let result = cache.clear().unwrap();
        assert_eq!(result.pass_entries_removed, 1);
        assert_eq!(result.session_entries_removed, 1);

        assert!(sess.join("session-start").exists());
        assert!(sess.join("touched-files").exists());
        assert!(sess.join("stop-iterations").exists());
        assert!(!cache_dir.join("k1.json").exists());
        assert!(!sess.join("cache").join("k2.json").exists());
    }

    #[test]
    fn info_reports_counts_and_bytes() {
        let tmp = TempDir::new().unwrap();
        let cache_dir = tmp.path().join("cache");
        let sessions_dir = tmp.path().join("sessions");
        let sess_a = sessions_dir.join("sess-a");
        let sess_b = sessions_dir.join("sess-b");
        fs::create_dir_all(&sess_a).unwrap();
        fs::create_dir_all(&sess_b).unwrap();

        let cache = Cache::new(
            &cache_dir,
            &sessions_dir,
            "sess-a",
            CachePolicy::Enabled,
            100,
        );

        let pass = make_result(Status::Passed);
        cache.store("p1", &pass).unwrap();
        cache.store("p2", &pass).unwrap();

        // Write a fail entry into sess-a
        let fail_a = make_result(Status::Failed);
        cache.store("f_a", &fail_a).unwrap();

        // Write a fail entry into sess-b
        let cache_b = Cache::new(
            &cache_dir,
            &sessions_dir,
            "sess-b",
            CachePolicy::Enabled,
            100,
        );
        let fail_b = make_result(Status::Failed);
        cache_b.store("f_b", &fail_b).unwrap();

        let info = cache.info().unwrap();
        assert_eq!(info.pass.entries, 2);
        assert!(info.pass.total_bytes > 0);

        let sess_map: std::collections::HashMap<_, _> = info
            .sessions
            .into_iter()
            .map(|s| (s.session_id, s.info))
            .collect();

        assert_eq!(sess_map.get("sess-a").unwrap().entries, 1);
        assert_eq!(sess_map.get("sess-b").unwrap().entries, 1);
    }

    #[test]
    fn lru_prunes_oldest() {
        let tmp = TempDir::new().unwrap();
        let cache_dir = tmp.path().join("cache");
        let sessions_dir = tmp.path().join("sessions");

        let cache = Cache::new(&cache_dir, &sessions_dir, "sess", CachePolicy::Enabled, 3);
        let pass = make_result(Status::Passed);

        // Write 4 entries (exceeds max 3)
        cache.store("oldest", &pass).unwrap();
        cache.store("mid1", &pass).unwrap();
        cache.store("mid2", &pass).unwrap();
        cache.store("newest", &pass).unwrap();

        let info = cache.info().unwrap();
        assert_eq!(info.pass.entries, 3);
        // "oldest" should have been evicted
        assert!(!cache_dir.join("oldest.json").exists());
    }

    #[test]
    fn cache_hit_sets_cached_flag() {
        let tmp = TempDir::new().unwrap();
        let cache_dir = tmp.path().join("cache");
        let sessions_dir = tmp.path().join("sessions");

        let cache = Cache::new(&cache_dir, &sessions_dir, "sess", CachePolicy::Enabled, 100);
        let key = "flag-test";
        let mut result = make_result(Status::Passed);
        result.cached = false;

        cache.store(key, &result).unwrap();
        let hit = cache.lookup(key).unwrap();
        assert!(hit.cached);
    }

    #[test]
    fn stored_result_roundtrips_intact() {
        let tmp = TempDir::new().unwrap();
        let cache_dir = tmp.path().join("cache");
        let sessions_dir = tmp.path().join("sessions");

        let cache = Cache::new(&cache_dir, &sessions_dir, "sess", CachePolicy::Enabled, 100);
        let key = "roundtrip";
        let result = CheckRunResult {
            check_id: "my-check".into(),
            profile: "standard".into(),
            status: Status::Failed,
            skip_reason: None,
            duration_ms: 1234,
            files_checked: vec![PathBuf::from("src/a.rs"), PathBuf::from("src/b.rs")],
            issues: vec![cerberus_core::Issue {
                file: PathBuf::from("src/a.rs"),
                line: Some(10),
                col: Some(5),
                severity: cerberus_core::Severity::Error,
                message: "oops".into(),
                rule: Some("E001".into()),
                fixable: true,
            }],
            raw_stdout: "some stdout".into(),
            raw_stderr: "some stderr".into(),
            cached: false,
        };

        cache.store(key, &result).unwrap();
        let hit = cache.lookup(key).unwrap();

        let mut expected = result.clone();
        expected.cached = true; // lookup sets this flag
        assert_eq!(hit, expected);
    }
}
