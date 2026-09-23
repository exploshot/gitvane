pub mod common;

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use common::{bare_remote::BareRemoteFixture, test_signature};
use git2::{Oid, Repository};
use git_engine::{
    decide_submission_lease, lease_push_submission_layer, observe_remote_branch_tips,
    CredentialRequest, CredentialSource, GitCredential, PushDecision, SubmissionLeasePushOutcome,
    STACK_MAX_NODES,
};
use shared_errors::{DispatchPhase, Error, Result, StackRejection};
use shared_types::{StackSubmissionLayer, StackSubmissionRemoteTip};

const ORIGIN: &str = "origin";
const MAIN_REF: &str = "refs/heads/main";
const HEAD_NAME: &str = "HEAD";
const OBJECTS_DIRECTORY: &str = "objects";
const LOCK_SUFFIX: &str = ".lock";
const FOREIGN_LOCK_CONTENT: &str = "held by another writer\n";
const BRANCH_A: &str = "stack-a";
const OTHER_CLONE_DIRECTORY: &str = "other-clone";
const HEADS_PREFIX: &str = "refs/heads/";
const PUBLISHED_MESSAGE: &str = "published layer";
const RESTACKED_MESSAGE: &str = "restacked layer";
const FOREIGN_MESSAGE: &str = "work from another clone";
const REF_LOG_MESSAGE: &str = "stack push fixture";
const UNCHANGED_FIXTURE: &str = "stack-push-unchanged";
const ADVANCED_FIXTURE: &str = "stack-push-advanced";
const VALIDATION_FIXTURE: &str = "stack-push-validation";
const ABSENT_FIXTURE: &str = "stack-push-absent";
const CREATE_ONLY_FIXTURE: &str = "stack-push-create-only";
const RESUME_FIXTURE: &str = "stack-push-resume";
const LOCKED_FIXTURE: &str = "stack-push-locked";
const INVALID_BRANCH_NAME: &str = "bad..name";
const LOCAL_PRS_FIXTURE: &str = "stack-push-local-prs";
const LOCAL_PRS_REF: &str = "refs/local-prs/private";
const OBSERVE_EXISTING_FIXTURE: &str = "stack-observe-existing";
const OBSERVE_ABSENT_FIXTURE: &str = "stack-observe-absent";
const LOCAL_DRIFT_FIXTURE: &str = "stack-push-local-drift";
const OBSERVE_INVALID_FIXTURE: &str = "stack-observe-invalid";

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

fn reference_targets(repo: &Repository) -> BTreeMap<String, String> {
    repo.references()
        .unwrap()
        .map(|reference| {
            let reference = reference.unwrap();
            let target = match reference.target() {
                Some(oid) => oid.to_string(),
                None => reference.symbolic_target().unwrap().unwrap().to_string(),
            };
            (reference.name().unwrap().to_string(), target)
        })
        .collect()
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

fn layer(branch: &str, oid: Oid) -> StackSubmissionLayer {
    StackSubmissionLayer {
        branch_name: branch.to_string(),
        tip_oid: oid.to_string(),
        provider_binding: None,
    }
}

fn at(oid: Oid) -> StackSubmissionRemoteTip {
    StackSubmissionRemoteTip::AtOid { oid: oid.to_string() }
}

fn push(
    fixture: &BareRemoteFixture,
    branch: &str,
    oid: Oid,
    fence: StackSubmissionRemoteTip,
) -> Result<SubmissionLeasePushOutcome> {
    lease_push_submission_layer(
        repo_path(fixture),
        ORIGIN,
        &layer(branch, oid),
        &fence,
        &RefusingCredentialSource,
    )
}

fn publish(fixture: &BareRemoteFixture, branches: &[&str]) -> Vec<Oid> {
    assert!(!branches.is_empty());
    let base = main_tip(&fixture.local);
    branches
        .iter()
        .map(|branch| {
            let oid = commit_branch(&fixture.local, branch, base, PUBLISHED_MESSAGE);
            assert_eq!(
                push(fixture, branch, oid, StackSubmissionRemoteTip::Absent).unwrap(),
                SubmissionLeasePushOutcome::Pushed
            );
            oid
        })
        .collect()
}

fn restack(fixture: &BareRemoteFixture, branch: &str) -> Oid {
    commit_branch(&fixture.local, branch, main_tip(&fixture.local), RESTACKED_MESSAGE)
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
    advanced
}

fn rejected_tip(outcome: SubmissionLeasePushOutcome) -> StackSubmissionRemoteTip {
    match outcome {
        SubmissionLeasePushOutcome::Rejected { observed_remote_tip } => observed_remote_tip,
        other => panic!("expected rejected lease, got {other:?}"),
    }
}

#[test]
fn unchanged_remote_accepts_a_restacked_non_fast_forward_lease_push() {
    let fixture = BareRemoteFixture::new(UNCHANGED_FIXTURE);
    let previous = publish(&fixture, &[BRANCH_A])[0];
    let restacked = restack(&fixture, BRANCH_A);
    assert_ne!(restacked, previous);
    assert!(!fixture.local.graph_descendant_of(restacked, previous).unwrap());
    assert_eq!(
        push(&fixture, BRANCH_A, restacked, at(previous)).unwrap(),
        SubmissionLeasePushOutcome::Pushed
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
    assert_eq!(
        rejected_tip(push(&fixture, BRANCH_A, restacked, at(previous)).unwrap()),
        at(foreign)
    );
    assert_eq!(fixture.remote.refname_to_id(&branch_ref(BRANCH_A)).unwrap(), foreign);
}

#[test]
fn expecting_a_tip_the_remote_does_not_have_rejects_with_the_remote_observed_absent() {
    let fixture = BareRemoteFixture::new(ABSENT_FIXTURE);
    let base = main_tip(&fixture.local);
    let local = commit_branch(&fixture.local, BRANCH_A, base, PUBLISHED_MESSAGE);
    assert_eq!(
        rejected_tip(push(&fixture, BRANCH_A, local, at(base)).unwrap()),
        StackSubmissionRemoteTip::Absent
    );
    assert!(fixture.remote.refname_to_id(&branch_ref(BRANCH_A)).is_err());
}

#[test]
fn create_only_lease_rejects_when_the_remote_branch_already_exists() {
    let fixture = BareRemoteFixture::new(CREATE_ONLY_FIXTURE);
    let existing = publish(&fixture, &[BRANCH_A])[0];
    let restacked = restack(&fixture, BRANCH_A);
    assert_eq!(
        rejected_tip(
            push(&fixture, BRANCH_A, restacked, StackSubmissionRemoteTip::Absent).unwrap()
        ),
        at(existing)
    );
    assert_eq!(fixture.remote.refname_to_id(&branch_ref(BRANCH_A)).unwrap(), existing);
}

#[test]
fn resuming_an_already_applied_lease_reports_already_applied_without_rewriting_the_remote() {
    let fixture = BareRemoteFixture::new(RESUME_FIXTURE);
    let previous = publish(&fixture, &[BRANCH_A])[0];
    let restacked = restack(&fixture, BRANCH_A);
    assert_eq!(
        push(&fixture, BRANCH_A, restacked, at(previous)).unwrap(),
        SubmissionLeasePushOutcome::Pushed
    );
    let before = remote_snapshot(&fixture.remote);
    assert_eq!(
        push(&fixture, BRANCH_A, restacked, at(previous)).unwrap(),
        SubmissionLeasePushOutcome::AlreadyApplied
    );
    assert_eq!(remote_snapshot(&fixture.remote), before);
}

#[test]
fn held_remote_ref_lock_refuses_the_lease_and_leaves_the_remote_untouched() {
    let fixture = BareRemoteFixture::new(LOCKED_FIXTURE);
    let previous = publish(&fixture, &[BRANCH_A])[0];
    let restacked = restack(&fixture, BRANCH_A);
    let lock_path = fixture.remote.path().join(format!("{}{LOCK_SUFFIX}", branch_ref(BRANCH_A)));
    std::fs::write(&lock_path, FOREIGN_LOCK_CONTENT).unwrap();
    let before = remote_snapshot(&fixture.remote);
    assert!(matches!(
        push(&fixture, BRANCH_A, restacked, at(previous)),
        Err(Error::Dispatch { phase: DispatchPhase::PreSend, source })
            if matches!(*source, Error::Git { .. })
    ));
    assert_eq!(remote_snapshot(&fixture.remote), before);
    assert_eq!(std::fs::read_to_string(&lock_path).unwrap(), FOREIGN_LOCK_CONTENT);
}

#[test]
fn malformed_lease_requests_are_refused_before_any_transport() {
    let fixture = BareRemoteFixture::new(VALIDATION_FIXTURE);
    let base = main_tip(&fixture.local);
    let local = commit_branch(&fixture.local, BRANCH_A, base, PUBLISHED_MESSAGE);
    let before = remote_snapshot(&fixture.remote);
    let cases = [
        (INVALID_BRANCH_NAME, local.to_string(), StackSubmissionRemoteTip::Absent),
        (BRANCH_A, "short".to_string(), StackSubmissionRemoteTip::Absent),
        (BRANCH_A, local.to_string(), at(Oid::ZERO_SHA1)),
    ];
    assert!(!cases.is_empty());
    for (branch, oid, fence) in cases {
        let candidate = StackSubmissionLayer {
            branch_name: branch.to_string(),
            tip_oid: oid,
            provider_binding: None,
        };
        assert!(matches!(
            lease_push_submission_layer(
                repo_path(&fixture),
                ORIGIN,
                &candidate,
                &fence,
                &RefusingCredentialSource
            ),
            Err(Error::Dispatch { phase: DispatchPhase::PreSend, .. })
        ));
        assert_eq!(remote_snapshot(&fixture.remote), before);
    }
}

#[test]
fn submission_push_never_sends_refs_local_prs() {
    let fixture = BareRemoteFixture::new(LOCAL_PRS_FIXTURE);
    let base = main_tip(&fixture.local);
    fixture.local.reference(LOCAL_PRS_REF, base, true, REF_LOG_MESSAGE).unwrap();
    let oid = commit_branch(&fixture.local, BRANCH_A, base, PUBLISHED_MESSAGE);
    assert_eq!(
        push(&fixture, BRANCH_A, oid, StackSubmissionRemoteTip::Absent).unwrap(),
        SubmissionLeasePushOutcome::Pushed
    );
    assert!(fixture.remote.find_reference(LOCAL_PRS_REF).is_err());
    assert_eq!(fixture.remote.refname_to_id(&branch_ref(BRANCH_A)).unwrap(), oid);
}

#[test]
fn observe_remote_branch_tips_reads_the_advertisement_without_fetching() {
    let fixture = BareRemoteFixture::new(OBSERVE_EXISTING_FIXTURE);
    let published = publish(&fixture, &[BRANCH_A])[0];
    let foreign = advance_from_other_clone(&fixture, BRANCH_A);
    assert_ne!(foreign, published);
    assert!(fixture.local.find_commit(foreign).is_err());
    let local_refs_before = reference_targets(&fixture.local);
    assert!(!local_refs_before.is_empty());
    let tips = observe_remote_branch_tips(
        repo_path(&fixture),
        ORIGIN,
        &[BRANCH_A.to_string()],
        &RefusingCredentialSource,
    )
    .unwrap();
    assert_eq!(tips.len(), 1);
    assert_eq!(tips[0].tip, at(foreign));
    let local_refs_after = reference_targets(&fixture.local);
    assert_eq!(local_refs_after, local_refs_before);
    assert!(fixture.local.find_commit(foreign).is_err());
}

#[test]
fn observe_remote_branch_tips_reports_a_missing_branch_as_absent() {
    let fixture = BareRemoteFixture::new(OBSERVE_ABSENT_FIXTURE);
    let tips = observe_remote_branch_tips(
        repo_path(&fixture),
        ORIGIN,
        &[BRANCH_A.to_string()],
        &RefusingCredentialSource,
    )
    .unwrap();
    assert_eq!(tips.len(), 1);
    assert_eq!(tips[0].tip, StackSubmissionRemoteTip::Absent);
}

#[test]
fn local_tip_drift_reports_the_expected_and_observed_tips() {
    let fixture = BareRemoteFixture::new(LOCAL_DRIFT_FIXTURE);
    let root = main_tip(&fixture.local);
    let original = commit_branch(&fixture.local, BRANCH_A, root, PUBLISHED_MESSAGE);
    let moved = commit_branch(&fixture.local, BRANCH_A, root, RESTACKED_MESSAGE);
    let result = push(&fixture, BRANCH_A, original, StackSubmissionRemoteTip::Absent);
    assert!(matches!(
        result,
        Err(Error::Dispatch { phase: DispatchPhase::PreSend, source })
            if matches!(*source, Error::Stack { reason: StackRejection::ExpectedTipMismatch { branch_name, expected_oid, observed_oid } }
                if branch_name == BRANCH_A && expected_oid == original.to_string() && observed_oid == moved.to_string())
    ));
    assert!(fixture.remote.find_reference(&branch_ref(BRANCH_A)).is_err());
}

#[test]
fn lease_decision_refuses_changed_and_absent_advertisements() {
    let local = Oid::from_str(&"1".repeat(40)).unwrap();
    let expected = Oid::from_str(&"2".repeat(40)).unwrap();
    let changed = Oid::from_str(&"3".repeat(40)).unwrap();
    assert_eq!(decide_submission_lease(local, Some(expected), Some(expected)), PushDecision::Push);
    assert_eq!(
        decide_submission_lease(local, Some(expected), Some(local)),
        PushDecision::AlreadyApplied
    );
    assert_eq!(
        decide_submission_lease(local, Some(expected), Some(changed)),
        PushDecision::LeaseMismatch
    );
    assert_eq!(decide_submission_lease(local, Some(expected), None), PushDecision::LeaseMismatch);
}

#[test]
fn observation_refuses_duplicate_names_and_returns_empty_without_a_connection() {
    let fixture = BareRemoteFixture::new(OBSERVE_INVALID_FIXTURE);
    let names = [BRANCH_A.to_string(), BRANCH_A.to_string()];
    assert!(observe_remote_branch_tips(
        repo_path(&fixture),
        ORIGIN,
        &names,
        &RefusingCredentialSource
    )
    .is_err());
    assert_eq!(
        observe_remote_branch_tips(repo_path(&fixture), ORIGIN, &[], &RefusingCredentialSource)
            .unwrap(),
        Vec::new()
    );
    let too_many: Vec<String> =
        (0..=STACK_MAX_NODES).map(|index| format!("layer-{index}")).collect();
    assert!(matches!(
        observe_remote_branch_tips(repo_path(&fixture), ORIGIN, &too_many, &RefusingCredentialSource),
        Err(Error::Stack { reason: StackRejection::TooManyNodes { count, max } })
            if count == too_many.len() && max == STACK_MAX_NODES
    ));
}
