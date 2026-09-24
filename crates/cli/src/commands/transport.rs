use crate::reply::{result_mismatch, Failure, Output};
use crate::target::Target;
use crate::views;
use shared_errors::Error;
use shared_types::{
    BranchUpstreamRequest, DeleteRemoteBranchRequest, FetchRequest, PullPolicy, PullRequest,
    PushRequest,
};
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::transport::{TransportOperation, TransportResult};

const FETCH_COMMAND: &str = "fetch";
const PULL_COMMAND: &str = "pull";
const PUSH_COMMAND: &str = "push";
const PUSH_DELETE_COMMAND: &str = "push.delete";
const SET_UPSTREAM_COMMAND: &str = "push.set_upstream";
const LOCAL_BRANCH_PREFIX: &str = "refs/heads/";
const REMOTE_TRACKING_PREFIX: &str = "refs/remotes/";
const ALL_BRANCHES_SOURCE: &str = "refs/heads/*";
const ALL_BRANCHES_DESTINATION_SUFFIX: &str = "/*";
const DELETE_REQUIRES_OID: &str = "push --delete requires --expected-remote-oid";

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum PullPolicyArg {
    FastForwardOnly,
    Rebase,
}

impl From<PullPolicyArg> for PullPolicy {
    fn from(value: PullPolicyArg) -> Self {
        match value {
            PullPolicyArg::FastForwardOnly => PullPolicy::FastForwardOnly,
            PullPolicyArg::Rebase => PullPolicy::Rebase,
        }
    }
}

pub async fn fetch(target: &Target, remote: String, prune: bool) -> Result<Output, Failure> {
    let refspec = format!(
        "+{ALL_BRANCHES_SOURCE}:{REMOTE_TRACKING_PREFIX}{remote}{ALL_BRANCHES_DESTINATION_SUFFIX}"
    );
    let request =
        FetchRequest { remote_name: remote, refspecs: vec![refspec], prune, download_tags: false };
    let result = target.transport(TransportOperation::Fetch { request }).await?;
    let TransportResult::Fetch(outcome) = &result else {
        return Err(result_mismatch(FETCH_COMMAND));
    };
    Output::new(FETCH_COMMAND, &result, views::fetch(outcome))
}

pub async fn pull(target: &Target, policy: PullPolicyArg) -> Result<Output, Failure> {
    let request = PullRequest { policy: policy.into() };
    let result = target.transport(TransportOperation::Pull { request }).await?;
    let TransportResult::Pull(outcome) = &result else {
        return Err(result_mismatch(PULL_COMMAND));
    };
    Output::new(PULL_COMMAND, &result, views::pull(outcome))
}

pub async fn push(
    target: &Target,
    remote: String,
    branch: String,
    set_upstream: bool,
    delete: bool,
    expected_remote_oid: Option<String>,
) -> Result<Output, Failure> {
    match (delete, expected_remote_oid) {
        (true, Some(expected_remote_oid)) => {
            delete_remote_branch(target, remote, branch, expected_remote_oid).await
        }
        (false, _) => publish(target, remote, branch, set_upstream).await,
        (true, None) => Err(Error::Validation { reason: DELETE_REQUIRES_OID.to_owned() }.into()),
    }
}

async fn publish(
    target: &Target,
    remote: String,
    branch: String,
    set_upstream: bool,
) -> Result<Output, Failure> {
    let request =
        PushRequest { remote_name: remote.clone(), branch_name: branch.clone(), force: false };
    let result = target.transport(TransportOperation::Push { request }).await?;
    let TransportResult::Push(outcome) = &result else {
        return Err(result_mismatch(PUSH_COMMAND));
    };
    if set_upstream {
        set_branch_upstream_after_push(target, &remote, &branch).await?;
    }
    Output::new(PUSH_COMMAND, &result, views::push(outcome))
}

async fn set_branch_upstream_after_push(
    target: &Target,
    remote: &str,
    branch: &str,
) -> Result<(), Failure> {
    let tracking_ref = format!("{REMOTE_TRACKING_PREFIX}{remote}/{branch}");
    let refspec = format!("+{LOCAL_BRANCH_PREFIX}{branch}:{tracking_ref}");
    target
        .transport(TransportOperation::Fetch {
            request: FetchRequest {
                remote_name: remote.to_owned(),
                refspecs: vec![refspec],
                prune: false,
                download_tags: false,
            },
        })
        .await?;
    let result = target
        .mutate(MutationOperation::SetBranchUpstream {
            request: BranchUpstreamRequest {
                branch_name: branch.to_owned(),
                upstream_ref: tracking_ref,
            },
        })
        .await?;
    let MutationResult::SetBranchUpstream(()) = result else {
        return Err(result_mismatch(SET_UPSTREAM_COMMAND));
    };
    Ok(())
}

async fn delete_remote_branch(
    target: &Target,
    remote: String,
    branch: String,
    expected_remote_oid: String,
) -> Result<Output, Failure> {
    let request =
        DeleteRemoteBranchRequest { remote_name: remote, branch_name: branch, expected_remote_oid };
    let result = target.transport(TransportOperation::DeleteRemoteBranch { request }).await?;
    let TransportResult::DeleteRemoteBranch(outcome) = &result else {
        return Err(result_mismatch(PUSH_DELETE_COMMAND));
    };
    Output::new(PUSH_DELETE_COMMAND, &result, views::push_delete(outcome))
}
