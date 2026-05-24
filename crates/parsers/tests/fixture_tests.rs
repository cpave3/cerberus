use std::fs;
use std::path::PathBuf;

use cerberus_core::Severity;
use cerberus_parsers::ParserRegistry;

fn fixture(name: &str) -> String {
    let mut path = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    path.push("tests");
    path.push("fixtures");
    for part in name.split('/') {
        path.push(part);
    }
    fs::read_to_string(&path).unwrap_or_else(|e| panic!("failed to read {}: {}", path.display(), e))
}

#[test]
fn eslint_json_single_error() {
    let reg = ParserRegistry::new();
    let text = fixture("eslint-json/single-error.json");
    let issues = reg.parse(Some("eslint-json"), &text, "").unwrap();
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].file, PathBuf::from("src/api.ts"));
    assert_eq!(issues[0].line, Some(42));
    assert_eq!(issues[0].col, Some(15));
    assert_eq!(issues[0].severity, Severity::Error);
    assert_eq!(
        issues[0].message,
        "Unexpected any. Specify a different type."
    );
    assert_eq!(
        issues[0].rule,
        Some("@typescript-eslint/no-explicit-any".into())
    );
    assert!(issues[0].fixable);
}

#[test]
fn eslint_json_mixed_warnings_errors() {
    let reg = ParserRegistry::new();
    let text = fixture("eslint-json/mixed-warnings-errors.json");
    let issues = reg.parse(Some("eslint-json"), &text, "").unwrap();
    assert_eq!(issues.len(), 3);
    assert_eq!(issues[0].severity, Severity::Error);
    assert_eq!(issues[1].severity, Severity::Warning);
    assert_eq!(issues[2].severity, Severity::Warning);
    assert_eq!(issues[0].file, PathBuf::from("src/api.ts"));
    assert_eq!(issues[2].file, PathBuf::from("src/util.ts"));
}

#[test]
fn tsc_single_error() {
    let reg = ParserRegistry::new();
    let text = fixture("tsc/single-error.txt");
    let issues = reg.parse(Some("tsc"), &text, "").unwrap();
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].file, PathBuf::from("src/api.ts"));
    assert_eq!(issues[0].line, Some(67));
    assert_eq!(issues[0].col, Some(23));
    assert_eq!(issues[0].severity, Severity::Error);
    assert_eq!(issues[0].rule, Some("TS2345".into()));
}

#[test]
fn tsc_multi_line_diagnostic() {
    let reg = ParserRegistry::new();
    let text = fixture("tsc/multi-line.txt");
    let issues = reg.parse(Some("tsc"), &text, "").unwrap();
    assert_eq!(issues.len(), 1);
    assert_eq!(
        issues[0].message,
        "Type 'string' is not assignable to type 'number'. The expected type comes from property 'count' which is declared here on type 'Props'"
    );
}

#[test]
fn vitest_json_failing_test() {
    let reg = ParserRegistry::new();
    let text = fixture("vitest-json/failing-test.json");
    let issues = reg.parse(Some("vitest-json"), &text, "").unwrap();
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].file, PathBuf::from("src/add.test.ts"));
    assert_eq!(issues[0].line, Some(12));
    assert_eq!(issues[0].col, Some(5));
    assert_eq!(issues[0].severity, Severity::Error);
    assert!(
        issues[0].message.contains("expected -5 to be -4"),
        "message was: {}",
        issues[0].message
    );
}

#[test]
fn clippy_json_warning() {
    let reg = ParserRegistry::new();
    let text = fixture("clippy-json/warning.json");
    let issues = reg.parse(Some("clippy-json"), &text, "").unwrap();
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].file, PathBuf::from("src/lib.rs"));
    assert_eq!(issues[0].line, Some(3));
    assert_eq!(issues[0].col, Some(5));
    assert_eq!(issues[0].severity, Severity::Warning);
    assert_eq!(issues[0].message, "unused variable: 'x'");
    assert_eq!(issues[0].rule, Some("clippy::unused_variables".into()));
}

#[test]
fn raw_parser_always_empty() {
    let reg = ParserRegistry::new();
    let issues = reg.parse(None, "some raw text", "some stderr").unwrap();
    assert!(issues.is_empty());
}

#[test]
fn unknown_format_falls_back_to_raw() {
    let reg = ParserRegistry::new();
    let issues = reg
        .parse(Some("not-a-real-parser"), "raw text", "")
        .unwrap();
    assert!(issues.is_empty());
}

#[test]
fn malformed_eslint_json_falls_back_to_error() {
    let reg = ParserRegistry::new();
    let result = reg.parse(Some("eslint-json"), "not json at all", "");
    assert!(result.is_err());
}

#[test]
fn malformed_vitest_json_falls_back_to_error() {
    let reg = ParserRegistry::new();
    let result = reg.parse(Some("vitest-json"), "{ broken", "");
    assert!(result.is_err());
}

#[test]
fn clippy_json_ignores_non_compiler_messages() {
    let reg = ParserRegistry::new();
    let text = r#"{"reason":"compiler-artifact","package_id":"foo 0.1.0"}"#;
    let issues = reg.parse(Some("clippy-json"), text, "").unwrap();
    assert!(issues.is_empty());
}
