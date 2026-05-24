# Agent adapters separate from formatters

Cerberus has two registries: **formatters** (pure output rendering — `human`, `json`, `agent`) and **agent adapters** (named bundles of `formatter + transport` selected via `--agent <name>`).

The motivating problem: the `hook` format in early drafts conflated "render LLM-readable failure text" with "wrap it in Claude Code's `{decision, reason}` envelope." Other agents — Chimera, Codex — need the same failure text but different transports (Codex has no blocking-feedback hook; it expects exit code + stdout from a wrapper script).

Splitting them means the LLM-readable rendering has one canonical implementation reused by every agent adapter. Adding a new agent is "register an adapter," not "implement another full formatter."

Rejected alternative: one formatter per agent (`hook`, `codex-wrap`, `chimera-hook`). This duplicates the rendering logic and couples display format to transport. We picked the split.
