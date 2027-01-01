pub const PURGE_REPORTED_PATH_LIMIT: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum PathMatcher {
    Exact { path: Vec<u8> },
    Directory { path: Vec<u8> },
    Glob { pattern: Vec<u8> },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum RefScope {
    All,
    Explicit { refs: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum SecretPattern {
    Literal { bytes: Vec<u8> },
    Regex { pattern: Vec<u8> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PruneEmpty {
    Drop,
    Keep,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PurgeRequest {
    pub paths: Vec<PathMatcher>,
    pub refs: RefScope,
    pub replace_text: Vec<SecretPattern>,
    pub prune_empty: PruneEmpty,
    pub dry_run: bool,
    pub add_to_gitignore: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_plan_fingerprint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RefChange {
    pub ref_name: String,
    pub old_oid: String,
    pub new_oid: String,
    pub backup_ref: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteRef {
    pub remote: String,
    pub branch: String,
    pub ref_name: String,
    pub old_remote_oid: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PurgeReport {
    pub purge_id: String,
    pub plan_fingerprint: Option<String>,
    pub commits_scanned: usize,
    pub commits_rewritten: usize,
    pub commits_dropped: usize,
    pub blobs_removed: usize,
    pub removed_path_count: usize,
    pub removed_paths: Vec<String>,
    pub blobs_redacted: usize,
    pub refs_updated: Vec<RefChange>,
    pub signatures_dropped: usize,
    pub remotes_containing: Vec<RemoteRef>,
}

impl PurgeReport {
    pub fn reported_paths(&self, remainder: impl FnOnce(usize) -> String) -> Vec<String> {
        let shown = self.removed_paths.len().min(PURGE_REPORTED_PATH_LIMIT);
        self.removed_paths[..shown]
            .iter()
            .map(|path| crate::text_safety::sanitize(path))
            .chain(self.removed_path_count.checked_sub(shown).filter(|n| *n > 0).map(remainder))
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PurgeManifest {
    pub purge_id: String,
    pub refs: Vec<RefChange>,
    pub request: PurgeRequest,
    pub timestamp_unix_seconds: i64,
    pub signed_commit_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaces_text: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PurgeFinalized {
    pub removed_reflogs: Vec<String>,
    pub kept_unchecked: Vec<KeptContent>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KeptContent {
    pub sources: Vec<String>,
    pub place: KeptPlace,
    pub path: String,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub enum KeptPlace {
    ProtectedPack,
    PartialClonePack,
    OtherRepository,
}
