// cerberus-parsers — tool-specific output parsers (eslint, tsc, clippy, vitest, raw)

pub mod clippy_json;
pub mod eslint_json;
pub mod raw;
pub mod registry;
pub mod traits;
pub mod tsc;
pub mod vitest_json;

pub use registry::ParserRegistry;
pub use traits::OutputParser;
