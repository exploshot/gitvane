use std::collections::BTreeMap;
use std::io;
use std::path::Path;

use dependency_insights::config_export::{CONFIG_PATHS, ExportContext, export};
pub use dependency_insights::config_export::{ConfigFile, ConfigSection, ConfigTool};
use shared_errors::{Error, Result};
use shared_types::Ecosystem;
use store::SqlStore;

use crate::dependency_policy;

const PREVIEW_OPERATION: &str = "dependency_config_preview";
const CARGO_MANIFEST: &str = "Cargo.toml";
const NPM_MANIFEST: &str = "package.json";
const MAX_CONFIG_BYTES: u64 = 1_048_576;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigPreview {
    pub sections: Vec<ConfigSection>,
}

fn failure(path: &Path, source: io::Error) -> Error {
    Error::Repo {
        operation: PREVIEW_OPERATION,
        path: Some(path.to_owned()),
        detail: source.to_string(),
    }
}

fn read_existing(root: &Path, relative: &str) -> Result<Option<String>> {
    git_engine::read_project_file(root, relative, MAX_CONFIG_BYTES)
}

fn detected(root: &Path) -> Result<Vec<Ecosystem>> {
    let mut ecosystems = Vec::new();
    for (manifest, ecosystem) in
        [(CARGO_MANIFEST, Ecosystem::CratesIo), (NPM_MANIFEST, Ecosystem::Npm)]
    {
        let target = root.join(manifest);
        if target.try_exists().map_err(|source| failure(&target, source))? {
            ecosystems.push(ecosystem);
        }
    }
    Ok(ecosystems)
}

pub fn preview(
    store: &SqlStore,
    common_directory: &Path,
    root: &Path,
    today: i64,
) -> Result<ConfigPreview> {
    let mut existing = BTreeMap::new();
    for relative in CONFIG_PATHS {
        if let Some(text) = read_existing(root, relative)? {
            existing.insert(relative.to_owned(), text);
        }
    }
    let context = ExportContext { ecosystems: detected(root)?, existing };
    let state = dependency_policy::read(store, common_directory)?;
    Ok(ConfigPreview { sections: export(&state, &context, today) })
}
