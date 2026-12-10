#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestSnapshotKey {
    pub provider_repository_id: String,
    pub number: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SnapshotResource {
    Metadata,
    FilesAndDiff,
    Threads,
    CiChecks,
    Commits,
}

impl SnapshotResource {
    pub const ALL: [Self; 5] =
        [Self::Metadata, Self::FilesAndDiff, Self::Threads, Self::CiChecks, Self::Commits];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Metadata => "metadata",
            Self::FilesAndDiff => "files-and-diff",
            Self::Threads => "threads",
            Self::CiChecks => "ci-checks",
            Self::Commits => "commits",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SnapshotResourceState {
    pub resource: SnapshotResource,
    pub cursor: Option<String>,
    pub fetched_at: Option<i64>,
    pub complete: bool,
}

impl SnapshotResourceState {
    pub const fn pending(resource: SnapshotResource) -> Self {
        Self { resource, cursor: None, fetched_at: None, complete: false }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestSnapshotManifest {
    pub key: PullRequestSnapshotKey,
    pub provider_account_id: String,
    pub head_oid: String,
    pub base_oid: Option<String>,
    pub pinned_at: i64,
    pub resources: Vec<SnapshotResourceState>,
}

impl PullRequestSnapshotManifest {
    pub fn available_offline(&self) -> bool {
        SnapshotResource::ALL.iter().all(|wanted| {
            self.resources.iter().any(|state| state.resource == *wanted && state.complete)
        })
    }
}
