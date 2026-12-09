use providers::contract::auth::ApiToken;
use shared_errors::Error;
use shared_types::provider::ProviderProfile;
use store::SqlStore;
use workspace_runtime::multiplan_actions::OpenPullRequestTarget;

use crate::cli_provider::resolve_linked_account;
use crate::guarded_pull_request::{PreparedPullRequest, PullRequestProposal};
use crate::repository_provider_links::repository_link_discovery;

pub async fn prepare_multiplan_pull_request<Failure: From<Error>>(
    sql: &SqlStore,
    target: OpenPullRequestTarget,
    remote_name: Option<String>,
    token: impl FnOnce(&ProviderProfile) -> Result<Option<ApiToken>, Failure>,
    base_branch: Option<String>,
    body: String,
    draft: bool,
) -> Result<PreparedPullRequest, Failure> {
    let canonical_git_dir = git_engine::repository_identity(&target.repository_path)?;
    let discovery = repository_link_discovery(
        std::path::Path::new(&target.repository_path),
        &canonical_git_dir,
    )?;
    let linked = resolve_linked_account(sql, discovery).await?;
    let token = token(&linked.profile)?;
    let proposal = PullRequestProposal {
        head_branch: target.head_branch,
        head_oid: target.head_oid,
        base_branch,
        stack_parent: target.stack_parent_branch,
        remote_name,
        title: target.title,
        body,
        draft,
    };
    Ok(PreparedPullRequest::prepare(sql, linked, token, canonical_git_dir, proposal).await?)
}
