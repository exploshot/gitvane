use super::REMOTE_VALUE;
use crate::lfs_checkout::{LfsPushArgs, with_push_permission};
use crate::reply::{
    Failure, Output, expect_mutation, expect_read, expect_variant, with_files_in_the_way_hint,
};
use crate::target::{Target, TransportResponse};
use crate::views;
use clap::Args;
use providers::token_credentials::EnvFileCredentialSource;
use serde::Serialize;
use shared_errors::Error;
use shared_errors::{ErrorClass, SwitchMutationContext, SwitchMutationRefusal};
use shared_types::{
    BranchRef, BranchUpstreamRequest, DeleteRemoteBranchRequest, FetchRequest, LfsAllowance,
    MissingContents, PullPolicy, PullRefusalReason, PullRequest, PullStatus, PushRefspecRequest,
    RefKind, RemoteCommitLoss, StashPopRequest, StashSaveRequest, SwitchChangesChoice,
    SwitchReturnOutcome, SwitchReturnStatus, SwitchWithChangesRequest,
};
use std::path::PathBuf;
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::reads::ReadOperation;
use workspace_runtime::transport::{TransportOperation, TransportResult};

const FETCH_COMMAND: &str = "fetch";
const PULL_COMMAND: &str = "pull";
const PUSH_COMMAND: &str = "push";
const SWITCH_REFUSED_CODE: &str = "switch_mutation_refused";
const PULL_STASH_HELP: &str = "Stash local changes that block the pull, and leave them stashed";
const PULL_CARRY_HELP: &str = "Carry local changes along when they block the pull";
const PULL_UNTRACKED_HELP: &str = "Agree to stash all untracked files if any would be overwritten";
const LFS_SKIP_PUSH_ENV: &str = "GIT_LFS_SKIP_PUSH";
const LFS_TRUE_VALUES: [&str; 5] = ["true", "1", "on", "yes", "t"];
const PUSH_ALL_REMOTES_COMMAND: &str = "push.all_remotes";
const PUSH_DELETE_COMMAND: &str = "push.delete";
const SET_UPSTREAM_COMMAND: &str = "push.set_upstream";
const LOCAL_BRANCH_PREFIX: &str = "refs/heads/";
const REMOTE_TRACKING_PREFIX: &str = "refs/remotes/";
const FULL_REF_PREFIX: &str = "refs/";
const FETCH_REFSPEC_REQUIRED: &str = "remote has no configured fetch refspec";
const PULL_POLICY_REQUIRED: &str = "pull requires --policy, pull.rebase=true, or pull.ff=only";
const TOKEN_FLAGS_CONFLICT: &str = "token flags conflict";
const INVALID_PUSH_REFSPEC: &str = "push refspec requires source and destination branches";
const SET_UPSTREAM_NON_BRANCH_DESTINATION: &str =
    "--set-upstream requires a branch destination, not a full ref";
const PUSH_BRANCH_REQUIRED: &str = "push to a remote requires a branch";
const NO_PUSH_REMOTES: &str = "repository has no remote to push to";
const TOKEN_SOURCE_MISSING: &str = "the selected token source is unavailable";
const UPSTREAM_FETCH_ADVISORY: &str = "upstream fetch failed";
const OID_VALUE: &str = "OID";
const FETCH_REMOTE_HELP: &str =
    "Remote to fetch from; defaults to the branch upstream remote, else origin";

#[derive(Debug, Args, PartialEq, Eq)]
pub struct PushArgs {
    #[arg(help = "Remote to push to; defaults to the current branch upstream remote; with --set-upstream and no branch, the configured push remote or origin", value_name = REMOTE_VALUE, value_parser = crate::parse_text)]
    pub remote_name: Option<String>,
    #[arg(help = "Local branch/revision or SOURCE:DESTINATION; DESTINATION may be a full ref (e.g. refs/remotes/x/y); a tag pushed to a branch name lands under refs/tags/; with --delete, remote branch or refs/tags/NAME; omit both to use the current branch upstream, or with --set-upstream to publish the current branch under its own name", value_name = "SOURCE[:DESTINATION]", value_parser = crate::parse_text)]
    pub branch: Option<String>,
    #[arg(help = "Set the upstream for the pushed branch", long, conflicts_with = "delete")]
    pub set_upstream: bool,
    #[arg(
        help = "Delete the branch, or the tag given as refs/tags/NAME, on the remote",
        long,
        requires = "remote_name"
    )]
    pub delete: bool,
    #[arg(help = "Push the current branch to every configured remote in turn", long, conflicts_with_all = ["remote_name", "branch", "set_upstream", "delete"])]
    pub all_remotes: bool,
    #[arg(help = "Require this remote branch tip before pushing", long, value_name = OID_VALUE, value_parser = crate::parse_text)]
    pub expected_remote_oid: Option<String>,
    #[arg(help = "Skip the repository pre-push hook", long, conflicts_with = "delete")]
    pub no_verify: bool,
    #[command(flatten)]
    pub lfs: LfsPushArgs,
    #[command(flatten)]
    pub token: TokenArgs,
}

#[derive(Debug, Args, PartialEq, Eq)]
pub struct FetchArgs {
    #[arg(help = FETCH_REMOTE_HELP, value_name = REMOTE_VALUE, value_parser = crate::parse_text)]
    pub remote_name: Option<String>,
    #[arg(help = "Remove stale remote-tracking references", long)]
    pub prune: bool,
    #[arg(help = "Do not fetch tags", long)]
    pub no_tags: bool,
    #[arg(help = "Fetch the full history of a shallow repository", long)]
    pub unshallow: bool,
    #[arg(help = MISSING_HELP, long, value_name = REVISION_VALUE,
        value_parser = crate::parse_text, conflicts_with_all = ["remote_name", "unshallow", "prune", "no_tags"])]
    pub missing: Option<String>,
    #[arg(help = MISSING_PATH_HELP, long, requires = "missing",
        value_parser = crate::parse_text)]
    pub path: Option<String>,
    #[arg(help = MISSING_HISTORY_HELP, long, requires = "missing",
        conflicts_with = "path")]
    pub history: bool,
    #[command(flatten)]
    pub token: TokenArgs,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PushRemoteRow {
    remote_name: String,
    outcome: Option<serde_json::Value>,
    error: Option<PushRemoteError>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PushRemoteError {
    code: String,
    exit_code: u8,
    message: String,
}

enum UpstreamSetupOutcome {
    Skipped,
    Configured(Option<String>),
    FetchAdvisory(Failure),
}

#[derive(Debug, Clone, Default, Args, PartialEq, Eq)]
pub struct TokenArgs {
    #[arg(help = "Read an access token from this environment variable", long, value_name = "VAR", value_parser = crate::parse_text, conflicts_with = "token_file")]
    pub token_env: Option<String>,
    #[arg(help = "Read an access token from this file", long, value_name = "PATH", value_parser = crate::parse_path, conflicts_with = "token_env")]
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
    ) -> Result<EnvFileCredentialSource, Failure> {
        match (&self.token_env, &self.token_file) {
            (Some(name), None) => Ok(EnvFileCredentialSource::from_env(remote, intent, name)?),
            (None, Some(path)) => Ok(EnvFileCredentialSource::from_file(remote, intent, path)?),
            (None, None) => {
                Err(Error::Validation { reason: TOKEN_SOURCE_MISSING.to_owned() }.into())
            }
            (Some(_), Some(_)) => {
                Err(Error::Validation { reason: TOKEN_FLAGS_CONFLICT.to_owned() }.into())
            }
        }
    }

    pub fn provider_token(
        &self,
        profile: &shared_types::provider::ProviderProfile,
    ) -> Result<Option<providers::contract::auth::ApiToken>, Failure> {
        self.provider_token_for_origin(&profile.account.web_origin)
    }

    pub fn provider_token_for_origin(
        &self,
        web_origin: &str,
    ) -> Result<Option<providers::contract::auth::ApiToken>, Failure> {
        if !self.selected() {
            return Ok(None);
        }
        let remote = git_engine::RemoteIdentity::parse(web_origin)?;
        Ok(Some(
            self.source(remote.clone(), git_engine::RemoteIntent::Fetch)?
                .provider_token_for(&remote)?,
        ))
    }
}

crate::value_enum! { pub enum PullPolicyArg => PullPolicy { FastForwardOnly, Merge, Rebase, } }

const MISSING_HELP: &str = "Fetch the file contents a partial clone lacks for one commit's changes";
const MISSING_PATH_HELP: &str =
    "With --missing: every version of this file up to that revision, for log and blame";
const REVISION_VALUE: &str = "REVISION";

const MISSING_HISTORY_HELP: &str =
    "With --missing: every version of every file up to that revision, for a history search";

async fn fetch_missing(
    target: &Target,
    revision: String,
    path: Option<String>,
    history: bool,
    token: &TokenArgs,
) -> Result<Output, Failure> {
    let contents = match path {
        None if !history => MissingContents::Commit { revision },
        path => MissingContents::History { revision, path },
    };
    let response = target.transport(TransportOperation::FetchMissing { contents }, token).await?;
    let result = &response.result;
    expect_variant!(result, TransportResult::FetchMissing(count), FETCH_COMMAND);
    let line = format!("Fetched {count} missing objects");
    Ok(Output::new(FETCH_COMMAND, result, line)?.with_warning(response.warning))
}

pub async fn fetch(target: &Target, args: FetchArgs) -> Result<Output, Failure> {
    let FetchArgs { remote_name: remote, prune, no_tags, unshallow, missing, path, history, token } =
        args;
    if let Some(revision) = missing {
        return fetch_missing(target, revision, path, history, &token).await;
    }
    let remote = match remote {
        Some(remote) => remote,
        None => target.configured_fetch_remote()?,
    };
    let configured =
        target.read(ReadOperation::ConfiguredFetchRefspecs { remote_name: remote.clone() }).await?;
    expect_read!(configured, ConfiguredFetchRefspecs(refspecs), FETCH_COMMAND);
    if refspecs.is_empty() {
        return Err(Error::Validation { reason: FETCH_REFSPEC_REQUIRED.to_owned() }.into());
    }
    let request = FetchRequest { remote_name: remote, refspecs, prune, download_tags: !no_tags };
    let operation = match unshallow {
        true => TransportOperation::Unshallow { request },
        false => TransportOperation::Fetch { request },
    };
    let response = target.transport(operation, &token).await?;
    let result = &response.result;
    expect_variant!(result, TransportResult::Fetch(outcome), FETCH_COMMAND);
    Ok(Output::new(FETCH_COMMAND, result, views::fetch(outcome))?.with_warning(response.warning))
}

#[derive(Debug, Clone, Default, Args, PartialEq, Eq)]
pub struct PullChangesArgs {
    #[arg(help = PULL_STASH_HELP, long, conflicts_with = "carry")]
    pub stash: bool,
    #[arg(help = PULL_CARRY_HELP, long)]
    pub carry: bool,
    #[arg(help = PULL_UNTRACKED_HELP, long)]
    pub include_untracked: bool,
}

impl PullChangesArgs {
    fn choice(&self) -> Option<SwitchChangesChoice> {
        match (self.stash, self.carry) {
            (true, _) => Some(SwitchChangesChoice::StashAndSwitch),
            (false, true) => Some(SwitchChangesChoice::Carry),
            (false, false) => None,
        }
    }
}

fn changes_in_the_way(failure: &Failure) -> Option<&SwitchMutationContext> {
    let error = match failure {
        Failure::Local(error) => error,
        Failure::LocalWithWarning { error, .. } => error,
        _ => return None,
    };
    match error {
        Error::SwitchMutationRefused {
            reason:
                SwitchMutationRefusal::FilesInTheWay { .. }
                | SwitchMutationRefusal::UntrackedConsentRequired { .. },
            context,
            ..
        } => Some(context),
        _ => None,
    }
}

fn refused_by_daemon(failure: &Failure) -> bool {
    matches!(failure, Failure::Remote { code: SWITCH_REFUSED_CODE, .. })
}

fn choice_ruled_out(
    failure: &Failure,
    choice: SwitchChangesChoice,
    include_untracked: bool,
) -> bool {
    let message = failure.message();
    match choice {
        SwitchChangesChoice::Carry => SwitchMutationRefusal::text_rules_out_carry(&message),
        SwitchChangesChoice::StashAndSwitch
        | SwitchChangesChoice::StashAndReturn
        | SwitchChangesChoice::Unspecified => {
            SwitchMutationRefusal::text_rules_out_stash(&message, include_untracked)
        }
    }
}

fn stash_goes_back(pulled: &Result<TransportResponse, Failure>, carry: bool) -> bool {
    let Ok(response) = pulled else {
        return true;
    };
    let TransportResult::Pull(outcome) = &response.result else {
        return true;
    };
    match outcome.status {
        PullStatus::UpToDate
        | PullStatus::FastForwarded
        | PullStatus::Merged
        | PullStatus::Rebased => carry,
        PullStatus::Refused | PullStatus::Cancelled => true,
        PullStatus::Paused => false,
    }
}

async fn pull_around_stash(
    target: &Target,
    request: PullRequest,
    changes: &PullChangesArgs,
    token: &TokenArgs,
) -> Result<TransportResponse, Failure> {
    let save = StashSaveRequest {
        message: None,
        include_untracked: changes.include_untracked,
        keep_index: false,
        paths: Vec::new(),
    };
    let saved = target.mutate(MutationOperation::SaveStash { request: save }).await?;
    expect_mutation!(saved, SaveStash(entry), PULL_COMMAND);
    let pulled = target.transport(TransportOperation::Pull { request }, token).await;
    let (status, detail) = if stash_goes_back(&pulled, changes.carry) {
        let restore =
            StashPopRequest { index: entry.index, oid: entry.oid.clone(), reinstate_index: true };
        match target.mutate(MutationOperation::PopStash { request: restore }).await {
            Ok(_) => (SwitchReturnStatus::Applied, None),
            Err(failure) => (SwitchReturnStatus::Kept, Some(failure.message())),
        }
    } else {
        (SwitchReturnStatus::Kept, None)
    };
    let returned = SwitchReturnOutcome { stash_oid: entry.oid, status, detail };
    match pulled {
        Ok(mut response) => {
            if let TransportResult::Pull(outcome) = &mut response.result {
                outcome.local_changes = Some(returned);
            }
            Ok(response)
        }
        Err(source) if returned.keeps_stash() => Err(Failure::PartialActions {
            source: Box::new(source),
            actions: views::switch_local_changes(&returned),
        }),
        Err(source) => Err(source),
    }
}

pub async fn pull(
    target: &Target,
    policy: Option<PullPolicyArg>,
    changes: PullChangesArgs,
    token: &TokenArgs,
) -> Result<Output, Failure> {
    let (policy, policy_missing) = match policy {
        Some(policy) => (policy.into(), false),
        None => {
            let configured = target.read(ReadOperation::ConfiguredPullPolicy {}).await?;
            expect_read!(configured, ConfiguredPullPolicy(configured_policy), PULL_COMMAND);
            match configured_policy {
                Some(policy) => (policy, false),
                None => (PullPolicy::FastForwardOnly, true),
            }
        }
    };
    let request = PullRequest { target: None, expected_branch: None, policy };
    let first =
        target.transport(TransportOperation::Pull { request: request.clone() }, token).await;
    let response = match (first, changes.choice()) {
        (Err(failure), Some(choice)) => match changes_in_the_way(&failure) {
            Some(context) => {
                let changes = SwitchWithChangesRequest {
                    target: context.target.clone(),
                    choice,
                    include_untracked: changes.include_untracked,
                    expected_head_oid: context.head_oid.clone(),
                    expected_branch: context.head_branch.clone(),
                };
                let operation = TransportOperation::PullWithChanges { request, changes };
                target.transport(operation, token).await?
            }
            None if refused_by_daemon(&failure)
                && choice_ruled_out(&failure, choice, changes.include_untracked) =>
            {
                return Err(with_files_in_the_way_hint(failure));
            }
            None if refused_by_daemon(&failure) => {
                pull_around_stash(target, request, &changes, token).await?
            }
            None => return Err(failure),
        },
        (first, _) => first?,
    };
    let result = &response.result;
    expect_variant!(result, TransportResult::Pull(outcome), PULL_COMMAND);
    if policy_missing
        && outcome.status == PullStatus::Refused
        && outcome.refusal_reason == Some(PullRefusalReason::Diverged)
    {
        return Err(Error::Validation { reason: PULL_POLICY_REQUIRED.to_owned() }.into());
    }
    let output =
        Output::new(PULL_COMMAND, result, views::pull(outcome))?.with_warning(response.warning);
    match outcome.status {
        PullStatus::UpToDate
        | PullStatus::FastForwarded
        | PullStatus::Merged
        | PullStatus::Rebased => Ok(output),
        PullStatus::Refused | PullStatus::Cancelled => {
            Ok(output.with_exit_class(ErrorClass::Refused))
        }
        PullStatus::Paused => Ok(output.with_exit_class(ErrorClass::Conflict)),
    }
}

pub async fn push(target: &Target, args: PushArgs) -> Result<Output, Failure> {
    let PushArgs {
        remote_name,
        branch,
        set_upstream,
        delete,
        all_remotes,
        expected_remote_oid,
        no_verify,
        lfs,
        token,
    } = args;
    let (token, lfs_allowed) = (&token, lfs.allowances());
    if all_remotes {
        return push_all_remotes(target, expected_remote_oid, no_verify, lfs_allowed, token).await;
    }
    let (request, local_branches) = match (remote_name, branch) {
        (Some(remote), Some(branch)) if delete => {
            return delete_remote_branch(target, remote, branch, expected_remote_oid, token).await;
        }
        (Some(remote_name), Some(branch)) => {
            let (source_branch, destination_branch) = split_push_refspec(branch)?;
            if set_upstream
                && destination_branch.starts_with(FULL_REF_PREFIX)
                && !destination_branch.starts_with(LOCAL_BRANCH_PREFIX)
            {
                return Err(Error::Validation {
                    reason: SET_UPSTREAM_NON_BRANCH_DESTINATION.to_owned(),
                }
                .into());
            }
            let request = PushRefspecRequest {
                expected_address_digest: None,
                skip_lfs_push: false,
                expected_local_oid: None,
                remote_name,
                source_branch,
                destination_branch,
                expected_remote_oid,
                no_verify,
                lfs_allowed: Vec::new(),
            };
            (request, Some(push_branch_refs(target).await?))
        }
        (remote_name, None) if set_upstream => {
            publish_request(target, remote_name, expected_remote_oid, no_verify).await?
        }
        (Some(_), None) => {
            return Err(Error::Validation { reason: PUSH_BRANCH_REQUIRED.to_owned() }.into());
        }
        _ => {
            let configured = target.read(ReadOperation::ConfiguredPushTarget {}).await?;
            expect_read!(configured, ConfiguredPushTarget(configured), PUSH_COMMAND);
            let request = PushRefspecRequest {
                expected_address_digest: None,
                skip_lfs_push: false,
                expected_local_oid: None,
                remote_name: configured.remote_name,
                source_branch: configured.source_branch,
                destination_branch: configured.destination_branch,
                expected_remote_oid,
                no_verify,
                lfs_allowed: Vec::new(),
            };
            (request, None)
        }
    };
    let request = PushRefspecRequest { lfs_allowed, ..request };
    publish(target, request, local_branches, set_upstream, token).await
}

async fn publish_request(
    target: &Target,
    remote_name: Option<String>,
    expected_remote_oid: Option<String>,
    no_verify: bool,
) -> Result<(PushRefspecRequest, Option<Vec<BranchRef>>), Failure> {
    let published = target.read(ReadOperation::PublishPushTarget { remote_name }).await?;
    expect_read!(published, PublishPushTarget(published), PUSH_COMMAND);
    let request = PushRefspecRequest {
        expected_address_digest: None,
        skip_lfs_push: false,
        expected_local_oid: None,
        expected_remote_oid,
        no_verify,
        ..published
    };
    Ok((request, Some(push_branch_refs(target).await?)))
}

async fn push_all_remotes(
    target: &Target,
    expected_remote_oid: Option<String>,
    no_verify: bool,
    lfs_allowed: Vec<LfsAllowance>,
    token: &TokenArgs,
) -> Result<Output, Failure> {
    let remotes = target.read(ReadOperation::Remotes {}).await?;
    expect_read!(remotes, Remotes(remotes), PUSH_ALL_REMOTES_COMMAND);
    if remotes.is_empty() {
        return Err(Error::Validation { reason: NO_PUSH_REMOTES.to_owned() }.into());
    }
    let configured = target.read(ReadOperation::ConfiguredPushTarget {}).await?;
    expect_read!(configured, ConfiguredPushTarget(configured), PUSH_ALL_REMOTES_COMMAND);
    let remotes: Vec<_> = remotes
        .into_iter()
        .filter(|remote| !remote.for_pull_request || remote.name == configured.remote_name)
        .collect();
    let token_identity =
        if token.selected() { target.push_identity(&configured.remote_name)? } else { None };
    let no_token = TokenArgs::default();
    let mut rows = Vec::with_capacity(remotes.len());
    let mut text = String::new();
    let mut stderr = String::new();
    let mut warning = None;
    let mut first_failure = None;
    for remote in remotes {
        let destination_branch = if remote.name == configured.remote_name {
            configured.destination_branch.clone()
        } else {
            configured.source_branch.clone()
        };
        let request = PushRefspecRequest {
            expected_address_digest: None,
            skip_lfs_push: false,
            expected_local_oid: None,
            remote_name: remote.name.clone(),
            source_branch: configured.source_branch.clone(),
            destination_branch,
            expected_remote_oid: expected_remote_oid.clone(),
            no_verify,
            lfs_allowed: lfs_allowed.clone(),
        };
        let attempt = async {
            if remote.name != configured.remote_name {
                let checked = target
                    .read(ReadOperation::PushMappedRemote { remote_name: remote.name.clone() })
                    .await?;
                expect_read!(checked, PushMappedRemote(()), PUSH_ALL_REMOTES_COMMAND);
            }
            let remote_token = match &token_identity {
                Some(identity)
                    if target.push_identity(&remote.name)?.as_ref() == Some(identity) =>
                {
                    token
                }
                _ => &no_token,
            };
            publish(target, request, None, false, remote_token).await
        }
        .await;
        let (outcome, error) = match attempt {
            Ok(output) => {
                text.push_str(&output.text);
                warning = merge_warnings(warning, output.warning().map(str::to_owned));
                (Some(output.result), None)
            }
            Err(failure) => {
                let message = failure.message();
                stderr.push_str(&views::error(
                    failure.code(),
                    failure.class(),
                    &format!("{}: {message}", remote.name),
                ));
                first_failure.get_or_insert((failure.class(), failure.exit_code()));
                let error = PushRemoteError {
                    code: failure.code().to_owned(),
                    exit_code: failure.exit_code(),
                    message,
                };
                (None, Some(error))
            }
        };
        rows.push(PushRemoteRow { remote_name: remote.name, outcome, error });
    }
    let output = Output::new(PUSH_ALL_REMOTES_COMMAND, &rows, text)?.with_warning(warning);
    Ok(match first_failure {
        Some((class, status)) => {
            output.with_stderr(stderr).with_exit_class(class).with_exit_status(status)
        }
        None => output,
    })
}

pub(super) fn merge_warnings(first: Option<String>, second: Option<String>) -> Option<String> {
    match (first, second) {
        (Some(first), Some(second)) => Some(format!("{first}; {second}")),
        (first, second) => first.or(second),
    }
}

fn split_push_refspec(branch: String) -> Result<(String, String), Failure> {
    match branch.split_once(':') {
        Some((source, destination)) if !source.is_empty() && !destination.is_empty() => {
            Ok((source.to_owned(), destination.to_owned()))
        }
        Some(_) => Err(Error::Validation { reason: INVALID_PUSH_REFSPEC.to_owned() }.into()),
        None => Ok((branch.clone(), branch)),
    }
}

async fn push_branch_refs(target: &Target) -> Result<Vec<BranchRef>, Failure> {
    let result = target.read(ReadOperation::BranchRefs {}).await?;
    expect_read!(result, Branches(branches), PUSH_COMMAND);
    Ok(branches.into_iter().filter(|branch| matches!(branch.kind, RefKind::LocalBranch)).collect())
}

fn bare_target(target: &Target) -> bool {
    matches!(target, Target::Local(local) if local.path() == local.common_directory())
}

async fn publish(
    target: &Target,
    mut request: PushRefspecRequest,
    local_branches: Option<Vec<BranchRef>>,
    set_upstream: bool,
    token: &TokenArgs,
) -> Result<Output, Failure> {
    request.skip_lfs_push = std::env::var_os(LFS_SKIP_PUSH_ENV).is_some_and(|value| {
        value.to_str().is_some_and(|value| {
            LFS_TRUE_VALUES.iter().any(|truth| value.eq_ignore_ascii_case(truth))
        })
    });
    let source_branch_name = match request.source_branch.strip_prefix(LOCAL_BRANCH_PREFIX) {
        Some(name) => name,
        None => &request.source_branch,
    };
    let (source_is_local, off_head_source) = match local_branches {
        None => (true, None),
        Some(branches) => {
            let source_is_head =
                branches.iter().find(|branch| branch.name == source_branch_name).map(|b| b.is_head);
            let head = (source_is_head == Some(false) && !bare_target(target))
                .then(|| branches.into_iter().find(|branch| branch.is_head))
                .flatten();
            (source_is_head.is_some(), head)
        }
    };
    let operation = TransportOperation::PushRefspec { request: request.clone() };
    let response = match target.transport(operation, token).await {
        Ok(response) => response,
        Err(error)
            if error.code() == "push_non_fast_forward"
                || error.code() == "push_overwrite_refused" =>
        {
            return Err(explain_rejected_push(target, &request, &error, token).await);
        }
        Err(error) => return Err(with_push_permission(error)),
    };
    let result = &response.result;
    expect_variant!(result, TransportResult::PushRefspec(outcome), PUSH_COMMAND);
    let upstream_warning = async {
        if set_upstream && source_is_local {
            set_branch_upstream_after_push(
                target,
                &request.remote_name,
                source_branch_name,
                &outcome.branch_name,
                token,
            )
            .await
        } else {
            Ok(UpstreamSetupOutcome::Skipped)
        }
    }
    .await;
    let mut text = views::push(outcome);
    if let Some(head) = &off_head_source {
        text.push_str(&views::push_worktree_note(
            outcome,
            head,
            source_branch_name,
            &request.destination_branch,
        ));
    }
    let output = Output::new(PUSH_COMMAND, result, text)?;
    let response_warning =
        merge_warnings(response.warning, views::unchecked_locks(&outcome.warnings));
    let upstream_warning = match upstream_warning {
        Ok(UpstreamSetupOutcome::Skipped) => None,
        Ok(UpstreamSetupOutcome::Configured(warning)) => warning,
        Ok(UpstreamSetupOutcome::FetchAdvisory(failure)) => {
            Some(format!("{UPSTREAM_FETCH_ADVISORY}: {}", failure.message()))
        }
        Err(failure) => {
            return Ok(output
                .with_warning(response_warning)
                .with_partial_failure(Failure::PushUpstream { source: Box::new(failure) }));
        }
    };
    Ok(output.with_warning(merge_warnings(response_warning, upstream_warning)))
}

async fn set_branch_upstream_after_push(
    target: &Target,
    remote: &str,
    source_branch: &str,
    destination_branch: &str,
    token: &TokenArgs,
) -> Result<UpstreamSetupOutcome, Failure> {
    let tracking_ref = format!("{REMOTE_TRACKING_PREFIX}{remote}/{destination_branch}");
    let refspec = format!("+{LOCAL_BRANCH_PREFIX}{destination_branch}:{tracking_ref}");
    let response = target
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
        .await;
    let response = match response {
        Ok(response) => response,
        Err(failure) => return Ok(UpstreamSetupOutcome::FetchAdvisory(failure)),
    };
    let result = target
        .mutate(MutationOperation::SetBranchUpstream {
            request: BranchUpstreamRequest {
                branch_name: format!("{LOCAL_BRANCH_PREFIX}{source_branch}"),
                upstream_ref: tracking_ref,
                automatic: false,
            },
        })
        .await?;
    expect_mutation!(result, SetBranchUpstream(()), SET_UPSTREAM_COMMAND);
    Ok(UpstreamSetupOutcome::Configured(response.warning))
}

pub(super) async fn delete_remote_branch(
    target: &Target,
    remote: String,
    branch: String,
    expected_remote_oid: Option<String>,
    token: &TokenArgs,
) -> Result<Output, Failure> {
    let request =
        DeleteRemoteBranchRequest { remote_name: remote, branch_name: branch, expected_remote_oid };
    let response =
        target.transport(TransportOperation::DeleteRemoteBranch { request }, token).await?;
    let result = &response.result;
    expect_variant!(result, TransportResult::DeleteRemoteBranch(outcome), PUSH_DELETE_COMMAND);
    Ok(Output::new(PUSH_DELETE_COMMAND, result, views::push_delete(outcome))?
        .with_warning(response.warning))
}

const LOSS_UNKNOWN: &str = "It is not known which remote commits an overwrite would drop.\n";
const LOSS_CUT: &str = "Older commits are not here, so the loss cannot be counted; run `gv fetch \
     --unshallow`.\n";
const PULL_FIRST: &str = "To keep them, run gv pull and then gv push.\n";

fn counted(count: usize) -> String {
    let limit = git_engine::PUSH_LOSS_MAX_COMMITS;
    if count > limit { format!("more than {limit}") } else { count.to_string() }
}

async fn explain_rejected_push(
    target: &Target,
    request: &PushRefspecRequest,
    error: &Failure,
    token: &TokenArgs,
) -> Failure {
    let detail = match rejected_push_text(target, request, token).await {
        Ok(text) => text,
        Err(failure) => failure.message(),
    };
    Failure::Host {
        code: error.code().to_owned(),
        class: error.class(),
        message: format!("{}\n{}", error.message(), detail.trim_end()),
    }
}

async fn rejected_push_text(
    target: &Target,
    request: &PushRefspecRequest,
    token: &TokenArgs,
) -> Result<String, Failure> {
    let read = target.rejected_push(request.clone(), token).await?;
    expect_read!(read, RejectedPush(report), PUSH_COMMAND);
    let mut text = String::new();
    match &report.comparison {
        RemoteCommitLoss::Unknown => text.push_str(LOSS_UNKNOWN),
        RemoteCommitLoss::Cut { at_least } => {
            if *at_least > 0 {
                text.push_str(&format!(
                    "An overwrite would drop at least {}.\n",
                    counted(*at_least)
                ));
            }
            text.push_str(LOSS_CUT);
        }
        RemoteCommitLoss::Known { commits, total, lost_total } => {
            text.push_str(&format!(
                "{} commits are only on the remote, an overwrite would drop {}:\n",
                counted(*total),
                counted(*lost_total)
            ));
            let lost = commits.iter().filter(|commit| commit.would_be_lost);
            let listed = lost.clone().count();
            if listed < *lost_total {
                text.push_str(&format!("The first {listed} of them:\n"));
            }
            for commit in lost {
                text.push_str(&format!(
                    "{}\t{}\t{}\n",
                    commit.oid,
                    commit.subject.escape_debug(),
                    commit.author.escape_debug()
                ));
            }
        }
    }
    text.push_str(PULL_FIRST);
    if report.is_default_branch == Some(false)
        && let Some(oid) = &report.remote_oid
    {
        let remote = views::shell_quote(&request.remote_name);
        let refspec = format!("{}:{}", request.source_branch, request.destination_branch);
        let branch = views::shell_quote(&refspec);
        text.push_str(&format!(
            "To overwrite: gv push --expected-remote-oid {oid} -- {remote} {branch}\n"
        ));
    }
    Ok(text)
}
