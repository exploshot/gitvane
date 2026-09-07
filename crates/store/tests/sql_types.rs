use shared_errors::Error;
use store::{
    AnchorState, CommitOid, CredentialReference, DiffSide, LocalDirectoryPath, PullRequestState,
    RecordId, RepoRelativePath, ReviewDraftState, ReviewDraftVerdict, SavedViewFilter,
    StoredDeployment, StoredProviderKind, WorktreePresence, MAX_PATH_BYTES, RECORD_ID_LENGTH,
    SAVED_VIEW_FILTER_MAX_TEXT_BYTES, SHORT_OID_LENGTH,
};

const UNKNOWN_LABEL: &str = "not_a_variant";
const PADDING_CHARACTER: &str = "a";
const OVERSIZE_MARGIN: usize = 1;

fn assert_validation(outcome: Result<impl std::fmt::Debug, Error>, subject: &str) {
    match outcome {
        Ok(accepted) => panic!("{subject} was accepted: {accepted:?}"),
        Err(Error::Validation { .. }) => (),
        Err(other) => panic!("{subject} produced the wrong variant: {other:?}"),
    }
}

#[test]
fn record_id_rejects_every_malformed_shape() {
    let rejected = [
        String::new(),
        PADDING_CHARACTER.repeat(RECORD_ID_LENGTH - 1),
        PADDING_CHARACTER.repeat(RECORD_ID_LENGTH + 1),
        "A".repeat(RECORD_ID_LENGTH),
        "z".repeat(RECORD_ID_LENGTH),
    ];
    assert!(!rejected.is_empty());
    let mut refused = 0usize;
    for candidate in &rejected {
        assert_validation(RecordId::parse(candidate), "record id");
        refused += 1;
    }
    assert_eq!(refused, rejected.len());
    assert!(RecordId::parse(&PADDING_CHARACTER.repeat(RECORD_ID_LENGTH)).is_ok());
}

#[test]
fn commit_oid_rejects_every_malformed_shape() {
    let rejected = [
        String::new(),
        PADDING_CHARACTER.repeat(SHORT_OID_LENGTH - 1),
        PADDING_CHARACTER.repeat(SHORT_OID_LENGTH + 1),
        "F".repeat(SHORT_OID_LENGTH),
        "g".repeat(SHORT_OID_LENGTH),
    ];
    assert!(!rejected.is_empty());
    let mut refused = 0usize;
    for candidate in &rejected {
        assert_validation(CommitOid::parse(candidate), "commit oid");
        refused += 1;
    }
    assert_eq!(refused, rejected.len());
    assert!(CommitOid::parse(&PADDING_CHARACTER.repeat(SHORT_OID_LENGTH)).is_ok());
}

#[test]
fn credential_reference_rejects_foreign_schemes_and_unsafe_handles() {
    let rejected = [
        String::new(),
        "github.com/ngg".to_string(),
        "env:TOKEN".to_string(),
        "keychain:".to_string(),
        "keychain:ngg token".to_string(),
        format!("keychain:{}", PADDING_CHARACTER.repeat(1_024)),
    ];
    assert!(!rejected.is_empty());
    let mut refused = 0usize;
    for candidate in &rejected {
        assert_validation(CredentialReference::parse(candidate), "credential reference");
        refused += 1;
    }
    assert_eq!(refused, rejected.len());
    assert!(CredentialReference::parse("keychain:github.com/ngg").is_ok());
}

#[test]
fn repo_relative_path_rejects_traversal_absolutes_and_git_metadata() {
    let rejected = [
        String::new(),
        "/etc/passwd".to_string(),
        "C:\\windows\\system32".to_string(),
        "crates\\store\\src".to_string(),
        "../../etc/passwd".to_string(),
        "crates/./store".to_string(),
        "crates//store".to_string(),
        ".git/config".to_string(),
        "crates/.GIT/config".to_string(),
        PADDING_CHARACTER.repeat(MAX_PATH_BYTES + OVERSIZE_MARGIN),
    ];
    assert!(!rejected.is_empty());
    let mut refused = 0usize;
    for candidate in &rejected {
        assert_validation(RepoRelativePath::parse(candidate), "repo relative path");
        refused += 1;
    }
    assert_eq!(refused, rejected.len());
    assert!(RepoRelativePath::parse("crates/store/src/sql/store.rs").is_ok());
}

#[test]
fn local_directory_path_rejects_relative_and_traversing_paths() {
    let rejected = [
        String::new(),
        "workspace/ngg".to_string(),
        "C:workspace".to_string(),
        "/workspace/../etc".to_string(),
        "/workspace/./ngg".to_string(),
        PADDING_CHARACTER.repeat(MAX_PATH_BYTES + OVERSIZE_MARGIN),
    ];
    assert!(!rejected.is_empty());
    let mut refused = 0usize;
    for candidate in &rejected {
        assert_validation(LocalDirectoryPath::parse(candidate), "local directory path");
        refused += 1;
    }
    assert_eq!(refused, rejected.len());
    assert!(LocalDirectoryPath::parse("/workspace/ngg/.git").is_ok());
}

#[test]
fn every_labelled_column_type_rejects_an_unknown_label() {
    let mut refused = 0usize;
    assert_validation(StoredProviderKind::parse(UNKNOWN_LABEL), "provider kind");
    refused += 1;
    assert_validation(StoredDeployment::parse(UNKNOWN_LABEL), "deployment");
    refused += 1;
    assert_validation(PullRequestState::parse(UNKNOWN_LABEL), "pull request state");
    refused += 1;
    assert_validation(ReviewDraftState::parse(UNKNOWN_LABEL), "review draft state");
    refused += 1;
    assert_validation(ReviewDraftVerdict::parse(UNKNOWN_LABEL), "review draft verdict");
    refused += 1;
    assert_validation(DiffSide::parse(UNKNOWN_LABEL), "diff side");
    refused += 1;
    assert_validation(AnchorState::parse(UNKNOWN_LABEL), "anchor state");
    refused += 1;
    assert_validation(WorktreePresence::parse(UNKNOWN_LABEL), "worktree presence");
    refused += 1;

    const LABELLED_TYPE_COUNT: usize = 8;
    assert_eq!(refused, LABELLED_TYPE_COUNT);
}

#[test]
fn every_labelled_column_type_round_trips_its_own_label() {
    let labels = [
        StoredProviderKind::GitHub.as_str(),
        StoredDeployment::SelfHosted.as_str(),
        PullRequestState::Merged.as_str(),
        ReviewDraftState::Submitted.as_str(),
        ReviewDraftVerdict::ChangesRequested.as_str(),
        DiffSide::Original.as_str(),
        AnchorState::Stale.as_str(),
        WorktreePresence::Missing.as_str(),
    ];
    assert!(!labels.is_empty());
    assert_eq!(
        StoredProviderKind::parse(labels[0]).expect("provider kind"),
        StoredProviderKind::GitHub
    );
    assert_eq!(
        StoredDeployment::parse(labels[1]).expect("deployment"),
        StoredDeployment::SelfHosted
    );
    assert_eq!(
        PullRequestState::parse(labels[2]).expect("pull request state"),
        PullRequestState::Merged
    );
    assert_eq!(
        ReviewDraftState::parse(labels[3]).expect("review draft state"),
        ReviewDraftState::Submitted
    );
    assert_eq!(
        ReviewDraftVerdict::parse(labels[4]).expect("review draft verdict"),
        ReviewDraftVerdict::ChangesRequested
    );
    assert_eq!(DiffSide::parse(labels[5]).expect("diff side"), DiffSide::Original);
    assert_eq!(AnchorState::parse(labels[6]).expect("anchor state"), AnchorState::Stale);
    assert_eq!(
        WorktreePresence::parse(labels[7]).expect("worktree presence"),
        WorktreePresence::Missing
    );
}

#[test]
fn a_saved_view_filter_refuses_empty_groups_and_oversized_needles() {
    assert_validation(SavedViewFilter::All(Vec::new()).validated(), "empty filter group");
    assert_validation(SavedViewFilter::Any(Vec::new()).validated(), "empty filter group");
    assert_validation(
        SavedViewFilter::TitleContains(
            PADDING_CHARACTER.repeat(SAVED_VIEW_FILTER_MAX_TEXT_BYTES + OVERSIZE_MARGIN),
        )
        .validated(),
        "oversized filter needle",
    );
    assert!(SavedViewFilter::StateEquals(PullRequestState::Open).validated().is_ok());
}
