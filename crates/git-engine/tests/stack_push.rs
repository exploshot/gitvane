pub mod common;

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use common::{bare_remote::BareRemoteFixture, test_signature};
use git2::{Oid, Repository};
use git_engine::{
    lease_push_branches, CredentialRequest, CredentialSource, GitCredential, LeasePushBranch,
    LeasePushReport, LeasePushRequest, LeasePushStatus, STACK_MAX_NODES,
};
use shared_errors::{Error, Result, StackRejection};
use shared_types::{StackStepAction, StackStepState};

const ORIGIN: &str = "origin";
const MAIN_REF: &str = "refs/heads/main";
const HEAD_NAME: &str = "HEAD";
const OBJECTS_DIRECTORY: &str = "objects";
const LOCK_SUFFIX: &str = ".lock";
const FOREIGN_LOCK_CONTENT: &str = "held by another writer\n";
const BRANCH_A: &str = "stack-a";
const BRANCH_B: &str = "stack-b";
const BRANCH_C: &str = "stack-c";
const OTHER_CLONE_DIRECTORY: &str = "other-clone";
const HEADS_PREFIX: &str = "refs/heads/";
const PUBLISHED_MESSAGE: &str = "published layer";
const RESTACKED_MESSAGE: &str = "restacked layer";
const FOREIGN_MESSAGE: &str = "work from another clone";
const REF_LOG_MESSAGE: &str = "stack push fixture";
const UNCHANGED_FIXTURE: &str = "stack-push-unchanged";
const ADVANCED_FIXTURE: &str = "stack-push-advanced";
const ORDERED_FIXTURE: &str = "stack-push-ordered";
const VALIDATION_FIXTURE: &str = "stack-push-validation";
const ABSENT_FIXTURE: &str = "stack-push-absent";
const CREATE_ONLY_FIXTURE: &str = "stack-push-create-only";
const RESUME_FIXTURE: &str = "stack-push-resume";
const LOCKED_FIXTURE: &str = "stack-push-locked";
const SHORT_OID_LENGTH: usize = 12;
const OVERSIZED_EXTRA: usize = 1;
const INVALID_BRANCH_NAME: &str = "bad..name";

struct RefusingCredentialSource;

impl CredentialSource for RefusingCredentialSource {
    fn credential(&self, request: &CredentialRequest) -> Result<GitCredential> {
        Err(Error::MissingCredential {
            host: request.remote().host().to_string(),
            username: request.username_from_url().map(str::to_string),
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
struct RemoteSnapshot {
    references: BTreeMap<String, String>,
    reflogs: BTreeMap<String, Vec<String>>,
    object_files: BTreeSet<PathBuf>,
}

fn collect_files(directory: &Path, files: &mut BTreeSet<PathBuf>) {
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect_files(&path, files);
        } else {
            files.insert(path);
        }
    }
}

fn remote_snapshot(remote: &Repository) -> RemoteSnapshot {
    let mut references = BTreeMap::new();
    for reference in remote.references().unwrap() {
        let reference = reference.unwrap();
        let target = match reference.target() {
            Some(oid) => oid.to_string(),
            None => reference.symbolic_target().unwrap().unwrap().to_string(),
        };
        references.insert(reference.name().unwrap().to_string(), target);
    }
    let reflogs = references
        .keys()
        .map(String::as_str)
        .chain([HEAD_NAME])
        .map(|name| {
            let entries = remote
                .reflog(name)
                .unwrap()
                .iter()
                .map(|entry| format!("{} {}", entry.id_old(), entry.id_new()))
                .collect();
            (name.to_string(), entries)
        })
        .collect();
    let mut object_files = BTreeSet::new();
    collect_files(&remote.path().join(OBJECTS_DIRECTORY), &mut object_files);
    let snapshot = RemoteSnapshot { references, reflogs, object_files };
    assert!(snapshot.references.contains_key(MAIN_REF), "{snapshot:?}");
    assert!(!snapshot.object_files.is_empty(), "{snapshot:?}");
    snapshot
}

fn branch_ref(branch: &str) -> String {
    format!("{HEADS_PREFIX}{branch}")
}

fn repo_path(fixture: &BareRemoteFixture) -> &str {
    fixture.local.workdir().unwrap().to_str().unwrap()
}

fn commit_branch(repo: &Repository, branch: &str, parent: Oid, message: &str) -> Oid {
    let parent_commit = repo.find_commit(parent).unwrap();
    let tree = parent_commit.tree().unwrap();
    let signature = test_signature();
    let oid = repo.commit(None, &signature, &signature, message, &tree, &[&parent_commit]).unwrap();
    repo.reference(&branch_ref(branch), oid, true, REF_LOG_MESSAGE).unwrap();
    oid
}

fn main_tip(repo: &Repository) -> Oid {
    repo.refname_to_id(MAIN_REF).unwrap()
}

fn lease(branch: &str, expected: Option<Oid>) -> LeasePushBranch {
    LeasePushBranch {
        branch_name: branch.to_string(),
        expected_remote_oid: expected.map(|oid| oid.to_string()),
    }
}

fn request(branches: Vec<LeasePushBranch>) -> LeasePushRequest {
    LeasePushRequest { remote_name: ORIGIN.to_string(), branches }
}

fn lease_push(fixture: &BareRemoteFixture, branches: Vec<LeasePushBranch>) -> LeasePushReport {
    lease_push_branches(repo_path(fixture), &request(branches), &RefusingCredentialSource).unwrap()
}

fn publish(fixture: &BareRemoteFixture, branches: &[&str]) -> Vec<Oid> {
    let base = main_tip(&fixture.local);
    let published: Vec<Oid> = branches
        .iter()
        .map(|branch| {
            commit_branch(&fixture.local, branch, base, &format!("{PUBLISHED_MESSAGE} {branch}"))
        })
        .collect();
    let leases = branches.iter().map(|branch| lease(branch, None)).collect();
    let report = lease_push(fixture, leases);
    assert_eq!(report.branches.len(), branches.len());
    for (outcome, oid) in report.branches.iter().zip(&published) {
        assert!(matches!(outcome.status, LeasePushStatus::Pushed), "{:?}", outcome.status);
        assert_eq!(fixture.remote.refname_to_id(&branch_ref(&outcome.branch_name)).unwrap(), *oid);
    }
    published
}

fn restack(fixture: &BareRemoteFixture, branch: &str) -> Oid {
    let base = main_tip(&fixture.local);
    commit_branch(&fixture.local, branch, base, &format!("{RESTACKED_MESSAGE} {branch}"))
}

fn advance_from_other_clone(fixture: &BareRemoteFixture, branch: &str) -> Oid {
    let other = Repository::clone(
        fixture.remote.path().to_str().unwrap(),
        fixture.root().join(OTHER_CLONE_DIRECTORY),
    )
    .unwrap();
    let tracked = other.refname_to_id(&format!("refs/remotes/{ORIGIN}/{branch}")).unwrap();
    let advanced = commit_branch(&other, branch, tracked, FOREIGN_MESSAGE);
    let refspec = format!("{}:{}", branch_ref(branch), branch_ref(branch));
    other.find_remote(ORIGIN).unwrap().push(&[refspec.as_str()], None).unwrap();
    assert_eq!(fixture.remote.refname_to_id(&branch_ref(branch)).unwrap(), advanced);
    advanced
}

fn rejection(report: &LeasePushReport, index: usize) -> &Error {
    match &report.branches[index].status {
        LeasePushStatus::Rejected { error } => error,
        other => panic!("expected branch {index} to be rejected, got {other:?}"),
    }
}

fn assert_tip_mismatch(error: &Error, branch: &str, expected: Option<Oid>, observed: Option<Oid>) {
    let rendered =
        |oid: Option<Oid>| oid.map_or_else(|| Oid::ZERO_SHA1.to_string(), |oid| oid.to_string());
    match error {
        Error::Stack {
            reason: StackRejection::ExpectedTipMismatch { branch_name, expected_oid, observed_oid },
        } => {
            assert_eq!(branch_name, branch);
            assert_eq!(expected_oid, &rendered(expected));
            assert_eq!(observed_oid, &rendered(observed));
        }
        other => panic!("expected a lease mismatch, got {other}"),
    }
}

fn assert_refused_before_transport(
    fixture: &BareRemoteFixture,
    candidate: &LeasePushRequest,
    refusal: fn(&Error) -> bool,
) {
    let remote_before = remote_snapshot(&fixture.remote);
    let local_before = fixture.local.refname_to_id(&branch_ref(BRANCH_A)).unwrap();
    let error = lease_push_branches(repo_path(fixture), candidate, &RefusingCredentialSource)
        .expect_err("malformed lease request must be refused");
    assert!(refusal(&error), "unexpected refusal: {error}");
    assert_eq!(remote_snapshot(&fixture.remote), remote_before);
    assert_eq!(fixture.local.refname_to_id(&branch_ref(BRANCH_A)).unwrap(), local_before);
}

#[test]
fn unchanged_remote_accepts_a_restacked_non_fast_forward_lease_push() {
    let fixture = BareRemoteFixture::new(UNCHANGED_FIXTURE);
    let previous = publish(&fixture, &[BRANCH_A])[0];
    let restacked = restack(&fixture, BRANCH_A);
    assert_ne!(restacked, previous);
    assert!(!fixture.local.graph_descendant_of(restacked, previous).unwrap());
    let report = lease_push(&fixture, vec![lease(BRANCH_A, Some(previous))]);
    assert_eq!(report.remote_name, ORIGIN);
    assert_eq!(report.branches.len(), 1);
    let outcome = &report.branches[0];
    assert!(matches!(outcome.status, LeasePushStatus::Pushed), "{:?}", outcome.status);
    assert_eq!(outcome.local_oid, restacked.to_string());
    assert_eq!(outcome.journal_state(), StackStepState::Applied);
    assert_eq!(
        outcome.journal_action(ORIGIN),
        StackStepAction::Push {
            remote_name: ORIGIN.to_string(),
            expected_remote_oid: Some(previous.to_string()),
            new_oid: restacked.to_string(),
        }
    );
    assert_eq!(fixture.remote.refname_to_id(&branch_ref(BRANCH_A)).unwrap(), restacked);
    assert!(fixture.remote.find_commit(restacked).is_ok());
}

#[test]
fn remote_advanced_by_another_clone_rejects_with_expected_and_observed_oids() {
    let fixture = BareRemoteFixture::new(ADVANCED_FIXTURE);
    let previous = publish(&fixture, &[BRANCH_A])[0];
    let foreign = advance_from_other_clone(&fixture, BRANCH_A);
    let restacked = restack(&fixture, BRANCH_A);
    assert_ne!(foreign, previous);
    assert_ne!(restacked, foreign);
    let report = lease_push(&fixture, vec![lease(BRANCH_A, Some(previous))]);
    assert_eq!(report.branches.len(), 1);
    assert_tip_mismatch(rejection(&report, 0), BRANCH_A, Some(previous), Some(foreign));
    assert_eq!(report.branches[0].journal_state(), StackStepState::Failed);
    assert_eq!(fixture.remote.refname_to_id(&branch_ref(BRANCH_A)).unwrap(), foreign);
}

#[test]
fn expecting_a_tip_the_remote_does_not_have_rejects_with_the_zero_oid_observed() {
    let fixture = BareRemoteFixture::new(ABSENT_FIXTURE);
    let base = main_tip(&fixture.local);
    let local = commit_branch(&fixture.local, BRANCH_A, base, PUBLISHED_MESSAGE);
    let report = lease_push(&fixture, vec![lease(BRANCH_A, Some(base))]);
    assert_eq!(report.branches.len(), 1);
    assert_tip_mismatch(rejection(&report, 0), BRANCH_A, Some(base), None);
    assert_eq!(report.branches[0].local_oid, local.to_string());
    assert!(fixture.remote.refname_to_id(&branch_ref(BRANCH_A)).is_err());
}

#[test]
fn create_only_lease_rejects_when_the_remote_branch_already_exists() {
    let fixture = BareRemoteFixture::new(CREATE_ONLY_FIXTURE);
    let existing = publish(&fixture, &[BRANCH_A])[0];
    let restacked = restack(&fixture, BRANCH_A);
    assert_ne!(restacked, existing);
    let report = lease_push(&fixture, vec![lease(BRANCH_A, None)]);
    assert_eq!(report.branches.len(), 1);
    assert_tip_mismatch(rejection(&report, 0), BRANCH_A, None, Some(existing));
    assert_eq!(report.branches[0].journal_state(), StackStepState::Failed);
    assert_eq!(fixture.remote.refname_to_id(&branch_ref(BRANCH_A)).unwrap(), existing);
}

#[test]
fn resuming_an_already_applied_lease_reports_pushed_without_rewriting_the_remote() {
    let fixture = BareRemoteFixture::new(RESUME_FIXTURE);
    let previous = publish(&fixture, &[BRANCH_A])[0];
    let restacked = restack(&fixture, BRANCH_A);
    let applied = lease_push(&fixture, vec![lease(BRANCH_A, Some(previous))]);
    assert!(matches!(applied.branches[0].status, LeasePushStatus::Pushed));
    assert_eq!(fixture.remote.refname_to_id(&branch_ref(BRANCH_A)).unwrap(), restacked);
    let before_resume = remote_snapshot(&fixture.remote);
    let resumed = lease_push(&fixture, vec![lease(BRANCH_A, Some(previous))]);
    assert_eq!(resumed.branches.len(), 1);
    let outcome = &resumed.branches[0];
    assert!(matches!(outcome.status, LeasePushStatus::Pushed), "{:?}", outcome.status);
    assert_eq!(outcome.journal_state(), StackStepState::Applied);
    assert_eq!(outcome.local_oid, restacked.to_string());
    assert_eq!(remote_snapshot(&fixture.remote), before_resume);
}

#[test]
fn held_remote_ref_lock_refuses_the_lease_and_leaves_the_remote_untouched() {
    let fixture = BareRemoteFixture::new(LOCKED_FIXTURE);
    let previous = publish(&fixture, &[BRANCH_A])[0];
    let restacked = restack(&fixture, BRANCH_A);
    let lock_path = fixture.remote.path().join(format!("{}{LOCK_SUFFIX}", branch_ref(BRANCH_A)));
    std::fs::write(&lock_path, FOREIGN_LOCK_CONTENT).unwrap();
    let before = remote_snapshot(&fixture.remote);
    let report = lease_push(&fixture, vec![lease(BRANCH_A, Some(previous))]);
    assert_eq!(report.branches.len(), 1);
    assert!(matches!(rejection(&report, 0), Error::Git { .. }), "{:?}", report.branches[0].status);
    assert_eq!(report.branches[0].journal_state(), StackStepState::Failed);
    assert_eq!(remote_snapshot(&fixture.remote), before);
    assert_eq!(fixture.remote.refname_to_id(&branch_ref(BRANCH_A)).unwrap(), previous);
    assert_eq!(std::fs::read_to_string(&lock_path).unwrap(), FOREIGN_LOCK_CONTENT);
    assert!(fixture.remote.find_commit(restacked).is_err());
}

#[test]
fn second_of_three_rejected_reports_first_pushed_and_third_not_attempted() {
    let fixture = BareRemoteFixture::new(ORDERED_FIXTURE);
    let branches = [BRANCH_A, BRANCH_B, BRANCH_C];
    let published = publish(&fixture, &branches);
    let foreign = advance_from_other_clone(&fixture, BRANCH_B);
    let restacked: Vec<Oid> = branches.iter().map(|branch| restack(&fixture, branch)).collect();
    let leases: Vec<LeasePushBranch> = branches
        .iter()
        .zip(&published)
        .map(|(branch, previous)| lease(branch, Some(*previous)))
        .collect();
    let report = lease_push(&fixture, leases);
    let names: Vec<&str> = report.branches.iter().map(|o| o.branch_name.as_str()).collect();
    assert_eq!(names, branches);

    assert!(matches!(report.branches[0].status, LeasePushStatus::Pushed));
    assert_eq!(report.branches[0].journal_state(), StackStepState::Applied);
    assert_eq!(fixture.remote.refname_to_id(&branch_ref(BRANCH_A)).unwrap(), restacked[0]);

    assert_tip_mismatch(rejection(&report, 1), BRANCH_B, Some(published[1]), Some(foreign));
    assert_eq!(report.branches[1].journal_state(), StackStepState::Failed);
    assert_eq!(fixture.remote.refname_to_id(&branch_ref(BRANCH_B)).unwrap(), foreign);

    assert!(matches!(report.branches[2].status, LeasePushStatus::NotAttempted));
    assert_eq!(report.branches[2].journal_state(), StackStepState::Pending);
    assert_eq!(report.branches[2].local_oid, restacked[2].to_string());
    assert_eq!(fixture.remote.refname_to_id(&branch_ref(BRANCH_C)).unwrap(), published[2]);
}

#[test]
fn malformed_lease_requests_are_refused_before_any_transport() {
    let fixture = BareRemoteFixture::new(VALIDATION_FIXTURE);
    let base = main_tip(&fixture.local);
    commit_branch(&fixture.local, BRANCH_A, base, PUBLISHED_MESSAGE);
    let full = base.to_string();
    let is_validation: fn(&Error) -> bool = |error| matches!(error, Error::Validation { .. });
    assert_refused_before_transport(&fixture, &request(Vec::new()), is_validation);
    assert_refused_before_transport(
        &fixture,
        &request(vec![lease(BRANCH_A, None), lease(BRANCH_A, None)]),
        |error| {
            matches!(error, Error::Stack { reason: StackRejection::DuplicateBranchName { .. } })
        },
    );
    assert_refused_before_transport(
        &fixture,
        &request(vec![LeasePushBranch {
            branch_name: BRANCH_A.to_string(),
            expected_remote_oid: Some(full[..SHORT_OID_LENGTH].to_string()),
        }]),
        is_validation,
    );
    assert_refused_before_transport(
        &fixture,
        &request(vec![lease(BRANCH_A, Some(Oid::ZERO_SHA1))]),
        is_validation,
    );
    assert_refused_before_transport(
        &fixture,
        &request(vec![lease(INVALID_BRANCH_NAME, None)]),
        is_validation,
    );
    assert_refused_before_transport(
        &fixture,
        &request((0..STACK_MAX_NODES + OVERSIZED_EXTRA).map(|_| lease(BRANCH_A, None)).collect()),
        |error| matches!(error, Error::Stack { reason: StackRejection::TooManyNodes { .. } }),
    );
    assert!(fixture.remote.refname_to_id(&branch_ref(BRANCH_A)).is_err());
}
