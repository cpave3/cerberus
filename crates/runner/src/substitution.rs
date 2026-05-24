use std::path::PathBuf;

use anyhow::{bail, Result};

use crate::capture::shell_quote;

const FILES_PLACEHOLDER: &str = "{files}";
const FILES_FILE_PLACEHOLDER: &str = "{files_file}";

/// Apply `{files}` / `{files_file}` substitution to a command template.
///
/// * `template` — the check's `cmd`.
/// * `files` — the matched file list (may be empty).
///
/// Returns the substituted command and a path to a tempfile if
/// `{files_file}` was used (caller should remove it when done).
///
/// Errors if both placeholders appear in the template.
pub fn apply(cmd: &str, files: &[PathBuf]) -> Result<(String, Option<tempfile::TempPath>)> {
    let has_files = cmd.contains(FILES_PLACEHOLDER);
    let has_files_file = cmd.contains(FILES_FILE_PLACEHOLDER);

    if has_files && has_files_file {
        bail!(
            "cmd contains both {{files}} and {{files_file}}; use only one"
        );
    }

    if !has_files && !has_files_file {
        return Ok((cmd.to_string(), None));
    }

    if has_files {
        let mut joined = String::new();
        for (i, p) in files.iter().enumerate() {
            if i > 0 {
                joined.push(' ');
            }
            joined.push_str(&shell_quote(&p.display().to_string()));
        }
        Ok((cmd.replace(FILES_PLACEHOLDER, &joined), None))
    } else {
        let mut tmp = tempfile::Builder::new()
            .prefix("cerberus-files-")
            .tempfile()?;
        let mut content = String::new();
        for (i, p) in files.iter().enumerate() {
            if i > 0 {
                content.push('\n');
            }
            content.push_str(&p.display().to_string());
        }
        content.push('\n');
        std::io::Write::write_all(&mut tmp, content.as_bytes())?;
        let path = tmp.into_temp_path();
        let path_str = path.display().to_string();
        Ok((cmd.replace(FILES_FILE_PLACEHOLDER, &path_str), Some(path)))
    }
}

/// Validate that a `project`-scoped check does not contain file
/// placeholders.
pub fn validate_no_placeholders(cmd: &str) -> Result<()> {
    if cmd.contains(FILES_PLACEHOLDER) || cmd.contains(FILES_FILE_PLACEHOLDER) {
        bail!(
            "project-scoped check cmd contains {{files}} or {{files_file}}"
        );
    }
    Ok(())
}

/// True if the command uses either substitution placeholder.
pub fn uses_substitution(cmd: &str) -> bool {
    cmd.contains(FILES_PLACEHOLDER) || cmd.contains(FILES_FILE_PLACEHOLDER)
}

// ------------------------------------------------------------------
// Tests
// ------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_placeholders_unchanged() {
        let (s, tmp) = apply("echo hello", &[]).unwrap();
        assert_eq!(s, "echo hello");
        assert!(tmp.is_none());
    }

    #[test]
    fn files_substituted() {
        let files = vec![PathBuf::from("a.ts"), PathBuf::from("b with spaces.ts")];
        let (s, tmp) = apply("eslint {files}", &files).unwrap();
        assert_eq!(s, "eslint a.ts 'b with spaces.ts'");
        assert!(tmp.is_none());
    }

    #[test]
    fn files_file_substituted() {
        let files = vec![PathBuf::from("a.ts"), PathBuf::from("b.ts")];
        let (s, tmp) = apply("eslint --file-list {files_file}", &files).unwrap();
        assert!(s.starts_with("eslint --file-list "));
        assert!(tmp.is_some());
    }

    #[test]
    fn both_placeholders_error() {
        let r = apply("eslint {files} {files_file}", &[]);
        assert!(r.is_err());
        let msg = r.unwrap_err().to_string();
        assert!(msg.contains("both"));
    }

    #[test]
    fn validate_project_scoped_ok() {
        assert!(validate_no_placeholders("echo hello").is_ok());
        assert!(validate_no_placeholders("eslint {files}").is_err());
        assert!(validate_no_placeholders("eslint {files_file}").is_err());
    }
}
