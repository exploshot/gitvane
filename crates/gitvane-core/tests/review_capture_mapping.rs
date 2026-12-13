use gitvane_core::review_analysis_start::map_review_capture;
use providers::contract::{
    dto::{ChangedFile, FileChangeKind},
    identity::{AccountId, AccountScope, Deployment, ProviderInstance, RemoteRepositoryId},
};
use providers::review_capture::{
    CapturedReviewFile, ProviderReviewCapture as CapturedReview, ReviewCaptureIdentity,
    ReviewCaptureTuple, ReviewComparisonBaseSource, ReviewComparisonCandidate,
    ReviewInventoryCompleteness, ReviewInventoryCountProvenance, ReviewInventoryProvenance,
    ReviewPatchCoverage, ReviewPatchProvenance,
};
use providers::transport::origin::InstanceOrigin;
use review_analysis::{
    ProviderPatchCoverage, ProviderReviewCandidateSource, ProviderReviewFileStatus,
};
use shared_types::provider::ProviderKind;

const ACCOUNT_ID: &str = "account";
const REPOSITORY_ID: &str = "repository";
const PULL_REQUEST_ID: &str = "pull-request";
const BASE_OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HEAD_OID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const TARGET_TIP: &str = "cccccccccccccccccccccccccccccccccccccccc";
const CAPTURED_AT: i64 = 123;

#[test]
fn maps_captured_review_into_shared_provider_and_comparison_records() {
    let api = InstanceOrigin::parse("https://github.com/api").expect("API origin");
    let web = InstanceOrigin::parse("https://github.com").expect("web origin");
    let account_scope = AccountScope::new(
        ProviderInstance::new(ProviderKind::GitHub, Deployment::Cloud, api, web),
        AccountId::new("fixture").expect("account"),
    );
    let tuple = ReviewCaptureTuple {
        target_repository_id: RemoteRepositoryId::new(REPOSITORY_ID).expect("repository id"),
        target_ref: "main".to_owned(),
        target_tip: TARGET_TIP.to_owned(),
        head_oid: HEAD_OID.to_owned(),
    };
    let captured = CapturedReview {
        identity: ReviewCaptureIdentity {
            provider_kind: ProviderKind::GitHub,
            account_scope,
            target_repository_id: RemoteRepositoryId::new(REPOSITORY_ID)
                .expect("identity repository id"),
            change_request_id: PULL_REQUEST_ID.to_owned(),
            number: 7,
        },
        before: tuple.clone(),
        after: tuple,
        comparison_candidate: ReviewComparisonCandidate {
            oid: BASE_OID.to_owned(),
            source: ReviewComparisonBaseSource::GithubPinnedCompare,
        },
        selected_version: None,
        inventory_completeness: ReviewInventoryCompleteness::Complete,
        inventory_provenance: ReviewInventoryProvenance {
            expected_file_count: 2,
            expected_file_count_provenance: ReviewInventoryCountProvenance::GithubPullChangedFiles,
            observed_file_count: 2,
            page_count: 1,
            terminal_page_observed: true,
        },
        files: vec![
            CapturedReviewFile {
                collector_id: "0:src/lib.rs".to_owned(),
                file: ChangedFile {
                    path: "src/lib.rs".to_owned(),
                    previous_path: None,
                    mode_change: None,
                    kind: FileChangeKind::Modified,
                    additions: Some(1),
                    deletions: Some(1),
                    binary: Some(false),
                    patch: Some("@@ -1 +1 @@\n-before\n+after\n".to_owned()),
                    supplied_patch: None,
                    blob_oid: None,
                },
                coverage: ReviewPatchCoverage::Complete,
                patch_provenance: ReviewPatchProvenance::GithubFiles,
            },
            CapturedReviewFile {
                collector_id: "1:asset.bin".to_owned(),
                file: ChangedFile {
                    path: "asset.bin".to_owned(),
                    previous_path: None,
                    mode_change: None,
                    kind: FileChangeKind::Added,
                    additions: None,
                    deletions: None,
                    binary: Some(true),
                    patch: None,
                    supplied_patch: None,
                    blob_oid: None,
                },
                coverage: ReviewPatchCoverage::Empty,
                patch_provenance: ReviewPatchProvenance::GithubFiles,
            },
        ],
    };

    let (capture, comparison) = map_review_capture(
        &captured,
        ACCOUNT_ID,
        REPOSITORY_ID,
        PULL_REQUEST_ID,
        true,
        CAPTURED_AT,
    )
    .expect("capture mapping");

    assert!(capture.files.len() >= 2);
    assert_eq!(capture.scope.provider_account_id, ACCOUNT_ID);
    assert_eq!(capture.scope.provider_repository_id, REPOSITORY_ID);
    assert_eq!(capture.scope.pull_request_id, PULL_REQUEST_ID);
    assert_eq!(capture.candidate_source, ProviderReviewCandidateSource::GithubPinnedCompare);
    assert!(capture.prefer_local);
    assert_eq!(capture.files[0].status, ProviderReviewFileStatus::Modified);
    // see NGG-1540
    assert_eq!(
        capture.files[0].coverage,
        ProviderPatchCoverage::Complete { hunk_count: 1, line_count: 2 }
    );
    assert_eq!(
        capture.files[1].coverage,
        ProviderPatchCoverage::NoTextualChanges {
            reason: shared_types::ReviewNoTextualChangeReason::Binary,
        }
    );
    assert_eq!(comparison.captured_at, CAPTURED_AT);
    assert_eq!(comparison.candidate_metadata, r#"{"candidateSource":"githubPinnedCompare"}"#);
}
