use crate::common;

use common::{
    bare_remote::{BareRemoteFixture, MAIN_REF, ORIGIN, TRACKED_FILE},
    test_signature,
};
use git2::Oid;
use git_engine::{
    fetch_missing_review_commits, missing_review_commits, CredentialRequest, CredentialSource,
    GitCredential, ReviewCommitFetch,
};
use shared_errors::{Error, Result};

const FETCH_FIXTURE: &str = "review-commits-fetch";
const VALIDATION_FIXTURE: &str = "review-commits-validation";
const CHANGE_REQUEST_HEAD_REF: &str = "refs/pull/7/head";
const CHANGE_REQUEST_CONTENT: &str = "change request content\n";
const CHANGE_REQUEST_MESSAGE: &str = "change request commit";
const FILE_MODE: i32 = 0o100644;
const ABSENT_OID: &str = "0123456789012345678901234567890123456789";
const SHORT_OID: &str = "0123456";
const NON_HEX_OID: &str = "012345678901234567890123456789012345678z";
const DESTINATION_SOURCE_REF: &str = "refs/pull/7/head:refs/remotes/origin/pull-7";
const WILDCARD_SOURCE_REF: &str = "refs/pull/*/head";
const UNQUALIFIED_SOURCE_REF: &str = "pull/7/head";
const EXPECTED_PROBE_COUNT: usize = 2;
const DISTINCT_OID_RULES: usize = 3;
const DISTINCT_SOURCE_REF_RULES: usize = 3;

struct NeverCredentialSource;

impl CredentialSource for NeverCredentialSource {
    fn credential(&self, request: &CredentialRequest) -> Result<GitCredential> {
        Err(Error::MissingCredential {
            host: request.remote().host().to_string(),
            username: request.username_from_url().map(str::to_string),
        })
    }
}

fn publish_change_request_head(fixture: &BareRemoteFixture) -> Oid {
    let parent = fixture.remote.find_reference(MAIN_REF).unwrap().peel_to_commit().unwrap();
    let parent_tree = parent.tree().unwrap();
    let blob = fixture.remote.blob(CHANGE_REQUEST_CONTENT.as_bytes()).unwrap();
    let mut builder = fixture.remote.treebuilder(Some(&parent_tree)).unwrap();
    builder.insert(TRACKED_FILE, blob, FILE_MODE).unwrap();
    let tree_oid = builder.write().unwrap();
    let tree = fixture.remote.find_tree(tree_oid).unwrap();
    let signature = test_signature();
    fixture
        .remote
        .commit(
            Some(CHANGE_REQUEST_HEAD_REF),
            &signature,
            &signature,
            CHANGE_REQUEST_MESSAGE,
            &tree,
            &[&parent],
        )
        .unwrap()
}

fn local_path(fixture: &BareRemoteFixture) -> String {
    fixture.local.workdir().unwrap().to_str().unwrap().to_string()
}

#[test]
fn a_change_request_head_absent_from_the_clone_is_reported_then_downloaded_from_the_remote() {
    let fixture = BareRemoteFixture::new(FETCH_FIXTURE);
    let head = publish_change_request_head(&fixture).to_string();
    let base = fixture.local.head().unwrap().target().unwrap().to_string();
    let path = local_path(&fixture);
    let probe = vec![base.clone(), head.clone()];
    assert_eq!(probe.len(), EXPECTED_PROBE_COUNT);

    let missing = missing_review_commits(&path, &probe).unwrap();
    assert_eq!(missing, vec![head.clone()], "only the unfetched change request head is absent");

    let outstanding = fetch_missing_review_commits(
        &path,
        &ReviewCommitFetch {
            remote_name: ORIGIN.to_string(),
            source_ref: CHANGE_REQUEST_HEAD_REF.to_string(),
            commit_oids: probe.clone(),
        },
        &NeverCredentialSource,
    )
    .unwrap();
    assert!(outstanding.is_empty(), "the download must satisfy every probed commit");
    assert!(missing_review_commits(&path, &probe).unwrap().is_empty());
    assert!(fixture.local.find_reference(CHANGE_REQUEST_HEAD_REF).is_err());
    assert!(fixture.local.find_commit(Oid::from_str(&head).unwrap()).is_ok());
}

#[test]
fn a_present_change_request_head_downloads_nothing() {
    let fixture = BareRemoteFixture::new(VALIDATION_FIXTURE);
    let path = local_path(&fixture);
    let base = fixture.local.head().unwrap().target().unwrap().to_string();
    let probe = vec![base];
    assert_eq!(probe.len(), 1);
    let outstanding = fetch_missing_review_commits(
        &path,
        &ReviewCommitFetch {
            remote_name: ORIGIN.to_string(),
            source_ref: CHANGE_REQUEST_HEAD_REF.to_string(),
            commit_oids: probe,
        },
        &NeverCredentialSource,
    )
    .unwrap();
    assert!(outstanding.is_empty());
}

#[test]
fn malformed_commit_oids_and_source_refs_are_refused_before_any_transport() {
    let fixture = BareRemoteFixture::new("review-commits-refusals");
    let path = local_path(&fixture);
    let oid_rules = vec![Vec::new(), vec![SHORT_OID.to_string()], vec![NON_HEX_OID.to_string()]];
    assert_eq!(oid_rules.len(), DISTINCT_OID_RULES);
    for rule in &oid_rules {
        assert!(
            matches!(missing_review_commits(&path, rule), Err(Error::Validation { .. })),
            "a malformed commit oid set must refuse"
        );
    }

    let source_refs = vec![DESTINATION_SOURCE_REF, WILDCARD_SOURCE_REF, UNQUALIFIED_SOURCE_REF];
    assert_eq!(source_refs.len(), DISTINCT_SOURCE_REF_RULES);
    for source_ref in &source_refs {
        let outcome = fetch_missing_review_commits(
            &path,
            &ReviewCommitFetch {
                remote_name: ORIGIN.to_string(),
                source_ref: (*source_ref).to_string(),
                commit_oids: vec![ABSENT_OID.to_string()],
            },
            &NeverCredentialSource,
        );
        assert!(
            matches!(outcome, Err(Error::Validation { .. })),
            "a refspec that is not a single fully qualified source ref must refuse"
        );
    }
}
