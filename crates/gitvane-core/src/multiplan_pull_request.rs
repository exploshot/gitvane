use std::path::PathBuf;

use providers::contract::auth::ApiToken;
use shared_errors::{PullRequestStartRejection, Result};
use shared_types::provider::ProviderProfile;
use store::SqlStore;
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::multiplan_actions::OpenPullRequestTarget;

use crate::cli_provider::{LinkedAccount, resolve_linked_account};
use crate::guarded_pull_request::{LOCAL_REF_PREFIX, PreparedPullRequest, PullRequestProposal};
use crate::repository_provider_links::{
    RepositoryLinkDiscovery, repository_link_discovery, start_refused,
};

const HEAD_OPERATION: &str = "multiplan_head_resolution";

pub struct PlannedPullRequest {
    linked: LinkedAccount,
    canonical_git_dir: PathBuf,
    remote_name: String,
    target: OpenPullRequestTarget,
}

fn linked_remote_name(
    discovery: &RepositoryLinkDiscovery,
    linked: &LinkedAccount,
) -> Result<String> {
    discovery
        .identities
        .iter()
        .find(|identity| {
            identity.full_path == linked.full_path && identity.host == linked.account.host.as_str()
        })
        .map(|identity| identity.remote_name.clone())
        .ok_or_else(|| start_refused(PullRequestStartRejection::RemoteNotLinked))
}

impl PlannedPullRequest {
    pub async fn resolve(
        sql: &SqlStore,
        target: OpenPullRequestTarget,
        remote_name: Option<String>,
    ) -> Result<Self> {
        let canonical_git_dir = git_engine::repository_identity(&target.repository_path)?;
        let discovery = repository_link_discovery(
            std::path::Path::new(&target.repository_path),
            &canonical_git_dir,
        )?;
        let linked = resolve_linked_account(sql, discovery.clone()).await?;
        let remote_name = match remote_name {
            Some(name) => name,
            None => linked_remote_name(&discovery, &linked)?,
        };
        Ok(Self { linked, canonical_git_dir, remote_name, target })
    }

    pub fn profile(&self) -> &ProviderProfile {
        &self.linked.profile
    }

    pub async fn prepare(
        self,
        sql: &SqlStore,
        token: Option<ApiToken>,
        base_branch: Option<String>,
        body: String,
        draft: bool,
    ) -> Result<PreparedPullRequest> {
        let repository = self.target.repository_path;
        let revision = format!("{LOCAL_REF_PREFIX}/{}", self.target.head_branch);
        let head_oid = run_blocking(HEAD_OPERATION, move || {
            git_engine::resolve_revision(&repository, &revision)
        })
        .await?;
        let proposal = PullRequestProposal {
            head_branch: self.target.head_branch,
            head_oid,
            base_branch,
            stack_parent: self.target.stack_parent_branch,
            remote_name: self.remote_name,
            title: self.target.title,
            body,
            draft,
        };
        PreparedPullRequest::prepare(sql, self.linked, token, self.canonical_git_dir, proposal)
            .await
    }
}
