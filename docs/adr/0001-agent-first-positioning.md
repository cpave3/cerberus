# Agent-first positioning

Cerberus is designed primarily for AI coding agent feedback loops. The LLM-readable failure surface, the touched-files log, and the per-session model are the differentiating value. Human/CI use cases are supported but secondary — Trunk, Lefthook, and pre-commit already serve them well.

This shapes v1 priorities: ship the `agent` formatter and `claude-code` adapter before SARIF / GitHub annotations. Ship the touched-files log before fancy git-diff modes. Optimize the failure text for LLM consumption (truncation, file:line:col, explicit fix directives) — that's the product, not a nice-to-have.

It also informs what we don't build: we will not chase polyglot-linter-ecosystem ownership or compete on human ergonomics with Trunk. The agent loop is the moat.
