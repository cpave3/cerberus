// cerberus-cli — argument parsing, top-level orchestration

use std::collections::{HashMap, HashSet};
use std::io::{self, IsTerminal};
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::Result;
use cerberus_config::{load_config, resolve_profile, ResolvedProfile};
use cerberus_core::{Check, RawSettings, Status, CERBERUS_SCHEMA_VERSION};
use cerberus_files::{drop_deleted, filter_by_check_globs};
use cerberus_sessions::{resolve_session_id, Session};
use clap::{Parser, Subcommand, ValueEnum};
use serde::Serialize;

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

// ------------------------------------------------------------------
// Hook templates
// ------------------------------------------------------------------

const CLAUDE_CODE_SETTINGS_JSON: &str = r#"{
  "hooks": {
    "SessionStart": [
      {
        "matcher": "",
        "hooks": [
          { "type": "command", "command": "cerberus session-start" }
        ]
      }
    ],
    "PostToolUse": [
      {
        "matcher": "Write|Edit|MultiEdit",
        "hooks": [
          { "type": "command", "command": "cerberus track-file" }
        ]
      }
    ],
    "Stop": [
      {
        "matcher": "",
        "hooks": [
          {
            "type": "command",
            "command": "cerberus run standard --agent claude-code",
            "timeout": 300
          }
        ]
      }
    ]
  }
}"#;

const CHIMERA_POSTTOOLUSE_SCRIPT: &str = r#"#!/usr/bin/env bash
set -uo pipefail

# Cerberus file-tracker for Chimera PostToolUse events.
# 
# Silently exits if cerberus is not installed.
if ! command -v cerberus >/dev/null 2>&1; then
    exit 0
fi

# Pass the JSON payload on stdin to cerberus track-file.
cerberus track-file \
    --session-id "${CHIMERA_SESSION_ID:-default}" \
    2>/dev/null || true

exit 0
"#;

const CHIMERA_STOP_SCRIPT: &str = r#"#!/usr/bin/env bash
set -uo pipefail

# Cerberus quality gate for Chimera Stop events.
# Runs the cerberus standard profile against files touched in this session
# (or git-diff fallback). If any check fails, emits a JSON block decision
# so the agent retries instead of stopping.

# Allow through silently if cerberus is not installed.
if ! command -v cerberus >/dev/null 2>&1; then
    exit 0
fi

# Consume the JSON payload from stdin.
cat >/dev/null

# Run the gate against this session's tracked files.
# Falls back to git diff if no session log exists.
#
# Note: --agent claude-code is intentional. Chimera reuses the same
# block-decision JSON format that Claude Code uses. A dedicated chimera
# adapter would only be introduced if the transport contract diverges.
DECISION=$(cerberus run standard \
    --session-id "${CHIMERA_SESSION_ID:-default}" \
    --agent claude-code 2>/dev/null || true)

if [ -n "$DECISION" ]; then
    echo "$DECISION"
fi

exit 0
"#;

// ------------------------------------------------------------------
// CLI
// ------------------------------------------------------------------

#[derive(Parser, Debug)]
#[command(name = "cerberus")]
#[command(about = "Polyglot quality gate for AI coding agents")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Run a profile
    Run(RunArgs),
    /// Show execution plan for a profile
    Plan(PlanArgs),
    /// List profiles and checks
    List(ListArgs),
    /// Track a file in the current session
    #[command(name = "track-file")]
    TrackFile(TrackFileArgs),
    /// Start or reset a session
    #[command(name = "session-start")]
    SessionStart(SessionStartArgs),
    /// Cache management
    Cache(CacheArgs),
    /// Hook installation
    Hooks(HooksArgs),
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum, Debug)]
enum OutputFormat {
    Human,
    Json,
    Agent,
}

fn default_format() -> OutputFormat {
    if io::stdout().is_terminal() {
        OutputFormat::Human
    } else {
        OutputFormat::Json
    }
}

// ------------------------------------------------------------------
// Args shared between run/plan
// ------------------------------------------------------------------

#[derive(Parser, Debug)]
struct FileSelectArgs {
    /// Comma-separated file paths (or repeated)
    #[arg(long, value_name = "PATHS", value_delimiter = ',')]
    files: Option<Vec<PathBuf>>,
    /// Use changed files (HEAD diff ∪ index diff)
    #[arg(long, conflicts_with = "staged")]
    changed: bool,
    /// Use staged files only
    #[arg(long, conflicts_with = "changed")]
    staged: bool,
    /// Session identifier
    #[arg(long, value_name = "ID")]
    session_id: Option<String>,
    /// Filter to a single check
    #[arg(long, value_name = "ID")]
    check: Option<String>,
}

#[derive(Parser, Debug)]
struct RunArgs {
    profile: String,

    #[command(flatten)]
    select: FileSelectArgs,

    /// Agent adapter to use (e.g. claude-code)
    #[arg(long, value_name = "NAME", conflicts_with = "format")]
    agent: Option<String>,

    /// Output format
    #[arg(long, value_name = "FMT", conflicts_with = "agent")]
    format: Option<OutputFormat>,

    /// Disable cache look-ups and writes
    #[arg(long)]
    no_cache: bool,

    /// Run checks serially
    #[arg(long)]
    no_parallel: bool,

    /// Total timeout in seconds
    #[arg(long, value_name = "SECONDS")]
    timeout: Option<u64>,

    /// Verbose output
    #[arg(long)]
    verbose: bool,
}

#[derive(Parser, Debug)]
struct PlanArgs {
    profile: String,

    #[command(flatten)]
    select: FileSelectArgs,

    /// Output format
    #[arg(long, value_name = "FMT")]
    format: Option<OutputFormat>,

    /// Verbose output
    #[arg(long)]
    verbose: bool,
}

#[derive(Parser, Debug)]
struct ListArgs {
    /// Output format
    #[arg(long, value_name = "FMT")]
    format: Option<OutputFormat>,
}

#[derive(Parser, Debug)]
struct TrackFileArgs {
    /// File path to track
    #[arg(long, value_name = "PATH")]
    file: Option<PathBuf>,
    /// Session identifier
    #[arg(long, value_name = "ID")]
    session_id: Option<String>,
}

#[derive(Parser, Debug)]
struct SessionStartArgs {
    /// Session identifier
    #[arg(long, value_name = "ID")]
    session_id: Option<String>,
}

#[derive(Parser, Debug)]
struct HooksArgs {
    #[command(subcommand)]
    action: HookAction,
}

#[derive(Subcommand, Debug)]
enum HookAction {
    /// Install hook configuration for an AI tool
    Install(InstallHooksArgs),
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum, Debug)]
enum HookTool {
    #[value(name = "claude-code")]
    ClaudeCode,
    Chimera,
}

#[derive(Parser, Debug)]
struct InstallHooksArgs {
    /// Which tool to configure hooks for
    #[arg(long, value_enum, value_name = "NAME")]
    tool: HookTool,

    /// Target directory (default: discovered repo root)
    #[arg(long, value_name = "DIR")]
    path: Option<PathBuf>,

    /// Overwrite existing hook files
    #[arg(long)]
    force: bool,
}

#[derive(Parser, Debug)]
struct CacheArgs {
    #[command(subcommand)]
    action: CacheAction,
}

#[derive(Subcommand, Debug)]
enum CacheAction {
    /// Clear all caches
    Clear,
    /// Show cache statistics
    Info,
}

// ------------------------------------------------------------------
// main → run
// ------------------------------------------------------------------

#[tokio::main]
async fn main() -> ! {
    let code = match run().await {
        Ok(c) => c,
        Err(e) => {
            eprintln!("cerberus: {e}");
            if e.downcast_ref::<cerberus_config::ConfigError>().is_some()
                || e.downcast_ref::<cerberus_agents::AdapterError>().is_some()
            {
                2
            } else {
                3
            }
        }
    };
    std::process::exit(code);
}

async fn run() -> Result<i32> {
    let cli = Cli::parse();
    match cli.command {
        Commands::Run(args) => cmd_run(args).await,
        Commands::Plan(args) => cmd_plan(args).await,
        Commands::List(args) => cmd_list(args).await,
        Commands::TrackFile(args) => cmd_track_file(args).await,
        Commands::SessionStart(args) => cmd_session_start(args).await,
        Commands::Cache(args) => cmd_cache(args).await,
        Commands::Hooks(args) => cmd_hooks(args).await,
    }
}

// ------------------------------------------------------------------
// run
// ------------------------------------------------------------------

async fn cmd_run(args: RunArgs) -> Result<i32> {
    let start = Instant::now();

    // 1. load config
    let config = match load_config() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("config error: {e}");
            return Ok(2);
        }
    };
    let repo_root = config.repo_root.clone();

    // 2. resolve profile
    let resolved = match resolve_profile(&config, &args.profile) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("config error: {e}");
            return Ok(2);
        }
    };

    // 3. resolve session (probe stdin once, store for later adapter reuse)
    let sessions_dir = config.settings.sessions_dir.clone();
    let (session_id, stdin_payload) = if args.agent.is_some() {
        let payload = probe_stdin_with_timeout().await;
        let sid = cerberus_agents::resolve_session_id(
            args.select.session_id.as_deref(),
            std::env::var("CERBERUS_SESSION_ID").ok().as_deref(),
            payload.as_ref(),
        );
        (sid, payload)
    } else {
        let sid = resolve_session_id(
            args.select.session_id.as_deref(),
            std::env::var("CERBERUS_SESSION_ID").ok().as_deref(),
        );
        (sid, None)
    };
    let session = Session::new(&sessions_dir, &session_id);

    // 4. resolve files
    let resolved_files =
        resolve_files(&args.select, &resolved, &session, &repo_root).map_err(|e| {
            eprintln!("file resolution error: {e}");
            anyhow::anyhow!("file resolution failed")
        })?;

    // 5. build plan
    let (plan, checks_map) = build_execution_plan(
        &config,
        &resolved,
        &resolved_files,
        args.no_cache,
        args.select.check.as_deref(),
        &session_id,
    )
    .map_err(|e| {
        eprintln!("plan error: {e}");
        anyhow::anyhow!("plan build failed")
    })?;

    // 6. run or just return plan
    let cache = cerberus_cache::Cache::with_default_max(
        &config.settings.cache_dir,
        &sessions_dir,
        &session_id,
        if args.no_cache {
            cerberus_cache::CachePolicy::Disabled
        } else {
            cerberus_cache::CachePolicy::Enabled
        },
    );

    let registry = cerberus_parsers::ParserRegistry::new();
    let mode = if args.no_parallel {
        cerberus_runner::ExecutionMode::Serial
    } else {
        cerberus_runner::ExecutionMode::Parallel
    };

    let profile_timeout = args.timeout.map(std::time::Duration::from_secs);
    let run_opts = cerberus_runner::RunOptions {
        profile: args.profile.clone(),
        files: resolved_files.clone(),
        max_capture_bytes: config.settings.max_capture_bytes,
        profile_timeout,
        repo_root,
        no_cache: args.no_cache,
    };

    let results = cerberus_runner::run_plan(
        &plan,
        &checks_map,
        &registry,
        &cache,
        mode,
        resolved.fail_fast,
        &run_opts,
    )
    .await;

    let duration_ms = start.elapsed().as_millis() as u64;

    // Check for total timeout (status TimedOut → exit 124)
    let any_timed_out = results.iter().any(|r| r.status == Status::TimedOut);

    // 7. format & emit
    let format = args.format.unwrap_or_else(default_format);

    // If --agent passed, delegate to adapter
    if let Some(ref agent_name) = args.agent {
        let adapter = match cerberus_agents::AgentAdapter::from_name(agent_name) {
            Ok(a) => a,
            Err(e) => {
                eprintln!("{e}");
                return Ok(2);
            }
        };

        let mut stdout = io::stdout();
        let mut stderr = io::stderr();
        let check_tags: HashMap<String, Vec<String>> = config
            .checks
            .iter()
            .map(|c| (c.id.clone(), c.tags.clone()))
            .collect();
        let outcome = adapter.run(
            &results,
            &session,
            &into_raw_settings(&config.settings),
            &check_tags,
            stdin_payload.as_ref(),
            &mut stdout,
            &mut stderr,
        )?;

        return Ok(outcome.exit_code);
    }

    // Raw --format path
    if args.verbose {
        let cache_hits = results.iter().filter(|r| r.cached).count();
        eprintln!(
            "cerberus: {} cache hits, {} ms total",
            cache_hits, duration_ms
        );
    }

    match format {
        OutputFormat::Human => {
            use cerberus_formatters::human::HumanOptions;
            let opts = HumanOptions {
                color: None,
                verbose: args.verbose,
                max_raw_lines: config.settings.agent_format.max_raw_lines,
            };
            let text = cerberus_formatters::format_human(&results, opts);
            println!("{}", text.trim_end());
        }
        OutputFormat::Json => {
            let envelope = cerberus_core::JsonEnvelope {
                cerberus_schema_version: CERBERUS_SCHEMA_VERSION,
                profile: args.profile.clone(),
                duration_ms,
                files_resolved: resolved_files.clone(),
                results: results.clone(),
            };
            println!("{}", serde_json::to_string_pretty(&envelope)?);
        }
        OutputFormat::Agent => {
            let touched = session.read_touched_files()?;
            let touched_set: HashSet<PathBuf> = touched.into_iter().collect();
            let check_tags: HashMap<String, Vec<String>> = config
                .checks
                .iter()
                .map(|c| (c.id.clone(), c.tags.clone()))
                .collect();
            let mut opts = cerberus_formatters::AgentOptions::new(&touched_set, &check_tags);
            opts.verbose = args.verbose;
            opts.max_issues_per_check = config.settings.agent_format.max_issues_per_check;
            opts.max_issues_total = config.settings.agent_format.max_issues_total;
            opts.max_raw_lines = config.settings.agent_format.max_raw_lines;
            let text = cerberus_formatters::format_agent(&results, opts);
            println!("{}", text.trim_end());
        }
    }

    if any_timed_out {
        return Ok(124);
    }

    let any_failed = results
        .iter()
        .any(|r| matches!(r.status, Status::Failed | Status::Error | Status::TimedOut));
    if any_failed {
        Ok(1)
    } else {
        Ok(0)
    }
}

// ------------------------------------------------------------------
// plan
// ------------------------------------------------------------------

async fn cmd_plan(args: PlanArgs) -> Result<i32> {
    // 1. load config
    let config = match load_config() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("config error: {e}");
            return Ok(2);
        }
    };
    let repo_root = config.repo_root.clone();

    // 2. resolve profile
    let resolved = match resolve_profile(&config, &args.profile) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("config error: {e}");
            return Ok(2);
        }
    };

    // 3. resolve session
    let sessions_dir = config.settings.sessions_dir.clone();
    let session_id = resolve_session_id(
        args.select.session_id.as_deref(),
        std::env::var("CERBERUS_SESSION_ID").ok().as_deref(),
    );
    let session = Session::new(&sessions_dir, &session_id);

    // 4. resolve files
    let resolved_files =
        resolve_files(&args.select, &resolved, &session, &repo_root).map_err(|e| {
            eprintln!("file resolution error: {e}");
            anyhow::anyhow!("file resolution failed")
        })?;

    // 5. build plan
    let (plan, _checks_map) = build_execution_plan(
        &config,
        &resolved,
        &resolved_files,
        true,
        args.select.check.as_deref(),
        &session_id,
    )
    .map_err(|e| {
        eprintln!("plan error: {e}");
        anyhow::anyhow!("plan build failed")
    })?;

    // 6. emit plan (never execute)
    let format = args.format.unwrap_or_else(default_format);
    match format {
        OutputFormat::Human => {
            println!(
                "{}",
                cerberus_planning::render_human(&plan, &resolved_files, &args.profile)
            );
        }
        OutputFormat::Json => {
            println!("{}", cerberus_planning::render_json(&plan));
        }
        OutputFormat::Agent => {
            println!("cerberus plan: agent format not supported for plan");
            return Ok(2);
        }
    }

    Ok(0)
}

// ------------------------------------------------------------------
// list
// ------------------------------------------------------------------

async fn cmd_list(args: ListArgs) -> Result<i32> {
    let config = match load_config() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("config error: {e}");
            return Ok(2);
        }
    };

    let format = args.format.unwrap_or_else(default_format);
    match format {
        OutputFormat::Human => {
            println!("Profiles:");
            for (name, profile) in &config.profiles {
                let desc = profile.description.as_deref().unwrap_or("(no description)");
                // resolve to show check ids
                let resolved = match resolve_profile(&config, name) {
                    Ok(r) => r,
                    Err(_) => continue,
                };
                let check_ids: Vec<&str> = resolved.checks.iter().map(|c| c.id.as_str()).collect();
                println!("  {} — {}", name, desc);
                println!("    checks: {}", check_ids.join(", "));
            }
            println!();
            println!("Checks:");
            for check in &config.checks {
                let scope = format!("{:?}", check.scope).to_lowercase();
                let has_output = if check.output_format.is_some() {
                    "yes"
                } else {
                    "no"
                };
                println!(
                    "  {} — scope: {}, tags: [{}], output_format: {}",
                    check.id,
                    scope,
                    check.tags.join(", "),
                    has_output
                );
            }
        }
        OutputFormat::Json => {
            #[derive(Serialize)]
            struct ListOutput {
                profiles: Vec<ProfileListItem>,
                checks: Vec<CheckListItem>,
            }
            #[derive(Serialize)]
            struct ProfileListItem {
                name: String,
                description: Option<String>,
                checks: Vec<String>,
            }
            #[derive(Serialize)]
            struct CheckListItem {
                id: String,
                scope: String,
                tags: Vec<String>,
                output_format: bool,
            }

            let mut profiles = Vec::new();
            for name in config.profiles.keys() {
                let profile = config.profiles.get(name).unwrap();
                let resolved = match resolve_profile(&config, name) {
                    Ok(r) => r,
                    Err(_) => continue,
                };
                profiles.push(ProfileListItem {
                    name: name.clone(),
                    description: profile.description.clone(),
                    checks: resolved.checks.iter().map(|c| c.id.clone()).collect(),
                });
            }

            let checks: Vec<_> = config
                .checks
                .iter()
                .map(|c| CheckListItem {
                    id: c.id.clone(),
                    scope: format!("{:?}", c.scope).to_lowercase(),
                    tags: c.tags.clone(),
                    output_format: c.output_format.is_some(),
                })
                .collect();

            let out = ListOutput { profiles, checks };
            println!("{}", serde_json::to_string_pretty(&out)?);
        }
        OutputFormat::Agent => {
            eprintln!("agent format not supported for list");
            return Ok(2);
        }
    }

    Ok(0)
}

// ------------------------------------------------------------------
// track-file
// ------------------------------------------------------------------

async fn cmd_track_file(args: TrackFileArgs) -> Result<i32> {
    let config = match load_config() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("config error: {e}");
            return Ok(2);
        }
    };

    let sessions_dir = config.settings.sessions_dir.clone();
    let session_id = resolve_session_id(
        args.session_id.as_deref(),
        std::env::var("CERBERUS_SESSION_ID").ok().as_deref(),
    );
    let session = Session::new(&sessions_dir, &session_id);

    if let Some(path) = args.file {
        session.track_file(&path)?;
    } else {
        // Read from stdin (Claude Code payload)
        let stdin = io::stdin();
        session.track_file_from_reader(stdin.lock())?;
    }

    Ok(0)
}

// ------------------------------------------------------------------
// session-start
// ------------------------------------------------------------------

async fn cmd_session_start(args: SessionStartArgs) -> Result<i32> {
    let config = match load_config() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("config error: {e}");
            return Ok(2);
        }
    };

    let sessions_dir = config.settings.sessions_dir.clone();
    let session_id = resolve_session_id(
        args.session_id.as_deref(),
        std::env::var("CERBERUS_SESSION_ID").ok().as_deref(),
    );
    let session = Session::new(&sessions_dir, &session_id);
    session.start()?;

    Ok(0)
}

// ------------------------------------------------------------------
// hooks
// ------------------------------------------------------------------

async fn cmd_hooks(args: HooksArgs) -> Result<i32> {
    match args.action {
        HookAction::Install(install_args) => cmd_hooks_install(install_args).await,
    }
}

async fn cmd_hooks_install(args: InstallHooksArgs) -> Result<i32> {
    // Resolve target directory
    let target_dir = if let Some(p) = args.path {
        p.canonicalize().unwrap_or(p)
    } else {
        let cwd = std::env::current_dir().map_err(|e| {
            eprintln!("failed to get current directory: {e}");
            anyhow::anyhow!("cwd lookup failed")
        })?;
        cerberus_config::discover_repo_root(&cwd).ok_or_else(|| {
            eprintln!(
                "could not discover repo root (looked for .cerberus/ or .git/). \
                 Pass --path explicitly."
            );
            anyhow::anyhow!("repo root discovery failed")
        })?
    };

    match args.tool {
        HookTool::ClaudeCode => install_claude_code_hooks(&target_dir, args.force),
        HookTool::Chimera => install_chimera_hooks(&target_dir, args.force),
    }
}

fn install_claude_code_hooks(target_dir: &Path, force: bool) -> Result<i32> {
    let claude_dir = target_dir.join(".claude");
    std::fs::create_dir_all(&claude_dir).map_err(|e| {
        eprintln!("failed to create .claude directory: {e}");
        anyhow::anyhow!("dir creation failed")
    })?;

    let settings_path = claude_dir.join("settings.json");

    let merged = if settings_path.exists() && !force {
        // Shallow JSON merge: for each top-level key in the template, set
        // the same key on the existing object. This preserves user keys
        // (model, theme, etc.) while replacing/adding the hooks section.
        let existing_text = std::fs::read_to_string(&settings_path).map_err(|e| {
            eprintln!("failed to read existing {}: {}", settings_path.display(), e);
            anyhow::anyhow!("file read failed")
        })?;
        let mut existing: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(&existing_text).map_err(|e| {
                eprintln!(
                    "failed to parse existing {}: {}. Pass --force to overwrite.",
                    settings_path.display(), e
                );
                anyhow::anyhow!("JSON parse failed")
            })?;

        let template: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(CLAUDE_CODE_SETTINGS_JSON).map_err(|e| {
                eprintln!("failed to parse template JSON: {e}");
                anyhow::anyhow!("template parse failed")
            })?;

        for (key, value) in template {
            existing.insert(key, value);
        }

        println!("Updated {}", settings_path.display());
        serde_json::to_string_pretty(&serde_json::Value::Object(existing)).map_err(|e| {
            eprintln!("failed to serialize merged JSON: {e}");
            anyhow::anyhow!("JSON serialize failed")
        })?
    } else {
        let verb = if settings_path.exists() { "Overwrote" } else { "Created" };
        println!("{verb} {}", settings_path.display());
        CLAUDE_CODE_SETTINGS_JSON.to_string()
    };

    std::fs::write(&settings_path, merged).map_err(|e| {
        eprintln!("failed to write {}: {}", settings_path.display(), e);
        anyhow::anyhow!("file write failed")
    })?;

    Ok(0)
}

fn install_chimera_hooks(target_dir: &Path, force: bool) -> Result<i32> {
    let hooks_dir = target_dir.join(".chimera").join("hooks");

    let mut created = Vec::new();

    // PostToolUse
    let ptu_dir = hooks_dir.join("PostToolUse");
    std::fs::create_dir_all(&ptu_dir).map_err(|e| {
        eprintln!("failed to create {}: {}", ptu_dir.display(), e);
        anyhow::anyhow!("dir creation failed")
    })?;

    let ptu_script = ptu_dir.join("cerberus-track");
    if ptu_script.exists() && !force {
        eprintln!(
            "{} already exists. Pass --force to overwrite.",
            ptu_script.display()
        );
        return Ok(2);
    }
    std::fs::write(&ptu_script, CHIMERA_POSTTOOLUSE_SCRIPT).map_err(|e| {
        eprintln!("failed to write {}: {}", ptu_script.display(), e);
        anyhow::anyhow!("file write failed")
    })?;
    #[cfg(unix)]
    std::fs::set_permissions(&ptu_script, std::fs::Permissions::from_mode(0o755)).map_err(|e| {
        eprintln!("failed to chmod {}: {}", ptu_script.display(), e);
        anyhow::anyhow!("chmod failed")
    })?;
    created.push(ptu_script.display().to_string());

    // Stop
    let stop_dir = hooks_dir.join("Stop");
    std::fs::create_dir_all(&stop_dir).map_err(|e| {
        eprintln!("failed to create {}: {}", stop_dir.display(), e);
        anyhow::anyhow!("dir creation failed")
    })?;

    let stop_script = stop_dir.join("cerberus-gate");
    if stop_script.exists() && !force {
        eprintln!(
            "{} already exists. Pass --force to overwrite.",
            stop_script.display()
        );
        return Ok(2);
    }
    std::fs::write(&stop_script, CHIMERA_STOP_SCRIPT).map_err(|e| {
        eprintln!("failed to write {}: {}", stop_script.display(), e);
        anyhow::anyhow!("file write failed")
    })?;
    #[cfg(unix)]
    std::fs::set_permissions(&stop_script, std::fs::Permissions::from_mode(0o755)).map_err(|e| {
        eprintln!("failed to chmod {}: {}", stop_script.display(), e);
        anyhow::anyhow!("chmod failed")
    })?;
    created.push(stop_script.display().to_string());

    for p in &created {
        println!("Created {p}");
    }
    Ok(0)
}

// ------------------------------------------------------------------
// cache
// ------------------------------------------------------------------

async fn cmd_cache(args: CacheArgs) -> Result<i32> {
    let config = match load_config() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("config error: {e}");
            return Ok(2);
        }
    };

    match args.action {
        CacheAction::Clear => {
            let sessions_dir = config.settings.sessions_dir.clone();
            let session_id = resolve_session_id(
                None::<&str>,
                std::env::var("CERBERUS_SESSION_ID").ok().as_deref(),
            );
            let cache = cerberus_cache::Cache::with_default_max(
                &config.settings.cache_dir,
                &sessions_dir,
                &session_id,
                cerberus_cache::CachePolicy::Enabled,
            );
            let result = cache.clear()?;
            println!(
                "Cleared {} pass entries and {} session entries.",
                result.pass_entries_removed, result.session_entries_removed
            );
        }
        CacheAction::Info => {
            let sessions_dir = config.settings.sessions_dir.clone();
            let session_id = resolve_session_id(
                None::<&str>,
                std::env::var("CERBERUS_SESSION_ID").ok().as_deref(),
            );
            let cache = cerberus_cache::Cache::with_default_max(
                &config.settings.cache_dir,
                &sessions_dir,
                &session_id,
                cerberus_cache::CachePolicy::Enabled,
            );
            let info = cache.info()?;
            println!(
                "Pass cache: {} entries, {} bytes",
                info.pass.entries, info.pass.total_bytes
            );
            for s in &info.sessions {
                println!(
                    "  Session '{}': {} entries, {} bytes",
                    s.session_id, s.info.entries, s.info.total_bytes
                );
            }
        }
    }

    Ok(0)
}

// ------------------------------------------------------------------
// Shared helpers
// ------------------------------------------------------------------

fn resolve_files(
    select: &FileSelectArgs,
    profile: &ResolvedProfile,
    session: &Session,
    start_dir: &Path,
) -> Result<Vec<PathBuf>> {
    let explicit = select.files.clone();
    let cli_flag = if select.staged {
        Some(cerberus_files::CliFlag::Staged)
    } else if select.changed {
        Some(cerberus_files::CliFlag::Changed)
    } else {
        None
    };
    let scope_override = profile.scope_override.as_deref();
    let session_files = session.read_touched_files()?;

    let mut files =
        cerberus_files::resolve(start_dir, explicit, scope_override, cli_flag, session_files)?;
    files = drop_deleted(&files);

    // Filter to globs that match at least one check
    files = filter_by_check_globs(&files, &profile.checks);

    Ok(files)
}

fn build_execution_plan(
    config: &cerberus_config::Config,
    profile: &ResolvedProfile,
    resolved_files: &[PathBuf],
    no_cache: bool,
    single_check: Option<&str>,
    session_id: &str,
) -> Result<(cerberus_core::Plan, HashMap<String, Check>)> {
    let mut checks = profile.checks.clone();

    // --check filter
    if let Some(check_id) = single_check {
        checks.retain(|c| c.id == check_id);
    }

    let checks_map: HashMap<String, Check> =
        checks.iter().map(|c| (c.id.clone(), c.clone())).collect();

    let cache = cerberus_cache::Cache::with_default_max(
        &config.settings.cache_dir,
        &config.settings.sessions_dir,
        session_id,
        if no_cache {
            cerberus_cache::CachePolicy::Disabled
        } else {
            cerberus_cache::CachePolicy::Enabled
        },
    );

    let ctx = cerberus_planning::PlanContext {
        profile: &checks,
        resolved_files,
        no_cache,
        profile_cache: profile.cache,
        config_hash: &config.hash,
        cache: &cache,
    };

    let plan = cerberus_planning::build_plan(&ctx);
    Ok((plan, checks_map))
}

async fn probe_stdin_with_timeout() -> Option<cerberus_agents::StdinPayload> {
    // Only probe if stdin is actually a pipe/TNY, not a TTY
    if io::stdin().is_terminal() {
        return None;
    }
    let mut stdin = tokio::io::stdin();
    cerberus_agents::probe_stdin(&mut stdin, 50).await
}

fn into_raw_settings(settings: &cerberus_config::Settings) -> RawSettings {
    RawSettings {
        parallel: settings.parallel,
        cache: settings.cache,
        cache_dir: settings.cache_dir.display().to_string(),
        sessions_dir: settings.sessions_dir.display().to_string(),
        max_stop_iterations: settings.max_stop_iterations,
        max_capture_bytes: settings.max_capture_bytes,
        agent_format: Some(settings.agent_format.clone()),
    }
}
