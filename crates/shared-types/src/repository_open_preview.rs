use serde::{Deserialize, Serialize};

use crate::{BranchRef, RemoteEntry, RepositoryStatus};

pub const REPOSITORY_OPEN_PREVIEW_SCHEMA_VERSION: u8 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryOpenPreview {
    pub schema_version: u8,
    pub repository_id: String,
    pub branches: Vec<BranchRef>,
    pub remotes: Vec<RemoteEntry>,
    pub tags: Vec<String>,
    pub status: Option<RepositoryStatus>,
}

impl RepositoryOpenPreview {
    pub fn empty(repository_id: String) -> Self {
        Self {
            schema_version: REPOSITORY_OPEN_PREVIEW_SCHEMA_VERSION,
            repository_id,
            branches: Vec::new(),
            remotes: Vec::new(),
            tags: Vec::new(),
            status: None,
        }
    }

    pub fn belongs_to(&self, repository_id: &str) -> bool {
        self.schema_version == REPOSITORY_OPEN_PREVIEW_SCHEMA_VERSION
            && self.repository_id == repository_id
    }
}
