use std::path::{Path, PathBuf};

use providers::contract::auth::ApiToken;
use shared_errors::{Error, PullRequestStartRejection, Result};
use shared_types::provider::ProviderProfile;
use store::SqlStore;
use workspace_runtime::blocking::run_blocking;

use crate::cli_provider::{
    CreatedPullRequest, LinkedAccount, PullRequestCreation, resolve_linked_account,
};
use crate::repository_provider_links::{
    RemoteBranchReviewSnapshotOutcome, repository_link_discovery, require_remote_url_linked,
    snapshot_remote_branch_review_at, start_refused,
};

pub const DEFAULT_REMOTE_NAME: &str = "origin";
const REMOTE_REF_PREFIX: &str = "refs/remotes";
const REPOSITORY_PATH_NOT_UTF8: &str = "repository path is not UTF-8";
const SNAPSHOT_OPERATION: &str = "multiplan_remote_branch_snapshot";

pub struct BranchPullRequest<'a> {
    pub head_branch: String,
    pub base_branch: Option<String>,
    pub title: String,
    pub body: String,
    pub draft: bool,
    pub remote_name: &'a str,
}

pub struct LinkedBranchRepository {
    linked: LinkedAccount,
    canonical_git_dir: PathBuf,
}

impl LinkedBranchRepository {
    pub async fn resolve(sql: &SqlStore, repository_path: &Path) -> Result<Self> {
        let checkout = repository_path
            .to_str()
            .ok_or_else(|| Error::Validation { reason: REPOSITORY_PATH_NOT_UTF8.to_owned() })?;
        let canonical_git_dir = git_engine::repository_identity(checkout)?;
        let discovery = repository_link_discovery(repository_path, &canonical_git_dir)?;
        let linked = resolve_linked_account(sql, discovery).await?;
        Ok(Self { linked, canonical_git_dir })
    }

    pub fn profile(&self) -> &ProviderProfile {
        &self.linked.profile
    }

    pub async fn create_pull_request(
        &self,
        sql: &SqlStore,
        token: Option<ApiToken>,
        request: BranchPullRequest<'_>,
    ) -> Result<CreatedPullRequest> {
        let connection = self.linked.connect(token)?;
        let base_branch = match request.base_branch {
            Some(base) => base,
            None => self.linked.default_branch(sql, &connection).await?,
        };
        if request.head_branch == base_branch {
            return Err(start_refused(PullRequestStartRejection::DefaultBranch));
        }
        let remote_ref =
            format!("{REMOTE_REF_PREFIX}/{}/{}", request.remote_name, request.head_branch);
        let canonical = self.canonical_git_dir.clone();
        let snapshot = run_blocking(SNAPSHOT_OPERATION, move || {
            snapshot_remote_branch_review_at(&canonical, remote_ref)
        })
        .await?;
        let RemoteBranchReviewSnapshotOutcome::Snapshot(snapshot) = snapshot else {
            return Err(start_refused(PullRequestStartRejection::RemoteNotLinked));
        };
        require_remote_url_linked(
            &snapshot.remote_url,
            self.linked.account.host.as_str(),
            &self.linked.account.origin,
            &self.linked.full_path,
        )?;
        let creation = PullRequestCreation {
            head_branch: request.head_branch,
            base_branch,
            head_oid: snapshot.observed_oid,
            title: request.title,
            body: request.body,
            draft: request.draft,
        };
        self.linked.create_pull_request(sql, &connection, &creation).await
    }
}
