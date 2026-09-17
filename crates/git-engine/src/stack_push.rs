use std::{collections::BTreeSet, io::Write, path::Path};

use git2::{Buf, ErrorCode, Oid, Remote, Repository};
use shared_errors::{Error, StackRejection};
use shared_types::{StackStepAction, StackStepState};

use crate::{
    credentials::CredentialSource,
    remotes::{
        filesystem_push_path, find_remote, force_push_ref_under_lease, local_branch_oid,
        validated_branch_name, validated_remote_name, AdvertisedPush, PushDecision,
        LOCAL_BRANCH_PREFIX,
    },
    repository::{git_err, open_repository},
    stack_graph::STACK_MAX_NODES,
    validation::validated_oid,
};

const EMPTY_LEASE_PUSH: &str = "a lease push requires at least one branch";
const NON_CANONICAL_EXPECTED_OID: &str = "expected remote OID must be a full lowercase commit OID";
const ZERO_EXPECTED_OID: &str =
    "an absent remote branch is expected as no OID, never as the zero OID";
const REMOTE_REF_WITHOUT_TARGET: &str = "filesystem remote branch does not resolve to a commit";
const LEASE_REFLOG_MESSAGE: &str = "push: expected-remote-tip lease";
const REMOTE_BRANCH_GLOB: &str = "refs/heads/*";
const OP_OPEN_FILESYSTEM_REMOTE: &str = "open_filesystem_remote";
const OP_LOCK_REMOTE_REF: &str = "lock_remote_ref";
const OP_READ_REMOTE_REF: &str = "read_remote_ref";
const OP_UPDATE_REMOTE_REF: &str = "update_remote_ref";
const OP_TRANSFER_OBJECTS: &str = "transfer_objects";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeasePushBranch {
    pub branch_name: String,
    pub expected_remote_oid: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeasePushRequest {
    pub remote_name: String,
    pub branches: Vec<LeasePushBranch>,
}

#[derive(Debug)]
pub enum LeasePushStatus {
    Pushed,
    Rejected { error: Error },
    NotAttempted,
}

#[derive(Debug)]
pub struct LeasePushBranchOutcome {
    pub branch_name: String,
    pub expected_remote_oid: Option<String>,
    pub local_oid: String,
    pub status: LeasePushStatus,
}

impl LeasePushBranchOutcome {
    pub fn journal_action(&self, remote_name: &str) -> StackStepAction {
        StackStepAction::Push {
            remote_name: remote_name.to_string(),
            expected_remote_oid: self.expected_remote_oid.clone(),
            new_oid: self.local_oid.clone(),
        }
    }

    pub fn journal_state(&self) -> StackStepState {
        match self.status {
            LeasePushStatus::Pushed => StackStepState::Applied,
            LeasePushStatus::Rejected { .. } => StackStepState::Failed,
            LeasePushStatus::NotAttempted => StackStepState::Pending,
        }
    }
}

#[derive(Debug)]
pub struct LeasePushReport {
    pub remote_name: String,
    pub branches: Vec<LeasePushBranchOutcome>,
}

struct LeasedBranch {
    branch_name: String,
    branch_ref: String,
    expected_remote_oid: Option<Oid>,
    local_oid: Oid,
}

impl LeasedBranch {
    fn into_outcome(self, status: LeasePushStatus) -> LeasePushBranchOutcome {
        LeasePushBranchOutcome {
            branch_name: self.branch_name,
            expected_remote_oid: self.expected_remote_oid.map(|oid| oid.to_string()),
            local_oid: self.local_oid.to_string(),
            status,
        }
    }
}

pub fn lease_push_branches(
    repo_path: &str,
    request: &LeasePushRequest,
    source: &dyn CredentialSource,
) -> Result<LeasePushReport, Error> {
    let repo = open_repository(repo_path)?;
    let remote_name = validated_remote_name(&request.remote_name)?;
    let branches = leased_branches(&repo, &request.branches)?;
    find_remote(&repo, &remote_name)?;
    let mut outcomes = Vec::with_capacity(branches.len());
    let mut halted = false;
    for branch in branches {
        let status = if halted {
            LeasePushStatus::NotAttempted
        } else {
            match lease_push_branch(&repo, &remote_name, &branch, source) {
                Ok(()) => LeasePushStatus::Pushed,
                Err(error) => {
                    halted = true;
                    LeasePushStatus::Rejected { error }
                }
            }
        };
        outcomes.push(branch.into_outcome(status));
    }
    Ok(LeasePushReport { remote_name, branches: outcomes })
}

fn leased_branches(
    repo: &Repository,
    requested: &[LeasePushBranch],
) -> Result<Vec<LeasedBranch>, Error> {
    if requested.is_empty() {
        return Err(Error::Validation { reason: EMPTY_LEASE_PUSH.to_string() });
    }
    if requested.len() > STACK_MAX_NODES {
        return Err(Error::Stack {
            reason: StackRejection::TooManyNodes { count: requested.len(), max: STACK_MAX_NODES },
        });
    }
    let mut seen = BTreeSet::new();
    let mut leased = Vec::with_capacity(requested.len());
    for branch in requested {
        let branch_name = validated_branch_name(&branch.branch_name)?;
        if !seen.insert(branch_name.clone()) {
            return Err(Error::Stack {
                reason: StackRejection::DuplicateBranchName { branch_name },
            });
        }
        let expected_remote_oid =
            branch.expected_remote_oid.as_deref().map(expected_oid).transpose()?;
        let branch_ref = format!("{LOCAL_BRANCH_PREFIX}{branch_name}");
        let local_oid = local_branch_oid(repo, &branch_ref)?;
        leased.push(LeasedBranch { branch_name, branch_ref, expected_remote_oid, local_oid });
    }
    Ok(leased)
}

fn expected_oid(value: &str) -> Result<Oid, Error> {
    let oid = validated_oid(value)?;
    if oid.to_string() != value {
        return Err(Error::Validation { reason: NON_CANONICAL_EXPECTED_OID.to_string() });
    }
    if oid.is_zero() {
        return Err(Error::Validation { reason: ZERO_EXPECTED_OID.to_string() });
    }
    Ok(oid)
}

fn lease_push_branch(
    repo: &Repository,
    remote_name: &str,
    branch: &LeasedBranch,
    source: &dyn CredentialSource,
) -> Result<(), Error> {
    let current_local_oid = local_branch_oid(repo, &branch.branch_ref)?;
    if current_local_oid != branch.local_oid {
        return Err(tip_mismatch(
            &branch.branch_name,
            Some(branch.local_oid),
            Some(current_local_oid),
        ));
    }
    let mut remote = find_remote(repo, remote_name)?;
    match filesystem_push_path(&remote)? {
        Some(remote_path) => lease_push_to_filesystem(repo, &remote_path, branch),
        None => lease_push_over_network(&mut remote, remote_name, branch, source),
    }
}

fn lease_decision(branch: &LeasedBranch, observed_oid: Option<Oid>) -> Result<PushDecision, Error> {
    if observed_oid == Some(branch.local_oid) {
        return Ok(PushDecision::AlreadyApplied);
    }
    if observed_oid != branch.expected_remote_oid {
        return Err(tip_mismatch(&branch.branch_name, branch.expected_remote_oid, observed_oid));
    }
    Ok(PushDecision::Push)
}

fn lease_push_over_network(
    remote: &mut Remote<'_>,
    remote_name: &str,
    branch: &LeasedBranch,
    source: &dyn CredentialSource,
) -> Result<(), Error> {
    let pushed = force_push_ref_under_lease(remote, source, &branch.branch_ref, |observed_oid| {
        lease_decision(branch, observed_oid)
    })?;
    match pushed {
        AdvertisedPush::Applied | AdvertisedPush::AlreadyApplied => Ok(()),
        AdvertisedPush::Refused { rejections, observed_oid } => {
            match lease_decision(branch, observed_oid)? {
                PushDecision::AlreadyApplied => Ok(()),
                PushDecision::Push => {
                    Err(Error::PushRejected { remote_name: remote_name.to_string(), rejections })
                }
            }
        }
    }
}

fn lease_push_to_filesystem(
    repo: &Repository,
    remote_path: &Path,
    branch: &LeasedBranch,
) -> Result<(), Error> {
    let remote_repo = Repository::open_bare(remote_path)
        .map_err(|err| git_err(OP_OPEN_FILESYSTEM_REMOTE, err))?;
    let mut transaction =
        remote_repo.transaction().map_err(|err| git_err(OP_LOCK_REMOTE_REF, err))?;
    transaction.lock_ref(&branch.branch_ref).map_err(|err| git_err(OP_LOCK_REMOTE_REF, err))?;
    let observed_oid = filesystem_ref_oid(&remote_repo, &branch.branch_ref)?;
    if let PushDecision::AlreadyApplied = lease_decision(branch, observed_oid)? {
        return Ok(());
    }
    transfer_objects(repo, &remote_repo, remote_path, branch.local_oid)?;
    transaction
        .set_target(&branch.branch_ref, branch.local_oid, None, LEASE_REFLOG_MESSAGE)
        .map_err(|err| git_err(OP_UPDATE_REMOTE_REF, err))?;
    transaction.commit().map_err(|err| git_err(OP_UPDATE_REMOTE_REF, err))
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
    let remote_tips = remote_repo
        .references_glob(REMOTE_BRANCH_GLOB)
        .map_err(transfer_err)?
        .map(|reference| reference.map(|reference| reference.target()))
        .collect::<Result<Vec<Option<Oid>>, git2::Error>>()
        .map_err(transfer_err)?;
    for shared_tip in remote_tips.into_iter().flatten().filter(|oid| local_odb.exists(*oid)) {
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

fn tip_mismatch(branch_name: &str, expected_oid: Option<Oid>, observed_oid: Option<Oid>) -> Error {
    Error::Stack {
        reason: StackRejection::ExpectedTipMismatch {
            branch_name: branch_name.to_string(),
            expected_oid: lease_oid_text(expected_oid),
            observed_oid: lease_oid_text(observed_oid),
        },
    }
}

// see NGG-380: an absent remote ref is reported as git's zero OID
fn lease_oid_text(oid: Option<Oid>) -> String {
    match oid {
        Some(oid) => oid.to_string(),
        None => Oid::ZERO_SHA1.to_string(),
    }
}
