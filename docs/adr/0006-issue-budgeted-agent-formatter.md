# Agent formatter budgets by issues, not lines

The `agent` formatter (the LLM-readable failure text) truncates by **parsed Issue count**, not by output lines. Default budget: 8 issues per check, 32 across all checks combined. Configurable via `settings.agent_format.max_issues_per_check` and `max_issues_total`.

Ranking when truncating:
1. Errors before warnings before info.
2. Issues in files in this session's touched-files log before issues in other files (reinforces "fix what you broke first").
3. Source order within the tool's output.

For checks without a structured parser (raw stdout fallback), head-truncate to 40 lines — not tail. Build/test output is chronological; first errors are usually root causes, later are cascades.

Skipped checks (empty file set, missing tool) are omitted entirely from `agent` output. The `human` formatter still shows them with reasons.

The "Fix X. Y is fine." trailing directive is computed from the result set, not templated: lists failing categories (lint/build/test) and confirms passing ones, to prevent the agent fixating on already-green checks.

Rejected alternative: the original spec's "tail at max_output_lines per check." Tail loses root-cause errors in cascade output, and it ignores the structured Issue data we already parse. Issue-level rendering is the moat per ADR-0001.
