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
    FileContents,
    Threads,
    CiChecks,
    Commits,
}

impl SnapshotResource {
    pub const ALL: [Self; 6] = [
        Self::Metadata,
        Self::FilesAndDiff,
        Self::FileContents,
        Self::Threads,
        Self::CiChecks,
        Self::Commits,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Metadata => "metadata",
            Self::FilesAndDiff => "files-and-diff",
            Self::FileContents => "file-contents",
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
    pub validator: Option<String>,
    pub fetched_at: Option<i64>,
    pub complete: bool,
    pub synced_head: Option<String>,
    pub server_cursor_at: Option<i64>,
    pub swept_at: Option<i64>,
}

impl SnapshotResourceState {
    pub const fn pending(resource: SnapshotResource) -> Self {
        Self {
            resource,
            cursor: None,
            validator: None,
            fetched_at: None,
            complete: false,
            synced_head: None,
            server_cursor_at: None,
            swept_at: None,
        }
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
    pub pinned: bool,
    pub opened_at: i64,
}

impl PullRequestSnapshotManifest {
    pub fn available_offline(&self, cached_head_oid: &str) -> bool {
        self.head_oid == cached_head_oid
            && SnapshotResource::ALL.iter().all(|wanted| {
                self.resources.iter().any(|state| state.resource == *wanted && state.complete)
            })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestSnapshotStatus {
    pub manifest: PullRequestSnapshotManifest,
    pub available_offline: bool,
}

pub const DELTA_WIRE_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SnapshotMark {
    pub validator: Option<String>,
    pub cursor: Option<String>,
    pub server_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SnapshotUpsert<T> {
    pub id: String,
    pub provider_version: Option<String>,
    pub body: T,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SnapshotDelta<T> {
    pub resource: SnapshotResource,
    pub synced_head: String,
    pub mark: SnapshotMark,
    pub upserts: Vec<SnapshotUpsert<T>>,
    pub deletes: Vec<String>,
    pub replace: bool,
}
