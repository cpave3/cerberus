# Cerberus

A polyglot, profile-driven quality gate built for agent feedback loops. Runs lint, build, and test commands against affected files, parses results, and emits structured output for whatever caller invoked it.

## Language

**Agent**:
The LLM consumer of Cerberus output. The primary audience the failure-text formatter is designed for. Examples: Claude Code, Chimera, Codex.
_Avoid_: AI, bot, assistant (when referring to the consumer specifically).

**Caller**:
Whatever process invoked the Cerberus CLI. Could be an **Agent**'s hook system, a git hook, CI, an editor, or a human at a shell.
_Avoid_: client, invoker.

**Agent adapter**:
A named bundle of (output formatter + transport envelope) that maps Cerberus output to a specific **Agent**'s expected protocol. Selected via `--agent <name>`. Distinct from a **Formatter** — adapters compose formatters with transports.
_Avoid_: integration, plugin.

**Formatter**:
A pure output renderer that converts `Vec<CheckRunResult>` into a specific textual form. Examples: `human`, `json`, `agent`. Knows nothing about transports.
_Avoid_: renderer, printer, emitter.

**Transport**:
How a rendered output reaches its consumer — stdout body, JSON envelope, exit code conventions. Used by **Agent adapters** to wrap a **Formatter**'s output.
_Avoid_: protocol, channel.

**Profile**:
A named bundle of **Checks** with execution settings (timeout, parallelism, cache policy). Composes via `include_profiles` and `additional_checks`. Examples: `quick`, `standard`, `full`, `ci`, `pre-commit`.

**Check**:
A single executable verification step. Has an ID, a file-pattern match, a command, a **Scope**, and tags. Language-specificity lives in config, not code.

**Scope**:
A **Check** is either `files` (substitutes the affected file list into `{files}`) or `project` (runs against the whole project regardless of which files changed).

**File set**:
The set of files Cerberus considers affected for a given run. Resolved from: explicit `--files`, profile `scope_override`, CLI flag (`--staged`/`--changed`/`--since`/`--all`), the current **Session**'s touched-files log, or the `--changed` default.

**Touched-files log**:
A **Session**-scoped log of files modified during that session. Written by `cerberus track-file` (from a PostToolUse hook). More accurate than git diff because it captures unsaved edits.

**Session**:
A named scope of work — typically one **Agent** conversation, but also a manual developer scope. Identified by a caller-provided session ID (`--session-id` or `$CERBERUS_SESSION_ID`). Owns its own touched-files log and failure cache. Pass cache is shared globally across sessions.

**CheckRunResult**:
Canonical internal representation of one **Check**'s outcome. All **Formatters** consume this struct.

**Issue**:
A single structured problem inside a `CheckRunResult` — file, line, column, severity, message, rule, fixable. Produced by **Parsers**.

**Parser**:
Tool-specific output decoder. Consumes a tool's raw stdout/stderr (e.g. eslint JSON, tsc text) and produces `Vec<Issue>`. Falls back to raw-text mode for tools without structured output.

**Execution plan**:
The deterministic ordered set of **Checks** Cerberus will run, given a **Profile** + **File set**. Built as a separate phase before execution. Inspectable via `cerberus plan <profile>`.

## Relationships

- A **Profile** bundles one or more **Checks**.
- A **Check** has exactly one **Scope** (`files` or `project`).
- A **Caller** invokes Cerberus with a **Profile** name and optionally an **Agent adapter**.
- An **Agent adapter** = a **Formatter** + a **Transport**.
- A **Session** owns a **Touched-files log** and a failure cache; pass cache is shared.
- A **CheckRunResult** contains zero or more **Issues** (zero when passing).

## Example dialogue

> **Dev:** "When the Stop hook fires, what does Cerberus run?"
> **Domain:** "It selects the **Profile** named on the command line, resolves the **File set** by reading the current **Session**'s **Touched-files log**, builds the **Execution plan**, runs the **Checks**, and emits via the **Agent adapter** the caller specified."

> **Dev:** "What if two agents are running in the same repo?"
> **Domain:** "Each passes its own session ID. Their **Touched-files logs** and failure caches don't collide. Their pass caches are shared — same file content always produces the same pass result."

## Flagged ambiguities

- "Hook formatter" in early drafts conflated **Formatter** and **Transport** — resolved: `agent` is the **Formatter** that renders the LLM-readable text; `claude-code` is the **Agent adapter** that wraps it in `{decision, reason}`.
- "Session" originally meant only an agent conversation — resolved: it's a generic caller-provided scope. Manual runs share the literal `"default"` session unless given an ID.
