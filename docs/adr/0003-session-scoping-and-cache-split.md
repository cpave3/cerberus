# Sessions, with split pass/fail caching

Cerberus accepts a caller-provided session ID (`--session-id` or `$CERBERUS_SESSION_ID`). Sessions own their own touched-files log and failure cache. The pass cache is shared globally across sessions.

The asymmetry is deliberate. Pass cache entries are deterministic on inputs (content hash + cmd + tool version + config hash) — two agents editing a file to byte-identical content must get the same pass result, and re-running lint to "confirm" is wasted work. So pass cache is global.

Failure cache entries are different: a failure can be a flake. Sharing flake failures across sessions would let one agent's transient failure poison another agent's view of a file it never produced. So failure cache is per-session.

Sessions also solve the concurrent-agent log collision: three agents in the same repo each pass their own session ID and don't overwrite each other's touched-files logs. Manual runs without `--session-id` share the literal `"default"` session.

Layout: `.cerberus/sessions/<id>/{session-start,touched-files,cache/}` for session-scoped state; `.cerberus/cache/` for the global pass cache.
