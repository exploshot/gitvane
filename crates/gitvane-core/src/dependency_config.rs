use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use dependency_insights::config_export::{CONFIG_PATHS, ExportContext, export};
pub use dependency_insights::config_export::{
    ConfigFile, ConfigNote, ConfigSection, ConfigTool, Unavailable,
};
use shared_errors::{Error, Result};
use shared_types::{DependencyInsight, Ecosystem};
use store::SqlStore;

use crate::dependency_policy;

const PREVIEW_OPERATION: &str = "dependency_config_preview";
const CARGO_MANIFEST: &str = "Cargo.toml";
const NPM_MANIFEST: &str = "package.json";
const MAX_CONFIG_BYTES: u64 = 1_048_576;
const SECONDS_PER_DAY: u64 = 86_400;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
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

pub fn today() -> Result<i64> {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|source| Error::Repo {
        operation: PREVIEW_OPERATION,
        path: None,
        detail: source.to_string(),
    })?;
    i64::try_from(elapsed.as_secs() / SECONDS_PER_DAY).map_err(|source| Error::Repo {
        operation: PREVIEW_OPERATION,
        path: None,
        detail: source.to_string(),
    })
}

pub fn advisory_npm_packages(direct: &[DependencyInsight]) -> BTreeSet<String> {
    direct
        .iter()
        .filter(|insight| {
            insight.identity.ecosystem == Ecosystem::Npm
                && insight.findings.iter().any(|finding| !finding.withdrawn)
        })
        .map(|insight| insight.identity.name.clone())
        .collect()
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
    advisory_packages: BTreeSet<String>,
) -> Result<ConfigPreview> {
    let mut existing = BTreeMap::new();
    let mut unreadable = BTreeMap::new();
    for relative in CONFIG_PATHS {
        match read_existing(root, relative) {
            Ok(Some(text)) => {
                existing.insert(relative.to_owned(), text);
            }
            Ok(None) => {}
            Err(error) => {
                unreadable.insert(relative.to_owned(), error.to_string());
            }
        }
    }
    let context =
        ExportContext { ecosystems: detected(root)?, existing, unreadable, advisory_packages };
    let state = dependency_policy::read(store, common_directory)?;
    Ok(ConfigPreview { sections: export(&state, &context, today) })
}
