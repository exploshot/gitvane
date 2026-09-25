use crate::reply::{result_mismatch, Failure, Output};
use crate::target::Target;
use crate::views;
use clap::Args;
use providers::token_credentials::EnvFileCredentialSource;
use shared_errors::Error;
use shared_types::{
    BranchUpstreamRequest, DeleteRemoteBranchRequest, FetchRequest, PullPolicy, PullRequest,
    PushRequest,
};
use std::path::PathBuf;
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
const TOKEN_FLAGS_CONFLICT: &str = "token flags conflict";
const INVALID_PUSH_REFSPEC: &str = "push refspec requires source and destination branches";

#[derive(Debug, Clone, Default, Args, PartialEq, Eq)]
pub struct TokenArgs {
    #[arg(long, value_name = "VAR", value_parser = crate::parse_text, conflicts_with = "token_file")]
    pub token_env: Option<String>,
    #[arg(long, value_name = "PATH", value_parser = crate::parse_path, conflicts_with = "token_env")]
    pub token_file: Option<PathBuf>,
}

impl TokenArgs {
    pub fn selected(&self) -> bool {
        self.token_env.is_some() || self.token_file.is_some()
    }

    pub fn source(
        &self,
        remote: git_engine::RemoteIdentity,
        intent: git_engine::RemoteIntent,
    ) -> Result<Option<EnvFileCredentialSource>, Failure> {
        match (&self.token_env, &self.token_file) {
            (Some(name), None) => {
                Ok(Some(EnvFileCredentialSource::from_env(remote, intent, name)?))
            }
            (None, Some(path)) => {
                Ok(Some(EnvFileCredentialSource::from_file(remote, intent, path)?))
            }
            (None, None) => Ok(None),
            (Some(_), Some(_)) => {
                Err(Error::Validation { reason: TOKEN_FLAGS_CONFLICT.to_owned() }.into())
            }
        }
    }

    pub fn provider_token(
        &self,
        profile: &shared_types::provider::ProviderProfile,
    ) -> Result<Option<providers::contract::auth::ApiToken>, Failure> {
        if !self.selected() {
            return Ok(None);
        }
        let remote = git_engine::RemoteIdentity::parse(&profile.account.web_origin)?;
        match self.source(remote.clone(), git_engine::RemoteIntent::Fetch)? {
            Some(source) => Ok(Some(source.provider_token_for(&remote)?)),
            None => Ok(None),
        }
    }
}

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

pub async fn fetch(
    target: &Target,
    remote: String,
    prune: bool,
    token: &TokenArgs,
) -> Result<Output, Failure> {
    let refspec = format!(
        "+{ALL_BRANCHES_SOURCE}:{REMOTE_TRACKING_PREFIX}{remote}{ALL_BRANCHES_DESTINATION_SUFFIX}"
    );
    let request =
        FetchRequest { remote_name: remote, refspecs: vec![refspec], prune, download_tags: false };
    let result = target.transport(TransportOperation::Fetch { request }, token).await?;
    let TransportResult::Fetch(outcome) = &result else {
        return Err(result_mismatch(FETCH_COMMAND));
    };
    Output::new(FETCH_COMMAND, &result, views::fetch(outcome))
}

pub async fn pull(
    target: &Target,
    policy: PullPolicyArg,
    token: &TokenArgs,
) -> Result<Output, Failure> {
    let request = PullRequest { policy: policy.into() };
    let result = target.transport(TransportOperation::Pull { request }, token).await?;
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
    token: &TokenArgs,
) -> Result<Output, Failure> {
    match (delete, expected_remote_oid) {
        (true, Some(expected_remote_oid)) => {
            delete_remote_branch(target, remote, branch, expected_remote_oid, token).await
        }
        (false, expected) => publish(target, remote, branch, set_upstream, expected, token).await,
        (true, None) => Err(Error::Validation { reason: DELETE_REQUIRES_OID.to_owned() }.into()),
    }
}

async fn publish(
    target: &Target,
    remote: String,
    branch: String,
    set_upstream: bool,
    expected_remote_oid: Option<String>,
    token: &TokenArgs,
) -> Result<Output, Failure> {
    let (source_branch, destination_branch, explicit_refspec) = match branch.split_once(':') {
        Some((source, destination)) if !source.is_empty() && !destination.is_empty() => {
            (source.to_owned(), destination.to_owned(), true)
        }
        Some(_) => {
            return Err(Error::Validation { reason: INVALID_PUSH_REFSPEC.to_owned() }.into());
        }
        None => (branch.clone(), branch, false),
    };
    let operation = if explicit_refspec || expected_remote_oid.is_some() {
        TransportOperation::PushRefspec {
            request: shared_types::PushRefspecRequest {
                remote_name: remote.clone(),
                source_branch: source_branch.clone(),
                destination_branch: destination_branch.clone(),
                expected_remote_oid,
            },
        }
    } else {
        TransportOperation::Push {
            request: PushRequest {
                remote_name: remote.clone(),
                branch_name: source_branch.clone(),
                force: false,
            },
        }
    };
    let result = target.transport(operation, token).await?;
    let outcome = match &result {
        TransportResult::Push(outcome) | TransportResult::PushRefspec(outcome) => outcome,
        _ => return Err(result_mismatch(PUSH_COMMAND)),
    };
    if set_upstream {
        set_branch_upstream_after_push(target, &remote, &source_branch, &destination_branch, token)
            .await?;
    }
    Output::new(PUSH_COMMAND, &result, views::push(outcome))
}

async fn set_branch_upstream_after_push(
    target: &Target,
    remote: &str,
    source_branch: &str,
    destination_branch: &str,
    token: &TokenArgs,
) -> Result<(), Failure> {
    let tracking_ref = format!("{REMOTE_TRACKING_PREFIX}{remote}/{destination_branch}");
    let refspec = format!("+{LOCAL_BRANCH_PREFIX}{destination_branch}:{tracking_ref}");
    target
        .transport(
            TransportOperation::Fetch {
                request: FetchRequest {
                    remote_name: remote.to_owned(),
                    refspecs: vec![refspec],
                    prune: false,
                    download_tags: false,
                },
            },
            token,
        )
        .await?;
    let result = target
        .mutate(MutationOperation::SetBranchUpstream {
            request: BranchUpstreamRequest {
                branch_name: source_branch.to_owned(),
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
    token: &TokenArgs,
) -> Result<Output, Failure> {
    let request =
        DeleteRemoteBranchRequest { remote_name: remote, branch_name: branch, expected_remote_oid };
    let result =
        target.transport(TransportOperation::DeleteRemoteBranch { request }, token).await?;
    let TransportResult::DeleteRemoteBranch(outcome) = &result else {
        return Err(result_mismatch(PUSH_DELETE_COMMAND));
    };
    Output::new(PUSH_DELETE_COMMAND, &result, views::push_delete(outcome))
}
