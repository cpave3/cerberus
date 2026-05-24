## ADDED Requirements

### Requirement: Parser trait

Cerberus SHALL define a parser trait that, given a tool's raw stdout and stderr, returns either a `Vec<Issue>` (each with optional file/line/col, severity, message, optional rule, fixable flag) or a parser error. The parser identifier is referenced by a check via `output_format: <id>`.

#### Scenario: Parser registered by id

- **WHEN** a check declares `output_format: eslint-json`
- **THEN** Cerberus dispatches the matched parser by id to consume the check's output

### Requirement: `eslint-json` parser

The `eslint-json` parser SHALL parse ESLint's `--format json` output and produce one `Issue` per ESLint message with: `file` from the `filePath` field, `line`/`col` from `line`/`column`, `severity` mapped from ESLint's integer (1 → Warning, 2 → Error), `message`, `rule` from `ruleId`, `fixable` from `fix` presence.

#### Scenario: ESLint error becomes an Error Issue

- **WHEN** ESLint outputs `[{"filePath":"a.ts","messages":[{"severity":2,"line":1,"column":1,"message":"x","ruleId":"r"}]}]`
- **THEN** the parser produces one Issue with file `a.ts`, line 1, col 1, severity Error, message `x`, rule `r`

#### Scenario: ESLint warning becomes a Warning Issue

- **WHEN** the same payload has severity 1
- **THEN** the produced Issue has severity Warning

### Requirement: `tsc` parser (regex)

The `tsc` parser SHALL parse `tsc --noEmit` text output. For each line matching `<file>(<line>,<col>): error TS<code>: <message>`, it SHALL produce an Issue with that file/line/col, severity Error, message including the diagnostic, and `rule` set to `TS<code>`.

#### Scenario: tsc error line parsed

- **WHEN** stdout contains `src/api.ts(67,23): error TS2345: Argument of type 'X' is not assignable to 'Y'.`
- **THEN** the parser produces one Issue with file `src/api.ts`, line 67, col 23, severity Error, rule `TS2345`

#### Scenario: Multi-line diagnostics consolidate to the first line

- **WHEN** tsc emits a multi-line diagnostic (related-info continuation lines)
- **THEN** the parser produces a single Issue keyed off the leading file-line-col line (continuation lines appended to the message)

### Requirement: `vitest-json` parser

The `vitest-json` parser SHALL parse vitest's `--reporter=json` output. For each failing test, it SHALL produce an Issue with file from the test file path, line/col from the error location when available, severity Error, message from the failure message.

#### Scenario: Failing test becomes an Error Issue

- **WHEN** vitest JSON reports a failing test in `src/foo.test.ts` at line 12
- **THEN** the parser produces one Issue with that file, line 12, severity Error

#### Scenario: Passing test does not produce an Issue

- **WHEN** vitest JSON reports all tests passing
- **THEN** the parser produces zero Issues

### Requirement: `clippy-json` parser

The `clippy-json` parser SHALL parse `cargo clippy --message-format=json` output. For each diagnostic message with `level: "warning"` or `"error"`, it SHALL produce an Issue with file/line/col from the first primary span, severity mapped from `level`, message from the diagnostic message, rule from the lint name.

#### Scenario: Clippy warning becomes a Warning Issue

- **WHEN** clippy JSON has `{"reason":"compiler-message","message":{"level":"warning","spans":[{"file_name":"src/lib.rs","line_start":3,"column_start":5,"is_primary":true}],"message":"unused variable: 'x'","code":{"code":"clippy::unused_variables"}}}`
- **THEN** the parser produces one Issue with file `src/lib.rs`, line 3, col 5, severity Warning, rule `clippy::unused_variables`

#### Scenario: cargo build error in clippy stream becomes an Error Issue

- **WHEN** clippy emits a `compiler-message` with `level: "error"`
- **THEN** the parser produces an Error Issue

### Requirement: Raw-text fallback parser

When a check has no `output_format` or its parser returns an error, Cerberus SHALL use the raw fallback: produce zero Issues; rely on `raw_stdout`/`raw_stderr` in the result; use exit code to determine pass/fail.

#### Scenario: Unparsed tool falls back to raw output

- **WHEN** a check has no `output_format` and exits non-zero with `error: out of memory`
- **THEN** the result has 0 Issues but `raw_stderr` contains the message and the `agent` formatter renders it head-truncated to `max_raw_lines`

#### Scenario: Parser failure falls back to raw output

- **WHEN** a check uses `output_format: eslint-json` but stdout is not valid JSON
- **THEN** Cerberus does not crash; the result has 0 Issues, raw_stdout/stderr are populated, and a diagnostic is included in `--verbose` mode
