use shared_errors::{DependencyInsightsRejection, Error, Result};
use shared_types::dependency_insights::{MAX_DEPENDENCY_PATH_BYTES, SourceSpan};

use super::CargoAnalysisInput;

pub const MAX_CARGO_DOCUMENT_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_CARGO_TOML_DEPTH: usize = 32;
pub const MAX_CARGO_TOML_NODES: usize = 200_000;
pub(super) const DEPENDENCY_LIMIT: &str = "dependency count exceeds the analysis limit";
const DOCUMENT_LIMIT: &str = "TOML document exceeds the byte limit";
const STRUCTURE_LIMIT: &str = "TOML structure exceeds the depth or node limit";
const INVALID_PATH: &str = "path is not a bounded repository-relative path";
const INVALID_SPAN: &str = "parser span is outside the source document";
const CARGO_MANIFEST: &str = "Cargo.toml";
const CARGO_LOCKFILE: &str = "Cargo.lock";
const FIRST_SOURCE_POSITION: usize = 1;
const INVALID_TOML: &str = "invalid TOML syntax";

pub(super) fn manifest_error(path: &str, detail: impl Into<String>) -> Error {
    Error::DependencyInsights {
        reason: DependencyInsightsRejection::ManifestParseFailed {
            manifest: path.to_owned(),
            detail: detail.into(),
        },
    }
}

pub(super) fn lockfile_error(path: &str, detail: impl Into<String>) -> Error {
    Error::DependencyInsights {
        reason: DependencyInsightsRejection::LockfileParseFailed {
            lockfile: path.to_owned(),
            detail: detail.into(),
        },
    }
}

pub(super) fn validate_scope(input: &CargoAnalysisInput<'_>) -> Result<()> {
    validate_path(input.manifest_path, false)
        .map_err(|detail| manifest_error(CARGO_MANIFEST, detail))?;
    validate_path(input.workspace_root, true)
        .map_err(|detail| manifest_error(input.manifest_path, detail))?;
    let prefix = if input.workspace_root.is_empty() {
        String::new()
    } else {
        format!("{}/", input.workspace_root)
    };
    if !input.manifest_path.starts_with(&prefix)
        || input.manifest_path.rsplit('/').next() != Some(CARGO_MANIFEST)
    {
        return Err(manifest_error(input.manifest_path, INVALID_PATH));
    }
    if let Some(lock) = input.lockfile {
        validate_path(lock.path, false).map_err(|detail| lockfile_error(CARGO_LOCKFILE, detail))?;
        if lock.path != format!("{prefix}{CARGO_LOCKFILE}") {
            return Err(lockfile_error(lock.path, INVALID_PATH));
        }
    }
    Ok(())
}

fn validate_path(path: &str, allow_empty: bool) -> std::result::Result<(), &'static str> {
    if allow_empty && path.is_empty() {
        return Ok(());
    }
    if path.len() > MAX_DEPENDENCY_PATH_BYTES
        || path.contains(['\\', ':'])
        || path.chars().any(char::is_control)
        || path.split('/').any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(INVALID_PATH);
    }
    Ok(())
}

pub(super) fn validate_document(text: &str) -> std::result::Result<(), &'static str> {
    if text.len() > MAX_CARGO_DOCUMENT_BYTES {
        return Err(DOCUMENT_LIMIT);
    }
    let value: toml::Value = toml::from_str(text).map_err(|_| INVALID_TOML)?;
    let mut pending = vec![(&value, 0)];
    let mut count = 0;
    while let Some((node, depth)) = pending.pop() {
        count += 1;
        if count > MAX_CARGO_TOML_NODES || depth > MAX_CARGO_TOML_DEPTH {
            return Err(STRUCTURE_LIMIT);
        }
        match node {
            toml::Value::Table(table) => {
                pending.extend(table.values().map(|value| (value, depth + 1)));
            }
            toml::Value::Array(values) => {
                pending.extend(values.iter().map(|value| (value, depth + 1)));
            }
            _ => {}
        }
        if pending.len() > MAX_CARGO_TOML_NODES {
            return Err(STRUCTURE_LIMIT);
        }
    }
    Ok(())
}

pub(super) struct SourceMap<'a> {
    text: &'a str,
    line_starts: Vec<usize>,
}

impl<'a> SourceMap<'a> {
    pub fn new(text: &'a str) -> Self {
        let mut line_starts = vec![0];
        line_starts.extend(
            text.bytes().enumerate().filter_map(|(index, byte)| {
                (byte == b'\n').then_some(index + FIRST_SOURCE_POSITION)
            }),
        );
        Self { text, line_starts }
    }

    pub fn span(
        &self,
        range: std::ops::Range<usize>,
    ) -> std::result::Result<SourceSpan, &'static str> {
        if range.start >= range.end || self.text.get(range.clone()).is_none() {
            return Err(INVALID_SPAN);
        }
        let line = self.line_starts.partition_point(|start| *start <= range.start);
        let index = line.checked_sub(FIRST_SOURCE_POSITION).ok_or(INVALID_SPAN)?;
        let line_start = self.line_starts.get(index).ok_or(INVALID_SPAN)?;
        let column = range.start - line_start + FIRST_SOURCE_POSITION;
        Ok(SourceSpan {
            byte_start: u32::try_from(range.start).map_err(|_| INVALID_SPAN)?,
            byte_end: u32::try_from(range.end).map_err(|_| INVALID_SPAN)?,
            line: u32::try_from(line).map_err(|_| INVALID_SPAN)?,
            column: u32::try_from(column).map_err(|_| INVALID_SPAN)?,
        })
    }
}
