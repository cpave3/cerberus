# Multi-agent isolation is the caller's job, not Cerberus's

Cerberus's session model attributes touched-files logs and failure caches to specific agents. It does **not** isolate filesystem state. Two agents editing in the same CWD will see each other's work in any project-scoped check (`tsc --noEmit`, `cargo check`, `go build ./...`) — because that's what those tools do, and Cerberus cannot pretend files on disk don't exist.

For real multi-agent isolation, the recommended deployment is **one git worktree per agent**. Each worktree has its own CWD, its own `.cerberus/config.yaml`, its own session state, and its own view of the filesystem. This is the path Legato (per `SPEC.md` §13) and similar orchestrators already use.

To soften the rough edge inside a single CWD, the `agent` formatter annotates failures on files **not** in the current session's touched-files log: "NOTE: this file is not in this session's touched files; may be pre-existing or another agent's work." The agent can then decide whether to fix or report back.

Rejected alternative: try to hide foreign edits from project-scoped checks (e.g. shim the filesystem, run checks against a synthetic tree). Brittle and slow; worktrees solve the same problem with native git mechanics.
