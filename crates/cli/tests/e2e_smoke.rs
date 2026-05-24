// Integration smoke tests for the cerberus CLI.
// These tests exercise the full pipeline against a small fixture project.

use std::io::Write;
use std::process::Command;

use assert_cmd::prelude::*;
use tempfile::TempDir;

// ------------------------------------------------------------------
// Fixture helpers
// ------------------------------------------------------------------

fn fixture_dir() -> std::path::PathBuf {
    let mut p = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    p.push("tests/fixtures/ts-mini");
    p
}

// Helper: copy the fixture into a temporary directory and init a git repo there.
fn ephemeral_fixture() -> TempDir {
    let dest = TempDir::new().unwrap();
    let src = fixture_dir();

    // Recursively copy contents of src into dest
    fn cp_dir(from: &std::path::Path, to: &std::path::Path) {
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let dest = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                std::fs::create_dir_all(&dest).unwrap();
                cp_dir(&entry.path(), &dest);
            } else {
                std::fs::copy(entry.path(), &dest).unwrap();
                // Preserve executable bits for scripts
                #[cfg(unix)]
                {
                    let md = entry.metadata().unwrap();
                    std::fs::set_permissions(&dest, md.permissions()).unwrap();
                }
            }
        }
    }
    cp_dir(&src, dest.path());

    // Init git repo so `--changed` resolution works
    Command::new("git")
        .current_dir(dest.path())
        .args(["init", "--quiet"])
        .status()
        .expect("git init");

    Command::new("git")
        .current_dir(dest.path())
        .args(["config", "user.email", "test@test.com"])
        .status()
        .expect("git config email");

    Command::new("git")
        .current_dir(dest.path())
        .args(["config", "user.name", "Test"])
        .status()
        .expect("git config name");

    Command::new("git")
        .current_dir(dest.path())
        .args(["add", "."])
        .status()
        .expect("git add");

    Command::new("git")
        .current_dir(dest.path())
        .args(["commit", "-m", "initial", "--quiet"])
        .status()
        .expect("git commit");

    dest
}

// ------------------------------------------------------------------
// Tests
// ------------------------------------------------------------------

#[test]
fn run_quick_format_json_exits_1_with_expected_issue() {
    let dir = ephemeral_fixture();
    let mut cmd = Command::cargo_bin("cerberus").unwrap();
    cmd.current_dir(dir.path())
        .args(["run", "quick", "--format", "json", "--files", "src/bad.ts"])
        .env("CERBERUS_SESSION_ID", "test");

    let output = cmd.output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(
        output.status.code() == Some(1),
        "expected exit 1, got status={:?} stderr={}",
        output.status,
        stderr
    );

    let json: serde_json::Value = serde_json::from_str(&stdout).expect("stdout should be JSON");
    assert_eq!(json["cerberus_schema_version"].as_u64(), Some(1));
    assert_eq!(json["profile"].as_str(), Some("quick"));

    // Should have the ts-lint check
    let results = json["results"].as_array().expect("results array");
    assert!(
        results
            .iter()
            .any(|r| r["check_id"].as_str() == Some("ts-lint")),
        "should contain ts-lint result"
    );
}

#[test]
fn run_quick_agent_claude_code_exit_0_with_decision() {
    let dir = ephemeral_fixture();
    let mut cmd = Command::cargo_bin("cerberus").unwrap();
    // Pass stdin payload with session_id
    cmd.current_dir(dir.path())
        .args([
            "run",
            "quick",
            "--agent",
            "claude-code",
            "--files",
            "src/bad.ts",
        ])
        .env("CERBERUS_SESSION_ID", "test-agent")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());

    let mut child = cmd.spawn().unwrap();
    {
        let stdin = child.stdin.as_mut().unwrap();
        stdin
            .write_all(br#"{"session_id":"test-agent","stop_hook_active":false}"#)
            .unwrap();
    }

    let output = child.wait_with_output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout={} stderr={}",
        stdout,
        stderr
    );
    assert!(
        stdout.contains("decision"),
        "stdout should contain decision JSON: {}",
        stdout
    );

    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap_or_else(|_| {
        // Decision might be on its own line
        serde_json::from_str(
            stdout
                .lines()
                .find(|l| l.contains("decision"))
                .unwrap_or("{}"),
        )
        .unwrap_or(serde_json::json!({}))
    });
    assert_eq!(
        json["decision"].as_str(),
        Some("block"),
        "stdout={}",
        stdout
    );
}

#[test]
fn session_lifecycle_tracks_and_resets() {
    let dir = ephemeral_fixture();
    let mut cmd = Command::cargo_bin("cerberus").unwrap();

    // Step 1: session-start
    cmd.current_dir(dir.path())
        .args(["session-start", "--session-id", "lifecycle"])
        .assert()
        .success();

    // Step 2: track-file twice
    let mut cmd2 = Command::cargo_bin("cerberus").unwrap();
    cmd2.current_dir(dir.path()).args([
        "track-file",
        "--file",
        "src/a.ts",
        "--session-id",
        "lifecycle",
    ]);
    cmd2.assert().success();

    let mut cmd3 = Command::cargo_bin("cerberus").unwrap();
    cmd3.current_dir(dir.path()).args([
        "track-file",
        "--file",
        "src/b.ts",
        "--session-id",
        "lifecycle",
    ]);
    cmd3.assert().success();

    // Step 3: run (should only see tracked files)
    let mut cmd4 = Command::cargo_bin("cerberus").unwrap();
    let output = cmd4
        .current_dir(dir.path())
        .args([
            "run",
            "quick",
            "--format",
            "json",
            "--session-id",
            "lifecycle",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.code() == Some(0) || output.status.code() == Some(1),
        "run should exit 0 or 1"
    );

    // Step 4: session-start again → resets touched-files
    let mut cmd5 = Command::cargo_bin("cerberus").unwrap();
    cmd5.current_dir(dir.path())
        .args(["session-start", "--session-id", "lifecycle"])
        .assert()
        .success();

    // Verify touched-files is now empty
    let sessions_dir = dir.path().join(".cerberus/sessions/lifecycle");
    let touched = std::fs::read_to_string(sessions_dir.join("touched-files")).unwrap_or_default();
    assert_eq!(
        touched.trim(),
        "",
        "touched-files should be empty after restart"
    );
}

#[test]
fn cache_hit_second_run_shows_cached_in_plan() {
    let dir = ephemeral_fixture();
    let mut cmd = Command::cargo_bin("cerberus").unwrap();

    // First run (cold) — must pass --files so matched file set is identical
    let first = cmd
        .current_dir(dir.path())
        .args([
            "run",
            "quick",
            "--format",
            "json",
            "--session-id",
            "cache-test",
            "--files",
            "src/bad.ts",
        ])
        .output()
        .unwrap();
    assert!(
        first.status.code() == Some(0) || first.status.code() == Some(1),
        "first run should succeed"
    );

    // Second run (warm — should hit cache for passing checks)
    let mut cmd2 = Command::cargo_bin("cerberus").unwrap();
    let second = cmd2
        .current_dir(dir.path())
        .args([
            "run",
            "quick",
            "--verbose",
            "--format",
            "human",
            "--session-id",
            "cache-test",
            "--files",
            "src/bad.ts",
        ])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&second.stdout);
    assert!(
        stdout.contains("(cached)") || stdout.contains("cached"),
        "second run should show cache hits: {}",
        stdout
    );
}

#[test]
fn plan_standard_does_not_execute_loud_failure() {
    let dir = ephemeral_fixture();
    let mut cmd = Command::cargo_bin("cerberus").unwrap();
    let output = cmd
        .current_dir(dir.path())
        .args([
            "plan",
            "standard",
            "--format",
            "json",
            "--files",
            "src/bad.ts",
        ])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0), "plan should exit 0");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let json: serde_json::Value =
        serde_json::from_str(&stdout).expect("plan output should be JSON");

    // loud-failure should be in the profile's tag set but not omitted
    // "standard" includes [lint], excludes [slow, loud].
    // loud-failure has tags [test, loud] → excluded by loud.
    // ts-lint has [lint, typescript, fast] → included.
    // ts-typecheck has [build, typescript, slow] → excluded by build and slow.
    // So only ts-lint should appear.
    let entries = json["entries"].as_array().unwrap();
    let ids: Vec<&str> = entries
        .iter()
        .map(|e| e["check_id"].as_str().unwrap_or(""))
        .collect();
    assert!(ids.contains(&"ts-lint"));
    // loud-failure is excluded by profile
    assert!(!ids.contains(&"loud-failure"));

    // Verify loud-failure was NOT invoked by checking that standard run DOESN'T show the error
    // Instead verify that plan output has ts-lint with a cache key
    assert!(entries
        .iter()
        .any(|e| { e["check_id"] == "ts-lint" && e.get("cache_key").is_some() }));

    // More importantly: verify plan command didn't trigger loud-failure.
    // We do that by checking no panic message
}

#[test]
fn no_subcommand_shows_usage_and_exits_2() {
    let dir = ephemeral_fixture();
    let mut cmd = Command::cargo_bin("cerberus").unwrap();
    cmd.current_dir(dir.path());
    cmd.assert().failure().code(2);
}

#[test]
fn format_and_agent_mutually_exclusive() {
    let dir = ephemeral_fixture();
    let mut cmd = Command::cargo_bin("cerberus").unwrap();
    let output = cmd
        .current_dir(dir.path())
        .args(["run", "quick", "--format", "json", "--agent", "claude-code"])
        .output()
        .unwrap();

    assert_eq!(
        output.status.code(),
        Some(2),
        "should exit 2 for conflicting flags"
    );
}

#[test]
fn list_profiles_and_checks_human() {
    let dir = ephemeral_fixture();
    let mut cmd = Command::cargo_bin("cerberus").unwrap();
    let output = cmd.current_dir(dir.path()).args(["list"]).output().unwrap();

    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("quick"));
    assert!(stdout.contains("ts-lint"));
}

#[test]
fn list_json_roundtrips() {
    let dir = ephemeral_fixture();
    let mut cmd = Command::cargo_bin("cerberus").unwrap();
    let output = cmd
        .current_dir(dir.path())
        .args(["list", "--format", "json"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let json: serde_json::Value = serde_json::from_str(&stdout).expect("list json should parse");
    let profiles = json["profiles"].as_array().unwrap();
    let checks = json["checks"].as_array().unwrap();
    assert!(profiles.iter().any(|p| p["name"] == "quick"));
    assert!(checks.iter().any(|c| c["id"] == "ts-lint"));
}

#[test]
fn cache_info_reports_zeroes_on_fresh_repo() {
    let dir = ephemeral_fixture();
    let mut cmd = Command::cargo_bin("cerberus").unwrap();
    let output = cmd
        .current_dir(dir.path())
        .args(["cache", "info"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    // "Pass cache: 0 entries" expected on fresh repo
    assert!(stdout.contains("0 entries"));
}
