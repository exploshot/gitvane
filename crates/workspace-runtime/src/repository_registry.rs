use crate::repository_scope::{
    GrantSource, RepositoryAdmission, RepositoryScope, repository_identity_from_directory,
};
use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};
use shared_types::remote_catalog::MAX_GRANTED_REPOSITORIES;
use shared_types::remote_path::MAX_SSH_ABSOLUTE_PATH_BYTES;
use shared_types::remote_protocol::{ProtocolText, RemoteGrantId};
use std::path::{Component, Path};
use std::sync::{Arc, Mutex, MutexGuard};

const REGISTRY_UNAVAILABLE: &str = "repository registry is unavailable";
const REGISTRY_FULL: &str = "repository registry has no free grant slot";
const PATH_NOT_ABSOLUTE: &str = "repository path must be absolute";
const PATH_TOO_LONG: &str = "repository path exceeds the supported length";
const PATH_NOT_NORMALIZED: &str = "repository path must not contain relative components";
const PATH_NOT_UTF8: &str = "repository path is not UTF-8";
const FIRST_LABEL_SUFFIX: usize = 2;
const REPOSITORY_ALREADY_GRANTED: &str = "repository is already registered under another label";

pub type RegisteredAdmission = (ProtocolText, Arc<RepositoryAdmission>);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RegisteredRepository {
    pub label: ProtocolText,
    pub repository_path: String,
    pub created: bool,
    pub grant_id: Option<RemoteGrantId>,
}

pub struct RepositoryRegistry {
    entries: Mutex<Vec<RegisteredAdmission>>,
}

impl RepositoryRegistry {
    pub fn new(initial: Vec<RegisteredAdmission>) -> Result<Self> {
        if initial.len() > MAX_GRANTED_REPOSITORIES {
            return Err(Error::Validation { reason: REGISTRY_FULL.to_owned() });
        }
        Ok(Self { entries: Mutex::new(initial) })
    }

    pub fn empty() -> Self {
        Self { entries: Mutex::new(Vec::new()) }
    }

    pub fn snapshot(&self) -> Result<Vec<RegisteredAdmission>> {
        Ok(self.entries()?.clone())
    }

    pub fn register(
        &self,
        scope: &RepositoryScope,
        label: ProtocolText,
        requested_path: &str,
    ) -> Result<RegisteredRepository> {
        let canonical = canonical_repository_path(requested_path)?;
        let repository_path = canonical
            .to_str()
            .ok_or_else(|| Error::Validation { reason: PATH_NOT_UTF8.to_owned() })?
            .to_owned();
        let mut entries = self.entries()?;
        if let Some((known, _)) =
            entries.iter().find(|(_, existing)| existing.canonical() == canonical)
        {
            if *known == label {
                return Ok(RegisteredRepository {
                    label,
                    repository_path,
                    created: false,
                    grant_id: None,
                });
            }
            return Err(Error::Validation { reason: REPOSITORY_ALREADY_GRANTED.to_owned() });
        }
        if entries.len() >= MAX_GRANTED_REPOSITORIES {
            return Err(Error::Validation { reason: REGISTRY_FULL.to_owned() });
        }
        let label = unique_label(&entries, label)?;
        scope.grant_repository_identity(
            repository_identity_from_directory(&canonical)?,
            &canonical,
            GrantSource::HostConfiguration,
        )?;
        let admission = Arc::new(scope.admit(&canonical)?);
        entries.push((label.clone(), admission));
        Ok(RegisteredRepository { label, repository_path, created: true, grant_id: None })
    }

    fn entries(&self) -> Result<MutexGuard<'_, Vec<RegisteredAdmission>>> {
        self.entries
            .lock()
            .map_err(|_| Error::Validation { reason: REGISTRY_UNAVAILABLE.to_owned() })
    }
}

fn unique_label(entries: &[RegisteredAdmission], requested: ProtocolText) -> Result<ProtocolText> {
    let base = requested.as_str();
    let candidate = std::iter::once(base.to_owned())
        .chain((FIRST_LABEL_SUFFIX..).map(|suffix| format!("{base}-{suffix}")))
        .take(MAX_GRANTED_REPOSITORIES + FIRST_LABEL_SUFFIX)
        .find(|candidate| entries.iter().all(|(known, _)| known.as_str() != candidate))
        .ok_or_else(|| Error::Validation { reason: REGISTRY_FULL.to_owned() })?;
    ProtocolText::try_from(candidate)
}

fn canonical_repository_path(requested: &str) -> Result<std::path::PathBuf> {
    let path = Path::new(requested);
    if !path.is_absolute() {
        return Err(Error::Validation { reason: PATH_NOT_ABSOLUTE.to_owned() });
    }
    if requested.len() > MAX_SSH_ABSOLUTE_PATH_BYTES {
        return Err(Error::Validation { reason: PATH_TOO_LONG.to_owned() });
    }
    if path.components().any(|part| matches!(part, Component::ParentDir | Component::CurDir)) {
        return Err(Error::Validation { reason: PATH_NOT_NORMALIZED.to_owned() });
    }
    std::fs::canonicalize(path).map_err(|_| Error::RepositoryNotFound { path: path.to_path_buf() })
}
