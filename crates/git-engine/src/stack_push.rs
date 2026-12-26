use crate::ref_transaction::transaction;
use std::{collections::BTreeSet, io::Write, path::Path};

use git2::{Buf, ErrorCode, Oid, Remote, Repository};
use shared_errors::{DispatchPhase, Error, StackRejection};
use shared_types::{
    LfsAllowance, PushWarning, StackSubmissionAction, StackSubmissionLayer,
    StackSubmissionObservedTip, StackSubmissionRemoteTip,
};

use crate::{
    GitEnvironmentPolicy,
    credentials::{CredentialSource, RemoteIntent},
    promisor::{PushContents, fetch_for_push},
    ref_prefixes::LOCAL_BRANCH_REF_PREFIX,
    remotes::{
        AdvertisedPush, LeasedRef, PushDecision, RemoteSession, SshContext, advertised_ref_oid,
        filesystem_push_path, find_remote, force_push_ref_under_lease, local_branch_oid, push_url,
        validated_branch_name, validated_remote_name,
    },
    repository::{git_err, open_repository},
    stack_graph::{STACK_MAX_NODES, rejected},
    stack_repository::branch_positions,
    validation::canonical_oid,
};

const NON_CANONICAL_OID: &str = "submission OID must be a full lowercase nonzero object ID";
const DUPLICATE_REMOTE_BRANCH: &str = "submission remote branch observation is duplicated";
const REMOTE_REF_WITHOUT_TARGET: &str = "filesystem remote branch does not resolve to a commit";
const LEASE_REFLOG_MESSAGE: &str = "push: expected-remote-tip lease";
const REMOTE_BRANCH_GLOB: &str = "refs/heads/*";
const OP_OPEN_FILESYSTEM_REMOTE: &str = "open_filesystem_remote";
const OP_LOCK_REMOTE_REF: &str = "lock_remote_ref";
const OP_READ_REMOTE_REF: &str = "read_remote_ref";
const OP_TRANSFER_OBJECTS: &str = "transfer_objects";
const OP_LIST_REMOTE_HEADS: &str = "list_remote_heads";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubmissionLeasePushOutcome {
    Pushed,
    AlreadyApplied,
    Rejected { expected_remote_oid: Option<Oid>, observed_remote_oid: Option<Oid> },
}

pub fn observe_remote_branch_tips(
    repo_path: &str,
    remote_name: &str,
    branch_names: &[String],
    source: &dyn CredentialSource,
) -> Result<Vec<StackSubmissionObservedTip>, Error> {
    let repo = open_repository(repo_path)?;
    let remote_name = validated_remote_name(remote_name)?;
    if branch_names.len() > STACK_MAX_NODES {
        return Err(rejected(StackRejection::TooManyNodes {
            count: branch_names.len(),
            max: STACK_MAX_NODES,
        }));
    }
    let mut branch_refs = Vec::with_capacity(branch_names.len());
    let mut seen = BTreeSet::new();
    for branch in branch_names {
        if !seen.insert(branch) {
            return Err(Error::Validation { reason: DUPLICATE_REMOTE_BRANCH.to_string() });
        }
        branch_refs.push(format!("{LOCAL_BRANCH_REF_PREFIX}{}", validated_branch_name(branch)?));
    }
    if branch_names.is_empty() {
        return Ok(Vec::new());
    }
    let mut remote = find_remote(&repo, &remote_name)?;
    let url = push_url(&remote)?;
    let context = SshContext {
        remote_name: Some(&remote_name),
        ..SshContext::new(&repo, GitEnvironmentPolicy::ScrubInherited)
    };
    let session = RemoteSession::open(url, source, RemoteIntent::Push, context)?;
    let connection = session.connect(&mut remote, RemoteIntent::Push, || true)?;
    let heads = connection.list().map_err(|err| session.error(OP_LIST_REMOTE_HEADS, err))?;
    session.authenticated()?;
    branch_names
        .iter()
        .zip(&branch_refs)
        .map(|(branch_name, branch_ref)| {
            Ok(StackSubmissionObservedTip {
                branch_name: branch_name.clone(),
                tip: remote_tip(advertised_ref_oid(heads, branch_ref)?),
            })
        })
        .collect()
}

pub fn lease_push_submission_layer(
    repo_path: &str,
    remote_name: &str,
    layer: &StackSubmissionLayer,
    lease_fence: &StackSubmissionRemoteTip,
    source: &dyn CredentialSource,
    lfs_allowed: &[LfsAllowance],
) -> Result<SubmissionLeasePushOutcome, Error> {
    let repo = open_repository(repo_path)
        .map_err(|error| error.with_dispatch_phase(DispatchPhase::PreSend))?;
    let remote_name = validated_remote_name(remote_name)
        .map_err(|error| error.with_dispatch_phase(DispatchPhase::PreSend))?;
    let branch_name = validated_branch_name(&layer.branch_name)
        .map_err(|error| error.with_dispatch_phase(DispatchPhase::PreSend))?;
    let branch_ref = format!("{LOCAL_BRANCH_REF_PREFIX}{branch_name}");
    let local_oid = canonical_oid(&layer.tip_oid, NON_CANONICAL_OID)
        .map_err(|error| error.with_dispatch_phase(DispatchPhase::PreSend))?;
    let expected_oid = match lease_fence {
        StackSubmissionRemoteTip::Absent => None,
        StackSubmissionRemoteTip::AtOid { oid } => Some(
            canonical_oid(oid, NON_CANONICAL_OID)
                .map_err(|error| error.with_dispatch_phase(DispatchPhase::PreSend))?,
        ),
    };
    let current_local_oid = local_branch_oid(&repo, &branch_ref)
        .map_err(|error| error.with_dispatch_phase(DispatchPhase::PreSend))?;
    if current_local_oid != local_oid {
        return Err(rejected(StackRejection::ExpectedTipMismatch {
            branch_name,
            expected_oid: local_oid.to_string(),
            observed_oid: current_local_oid.to_string(),
        })
        .with_dispatch_phase(DispatchPhase::PreSend));
    }
    if let Some(remote_oid) = expected_oid {
        refuse_unseen_remote_commits(&repo, &branch_name, local_oid, remote_oid)
            .map_err(|error| error.with_dispatch_phase(DispatchPhase::PreSend))?;
    }
    let mut remote = find_remote(&repo, &remote_name)
        .map_err(|error| error.with_dispatch_phase(DispatchPhase::PreSend))?;
    match filesystem_push_path(&repo, &remote)
        .map_err(|error| error.with_dispatch_phase(DispatchPhase::PreSend))?
    {
        Some(remote_path) => {
            upload_layer(&repo, &remote, &branch_ref, local_oid, lfs_allowed)
                .map_err(|error| error.with_dispatch_phase(DispatchPhase::PreSend))?;
            let ref_push = FilesystemPush { branch_ref: &branch_ref, local_oid, expected_oid };
            lease_push_to_filesystem(&repo, &remote_path, &ref_push, source)
        }
        None => lease_push_over_network(
            &repo,
            &mut remote,
            &LayerPush {
                remote_name: &remote_name,
                branch_ref: &branch_ref,
                local_oid,
                expected_oid,
                lfs_allowed,
            },
            source,
        ),
    }
}

pub fn refuse_pushes_over_unseen_commits(
    repo_path: &str,
    actions: &[StackSubmissionAction],
) -> Result<(), Error> {
    let repo = open_repository(repo_path)?;
    for action in actions {
        if let StackSubmissionAction::LeasePush {
            layer,
            lease_fence: StackSubmissionRemoteTip::AtOid { oid },
        } = action
        {
            refuse_unseen_remote_commits(
                &repo,
                &layer.branch_name,
                canonical_oid(&layer.tip_oid, NON_CANONICAL_OID)?,
                canonical_oid(oid, NON_CANONICAL_OID)?,
            )?;
        }
    }
    Ok(())
}

fn refuse_unseen_remote_commits(
    repo: &Repository,
    branch_name: &str,
    local_oid: Oid,
    remote_oid: Oid,
) -> Result<(), Error> {
    let known = branch_positions(repo, branch_name, local_oid)?;
    if matches!(
        crate::push_loss::remote_commit_loss(repo, known, local_oid, remote_oid, 0)?,
        shared_types::RemoteCommitLoss::Known { lost_total: 0, .. }
    ) {
        return Ok(());
    }
    Err(rejected(StackRejection::StackSubmissionRemoteAhead {
        branch_name: branch_name.to_owned(),
        remote_oid: remote_oid.to_string(),
    }))
}

fn remote_tip(oid: Option<Oid>) -> StackSubmissionRemoteTip {
    match oid {
        Some(oid) => StackSubmissionRemoteTip::AtOid { oid: oid.to_string() },
        None => StackSubmissionRemoteTip::Absent,
    }
}

pub fn decide_submission_lease(
    local_oid: Oid,
    expected_oid: Option<Oid>,
    observed_oid: Option<Oid>,
) -> PushDecision {
    if observed_oid == Some(local_oid) {
        return PushDecision::AlreadyApplied;
    }
    if observed_oid == expected_oid {
        return PushDecision::Push;
    }
    PushDecision::LeaseMismatch
}

struct LayerPush<'a> {
    remote_name: &'a str,
    branch_ref: &'a str,
    local_oid: Oid,
    expected_oid: Option<Oid>,
    lfs_allowed: &'a [LfsAllowance],
}

fn lease_push_over_network(
    repo: &Repository,
    remote: &mut Remote<'_>,
    push: &LayerPush<'_>,
    source: &dyn CredentialSource,
) -> Result<SubmissionLeasePushOutcome, Error> {
    let &LayerPush { remote_name, branch_ref, local_oid, expected_oid, lfs_allowed } = push;
    let ref_push = LeasedRef { branch_ref, source_oid: local_oid, lfs_allowed };
    let outcome = force_push_ref_under_lease(repo, remote, source, &ref_push, |observed_oid| {
        Ok(decide_submission_lease(local_oid, expected_oid, observed_oid))
    })?;
    source.authenticated();
    match outcome {
        AdvertisedPush::Applied => Ok(SubmissionLeasePushOutcome::Pushed),
        AdvertisedPush::AlreadyApplied => Ok(SubmissionLeasePushOutcome::AlreadyApplied),
        AdvertisedPush::LeaseMismatch { observed_oid } => {
            Ok(SubmissionLeasePushOutcome::Rejected {
                expected_remote_oid: expected_oid,
                observed_remote_oid: observed_oid,
            })
        }
        AdvertisedPush::Refused { rejections, observed_oid } => {
            if observed_oid == Some(local_oid) {
                return Ok(SubmissionLeasePushOutcome::AlreadyApplied);
            }
            if observed_oid != expected_oid {
                return Ok(SubmissionLeasePushOutcome::Rejected {
                    expected_remote_oid: expected_oid,
                    observed_remote_oid: observed_oid,
                });
            }
            Err(Error::PushRejected { remote_name: remote_name.to_string(), rejections }
                .with_dispatch_phase(DispatchPhase::PostSend))
        }
    }
}

pub fn upload_submission_content(
    repo_path: &str,
    remote_name: &str,
    actions: &[StackSubmissionAction],
    lfs_allowed: &[LfsAllowance],
) -> Result<Option<PushWarning>, Error> {
    let repo = open_repository(repo_path)?;
    let remote = find_remote(&repo, &validated_remote_name(remote_name)?)?;
    let mut unchecked = None;
    for action in actions {
        let StackSubmissionAction::LeasePush { layer, .. } = action else { continue };
        let branch_name = validated_branch_name(&layer.branch_name)?;
        let branch_ref = format!("{LOCAL_BRANCH_REF_PREFIX}{branch_name}");
        let local_oid = canonical_oid(&layer.tip_oid, NON_CANONICAL_OID)?;
        let layer_unchecked = upload_layer(&repo, &remote, &branch_ref, local_oid, lfs_allowed)?;
        unchecked = unchecked.or(layer_unchecked);
    }
    Ok(unchecked)
}

fn upload_layer(
    repo: &Repository,
    remote: &Remote<'_>,
    branch_ref: &str,
    local_oid: Oid,
    lfs_allowed: &[LfsAllowance],
) -> Result<Option<PushWarning>, Error> {
    crate::promisor::attach(repo, crate::GitEnvironmentPolicy::ScrubInherited)?;
    let content = crate::lfs_push::LfsPush {
        remote_name: remote.name().map_err(|error| git_err(OP_OPEN_FILESYSTEM_REMOTE, error))?,
        url: push_url(remote)?,
        destination_ref: branch_ref,
        tip: local_oid,
        advertised: &[],
        allowed: lfs_allowed,
        environment: crate::GitEnvironmentPolicy::ScrubInherited,
    };
    crate::lfs_push::upload_or_refuse(repo, &content, &|| Ok(()))
}

struct FilesystemPush<'a> {
    branch_ref: &'a str,
    local_oid: Oid,
    expected_oid: Option<Oid>,
}

fn lease_push_to_filesystem(
    repo: &Repository,
    remote_path: &Path,
    push: &FilesystemPush<'_>,
    source: &dyn CredentialSource,
) -> Result<SubmissionLeasePushOutcome, Error> {
    let &FilesystemPush { branch_ref, local_oid, expected_oid } = push;
    let remote_repo = Repository::open_bare(remote_path).map_err(|err| {
        git_err(OP_OPEN_FILESYSTEM_REMOTE, err).with_dispatch_phase(DispatchPhase::PreSend)
    })?;
    fetch_for_filesystem(repo, &remote_repo, remote_path, local_oid, source)
        .map_err(|error| error.with_dispatch_phase(DispatchPhase::PreSend))?;
    let mut transaction =
        transaction(&remote_repo, crate::GitEnvironmentPolicy::ScrubInherited, OP_LOCK_REMOTE_REF)
            .map_err(|err| err.with_dispatch_phase(DispatchPhase::PreSend))?;
    transaction
        .lock_ref(branch_ref)
        .map_err(|err| err.with_dispatch_phase(DispatchPhase::PreSend))?;
    let observed_oid = filesystem_ref_oid(&remote_repo, branch_ref)
        .map_err(|error| error.with_dispatch_phase(DispatchPhase::PreSend))?;
    match decide_submission_lease(local_oid, expected_oid, observed_oid) {
        PushDecision::AlreadyApplied => {
            return Ok(SubmissionLeasePushOutcome::AlreadyApplied);
        }
        PushDecision::LeaseMismatch => {
            return Ok(SubmissionLeasePushOutcome::Rejected {
                expected_remote_oid: expected_oid,
                observed_remote_oid: observed_oid,
            });
        }
        PushDecision::Push => {}
    }
    transfer_objects(repo, &remote_repo, remote_path, local_oid)
        .map_err(|error| error.with_dispatch_phase(DispatchPhase::PreSend))?;
    transaction
        .set_target(branch_ref, local_oid, None, LEASE_REFLOG_MESSAGE)
        .map_err(|err| err.with_dispatch_phase(DispatchPhase::PreSend))?;
    transaction.finish().map_err(|err| err.with_dispatch_phase(DispatchPhase::PostSend))?;
    Ok(SubmissionLeasePushOutcome::Pushed)
}

fn fetch_for_filesystem(
    repo: &Repository,
    remote_repo: &Repository,
    remote_path: &Path,
    tip: Oid,
    source: &dyn CredentialSource,
) -> Result<(), Error> {
    let advertised = remote_branch_tips(remote_repo)?;
    let url = remote_path.to_string_lossy();
    let contents = PushContents { url: &url, source, advertised, pushed: tip };
    fetch_for_push(repo, crate::GitEnvironmentPolicy::ScrubInherited, contents)
}

fn remote_branch_tips(remote_repo: &Repository) -> Result<Vec<Oid>, Error> {
    let tips = remote_repo
        .references_glob(REMOTE_BRANCH_GLOB)
        .map_err(transfer_err)?
        .map(|reference| reference.map(|reference| reference.target()))
        .collect::<Result<Vec<Option<Oid>>, git2::Error>>()
        .map_err(transfer_err)?;
    Ok(tips.into_iter().flatten().collect())
}

fn filesystem_ref_oid(remote_repo: &Repository, branch_ref: &str) -> Result<Option<Oid>, Error> {
    match remote_repo.find_reference(branch_ref) {
        Ok(reference) => reference
            .target()
            .map(Some)
            .ok_or_else(|| Error::Validation { reason: REMOTE_REF_WITHOUT_TARGET.to_string() }),
        Err(err) if err.code() == ErrorCode::NotFound => Ok(None),
        Err(err) => Err(git_err(OP_READ_REMOTE_REF, err)),
    }
}

fn transfer_objects(
    repo: &Repository,
    remote_repo: &Repository,
    remote_path: &Path,
    tip: Oid,
) -> Result<(), Error> {
    let remote_odb = remote_repo.odb().map_err(transfer_err)?;
    if remote_odb.exists(tip) {
        return Ok(());
    }
    let local_odb = repo.odb().map_err(transfer_err)?;
    let mut walk = repo.revwalk().map_err(transfer_err)?;
    walk.push(tip).map_err(transfer_err)?;
    let remote_tips = remote_branch_tips(remote_repo)?;
    for shared_tip in remote_tips.into_iter().filter(|oid| local_odb.exists(*oid)) {
        walk.hide(shared_tip).map_err(transfer_err)?;
    }
    let mut builder = repo.packbuilder().map_err(transfer_err)?;
    builder.insert_walk(&mut walk).map_err(transfer_err)?;
    let mut pack = Buf::new();
    builder.write_buf(&mut pack).map_err(transfer_err)?;
    let mut writer = remote_odb.packwriter().map_err(transfer_err)?;
    writer.write_all(&pack).map_err(|err| Error::Repo {
        operation: OP_TRANSFER_OBJECTS,
        path: Some(remote_path.to_path_buf()),
        detail: err.to_string(),
    })?;
    writer.commit().map_err(transfer_err)?;
    Ok(())
}

fn transfer_err(err: git2::Error) -> Error {
    git_err(OP_TRANSFER_OBJECTS, err)
}
