use std::collections::HashMap;
use std::sync::Arc;

use anyhow::Result;
use cerberus_core::Issue;

use crate::clippy_json::ClippyJsonParser;
use crate::eslint_json::EslintJsonParser;
use crate::raw::RawParser;
use crate::tsc::TscParser;
use crate::traits::OutputParser;
use crate::vitest_json::VitestJsonParser;

/// Registry of built-in `OutputParser` implementations.
#[derive(Clone)]
pub struct ParserRegistry {
    parsers: HashMap<String, Arc<dyn OutputParser>>,
}

impl Default for ParserRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl ParserRegistry {
    /// Create a registry pre-populated with all built-in v1 parsers.
    pub fn new() -> Self {
        let mut parsers: HashMap<String, Arc<dyn OutputParser>> = HashMap::new();
        let raw: Arc<dyn OutputParser> = Arc::new(RawParser);

        parsers.insert("eslint-json".to_string(), Arc::new(EslintJsonParser));
        parsers.insert("tsc".to_string(), Arc::new(TscParser));
        parsers.insert("vitest-json".to_string(), Arc::new(VitestJsonParser));
        parsers.insert("clippy-json".to_string(), Arc::new(ClippyJsonParser));

        // "raw" is also available by explicit id, but more importantly
        // it is the fallback when no id matches.
        parsers.insert("raw".to_string(), raw.clone());

        Self { parsers }
    }

    /// Resolve a parser by `output_format`.
    ///
    /// - `Some(id)` that exists → that parser
    /// - `Some(id)` unknown     → raw fallback
    /// - `None`                 → raw fallback
    pub fn resolve(&self, output_format: Option<&str>) -> Arc<dyn OutputParser> {
        match output_format {
            Some(id) => self
                .parsers
                .get(id)
                .cloned()
                .unwrap_or_else(|| self.fallback()),
            None => self.fallback(),
        }
    }

    /// The raw fallback parser.
    pub fn fallback(&self) -> Arc<dyn OutputParser> {
        // Unwrap: we always insert "raw" in `new()`.
        self.parsers.get("raw").cloned().unwrap()
    }

    /// Convenience: parse using the parser matching `output_format`.
    pub fn parse(
        &self,
        output_format: Option<&str>,
        stdout: &str,
        stderr: &str,
    ) -> Result<Vec<Issue>> {
        self.resolve(output_format).parse(stdout, stderr)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_parsers_resolved() {
        let reg = ParserRegistry::new();
        assert_eq!(reg.resolve(Some("eslint-json")).id(), "eslint-json");
        assert_eq!(reg.resolve(Some("tsc")).id(), "tsc");
        assert_eq!(reg.resolve(Some("vitest-json")).id(), "vitest-json");
        assert_eq!(reg.resolve(Some("clippy-json")).id(), "clippy-json");
    }

    #[test]
    fn unknown_and_none_fall_back_to_raw() {
        let reg = ParserRegistry::new();
        assert_eq!(reg.resolve(Some("who-knows")).id(), "raw");
        assert_eq!(reg.resolve(None).id(), "raw");
    }

    #[test]
    fn parse_via_registry() {
        let reg = ParserRegistry::new();
        let json = r#"[{"filePath":"a.ts","messages":[{"severity":2,"line":1,"column":1,"message":"x","ruleId":"r"}]}]"#;
        let issues = reg.parse(Some("eslint-json"), json, "").unwrap();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].message, "x");
    }
}
