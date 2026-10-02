use shared_errors::Error;
use store::{
    AnchorState, CommitOid, CredentialReference, DiffSide, LocalDirectoryPath, MAX_PATH_BYTES,
    MAX_PROVIDER_HOST_BYTES, ProviderHost, PullRequestState, RECORD_ID_LENGTH, RecordId,
    RepoRelativePath, ReviewDraftState, ReviewDraftVerdict, SAVED_VIEW_FILTER_MAX_TEXT_BYTES,
    SHORT_OID_LENGTH, SavedViewFilter, StoredDeployment, StoredProviderKind, WorktreePresence,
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

// see NGG-344: the stored host and the looked-up host must normalize to one
// byte sequence, because SQLite compares text with BINARY collation.
const HOST_EQUIVALENCE_CASES: [(&str, &str); 5] = [
    ("GitHub.com", "github.com"),
    ("git.Example.Internal", "git.example.internal"),
    ("gitlab.corp.", "gitlab.corp"),
    ("git_lab.corp", "git_lab.corp"),
    ("[FD00::1]", "[fd00::1]"),
];

const REJECTED_HOSTS: [&str; 17] = [
    "",
    "https://github.com",
    "github.com/api",
    "github.com?query=1",
    "github.com:8443",
    "github.com:443",
    "GITHUB.COM:443",
    "user@github.com",
    "-github.com",
    "github-.com",
    "git hub.com",
    "github\u{7f}.com",
    "[fd00::1",
    "fd00::1]",
    "[not-an-address]",
    "gitlab.corp..",
    ".",
];

const MIXED_CASE_HOST: &str = "GitHub.com";
const TRAILING_DOT_HOST: &str = "gitlab.corp.";
const UNDERSCORE_LABEL_HOST: &str = "git_lab.corp";
const ADDRESS_LITERAL_HOST: &str = "[FD00::1]";

#[test]
fn provider_host_normalizes_case_trailing_dot_and_address_literals() {
    let distinct_inputs: std::collections::HashSet<&str> =
        HOST_EQUIVALENCE_CASES.iter().map(|(raw, _)| *raw).collect();
    assert_eq!(
        distinct_inputs.len(),
        HOST_EQUIVALENCE_CASES.len(),
        "the equivalence table must not repeat an input"
    );
    for required in
        [MIXED_CASE_HOST, TRAILING_DOT_HOST, UNDERSCORE_LABEL_HOST, ADDRESS_LITERAL_HOST]
    {
        assert!(
            distinct_inputs.contains(required),
            "the equivalence table must exercise {required}"
        );
    }
    for (raw, expected) in HOST_EQUIVALENCE_CASES {
        let parsed = ProviderHost::parse(raw).expect("host accepted");
        assert_eq!(parsed.as_str(), expected, "normalization mismatch for {raw}");
        assert_eq!(parsed, ProviderHost::parse(expected).expect("host accepted"));
    }
}

#[test]
fn provider_host_rejects_anything_that_is_not_a_bare_dns_name_or_address_literal() {
    let distinct: std::collections::HashSet<&str> = REJECTED_HOSTS.iter().copied().collect();
    assert_eq!(distinct.len(), REJECTED_HOSTS.len(), "the rejection table must not repeat a case");
    assert!(
        REJECTED_HOSTS.iter().any(|raw| raw.contains(':')),
        "the rejection table must exercise a port suffix"
    );
    assert!(
        REJECTED_HOSTS.iter().any(|raw| raw.chars().any(char::is_control)),
        "the rejection table must exercise a control character"
    );
    let mut refused = 0usize;
    for raw in REJECTED_HOSTS {
        assert_validation(ProviderHost::parse(raw), &format!("provider host {raw:?}"));
        refused += 1;
    }
    assert_eq!(refused, REJECTED_HOSTS.len());
    let oversize = PADDING_CHARACTER.repeat(MAX_PROVIDER_HOST_BYTES + OVERSIZE_MARGIN);
    assert_validation(ProviderHost::parse(&oversize), "an oversize provider host");
}
