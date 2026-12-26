use std::path::PathBuf;
use std::sync::Arc;

use providers::contract::auth::ApiToken;
use shared_errors::Error;
use shared_types::provider::ProviderProfile;
use store::SqlStore;
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::multiplan_actions::open_pull_request_target;

use crate::cli_provider::resolve_linked_account;
use crate::guarded_pull_request::{
    PlanLink, PreparedPullRequest, PullRequestProposal, discover_remotes,
};

const IDENTITY_OPERATION: &str = "multiplan_repository_identity";

pub struct MultiplanPullRequestRequest {
    pub multiplan_id: String,
    pub pr_key: String,
    pub revision: i64,
    pub content_hash: String,
    pub remote_name: Option<String>,
    pub base_branch: Option<String>,
    pub body: String,
    pub draft: bool,
}

pub async fn prepare_multiplan_pull_request<Failure: From<Error>>(
    sql: &Arc<SqlStore>,
    request: MultiplanPullRequestRequest,
    token: impl FnOnce(&ProviderProfile) -> Result<Option<ApiToken>, Failure>,
) -> Result<(PathBuf, PreparedPullRequest), Failure> {
    let target = open_pull_request_target(
        sql,
        &request.multiplan_id,
        &request.pr_key,
        request.revision,
        &request.content_hash,
    )
    .await?;
    let repository_path = PathBuf::from(&target.repository_path);
    let identity_path = target.repository_path.clone();
    let canonical_git_dir =
        run_blocking(IDENTITY_OPERATION, move || git_engine::repository_identity(&identity_path))
            .await?;
    let discovery = discover_remotes(&repository_path, &canonical_git_dir).await?;
    let linked = resolve_linked_account(sql, discovery.clone()).await?;
    let token = token(&linked.profile)?;
    let proposal = PullRequestProposal {
        head_branch: target.head_branch,
        head_oid: target.head_oid,
        base_branch: request.base_branch,
        stack_parent: target.stack_parent_branch,
        remote_name: request.remote_name,
        title: target.title,
        body: request.body,
        draft: request.draft,
    };
    let undescribed = proposal.body.is_empty();
    let mut prepared = PreparedPullRequest::prepare(
        sql,
        linked,
        token,
        canonical_git_dir,
        Some(discovery),
        proposal,
    )
    .await?;
    if undescribed {
        prepared.describe_from_repository(&repository_path, None).await?;
    }
    let plan_link = PlanLink { multiplan_id: request.multiplan_id, pr_key: request.pr_key };
    Ok((repository_path, prepared.with_plan_link(plan_link)))
}
