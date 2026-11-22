use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};

use dependency_insights::config_export::export;
pub use dependency_insights::config_export::{ConfigFile, ConfigSection, ConfigTool};
use shared_errors::{Error, Result};
use store::SqlStore;

use crate::dependency_policy;

const PREVIEW_OPERATION: &str = "dependency_config_preview";
const WRITE_OPERATION: &str = "dependency_config_write";
const PATH_OUTSIDE_ROOT: &str = "project config path leaves the repository root";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigPreview {
    pub sections: Vec<ConfigSection>,
    pub existing: Vec<String>,
}

fn failure(operation: &'static str, path: &Path, source: std::io::Error) -> Error {
    Error::Repo { operation, path: Some(path.to_owned()), detail: source.to_string() }
}

fn outside_root() -> Error {
    Error::Validation { reason: PATH_OUTSIDE_ROOT.to_owned() }
}

fn contained(relative: &str) -> Result<&Path> {
    let path = Path::new(relative);
    let normal = path.components().all(|part| matches!(part, Component::Normal(_)));
    if relative.is_empty() || !normal {
        return Err(outside_root());
    }
    Ok(path)
}

pub fn preview(
    store: &SqlStore,
    common_directory: &Path,
    root: &Path,
    today: i64,
) -> Result<ConfigPreview> {
    let sections = export(&dependency_policy::read(store, common_directory)?, today)?;
    let mut existing = Vec::new();
    for file in sections.iter().flat_map(|section| &section.files) {
        let target = root.join(contained(&file.path)?);
        if target.try_exists().map_err(|source| failure(PREVIEW_OPERATION, &target, source))? {
            existing.push(file.path.clone());
        }
    }
    Ok(ConfigPreview { sections, existing })
}

fn write_one(root: &Path, file: &ConfigFile) -> Result<PathBuf> {
    let target = root.join(contained(&file.path)?);
    let parent = target.parent().ok_or_else(outside_root)?;
    fs::create_dir_all(parent).map_err(|source| failure(WRITE_OPERATION, parent, source))?;
    let resolved =
        parent.canonicalize().map_err(|source| failure(WRITE_OPERATION, parent, source))?;
    if !resolved.starts_with(root) {
        return Err(outside_root());
    }
    let mut staged = tempfile::NamedTempFile::new_in(&resolved)
        .map_err(|source| failure(WRITE_OPERATION, &resolved, source))?;
    staged
        .write_all(file.content.as_bytes())
        .map_err(|source| failure(WRITE_OPERATION, &target, source))?;
    staged.persist(&target).map_err(|source| failure(WRITE_OPERATION, &target, source.error))?;
    Ok(target)
}

pub fn write(root: &Path, files: &[ConfigFile]) -> Result<usize> {
    let root = root.canonicalize().map_err(|source| failure(WRITE_OPERATION, root, source))?;
    files
        .iter()
        .map(|file| write_one(&root, file))
        .collect::<Result<Vec<_>>>()
        .map(|done| done.len())
}
