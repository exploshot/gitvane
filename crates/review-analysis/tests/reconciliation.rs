use std::fs;
use std::path::Path;

use git2::{IndexAddOption, Repository, Signature};
use review_analysis::{
    analyze_pull_request, reconcile_review_capture, ProviderPatchCoverage,
    ProviderReviewCandidateSource, ProviderReviewCapture, ProviderReviewFence, ProviderReviewFile,
    ProviderReviewFileStatus,
};
use shared_errors::Error;
use shared_types::{
    provider::ProviderKind, ReviewAnalysisScope, ReviewFileLineCoverage,
    ReviewLineUnavailableReason, MAX_REVIEW_ANALYSIS_FILES, MAX_REVIEW_ANALYSIS_JSON_BYTES,
    MAX_REVIEW_PATH_BYTES,
};
use tempfile::TempDir;

const BASE_CONTENT: &str = "before\n";
const HEAD_CONTENT: &str = "after\n";
const COMPLETE_PATCH: &[u8] = b"@@ -1 +1 @@\n-before\n+after\n";
const ADDED_PATCH: &[u8] = b"@@ -0,0 +1 @@\n+value\n";
const NO_NEWLINE_PATCH: &[u8] =
    b"@@ -1 +1 @@\n-before\n\\ No newline at end of file\n+after\n\\ No newline at end of file\n";
const OLD_NO_NEWLINE_PATCH: &[u8] = b"@@ -1 +1 @@\n-before\n\\ No newline at end of file\n+after\n";
const NEW_NO_NEWLINE_PATCH: &[u8] = b"@@ -1 +1 @@\n-before\n+after\n\\ No newline at end of file\n";
const MISPLACED_NO_NEWLINE_PATCH: &[u8] =
    b"@@ -1 +1 @@\n-before\n+after\n\\ No newline at end of file\n";
const TRUNCATED_NO_NEWLINE_MARKER_PATCH: &[u8] =
    b"@@ -1 +1 @@\n-before\n\\ No newline at end of file\n+after\n\\ No newline at end of file";

struct Fixture {
    directory: TempDir,
    base_oid: String,
    head_oid: String,
}

fn write(root: &Path, path: &str, content: &[u8]) {
    let target = root.join(path);
    fs::create_dir_all(target.parent().expect("fixture parent")).expect("create fixture parent");
    fs::write(target, content).expect("write fixture file");
}

fn commit(repository: &Repository, message: &str) -> String {
    let mut index = repository.index().expect("open fixture index");
    index.add_all(["*"].iter(), IndexAddOption::DEFAULT, None).expect("stage fixture files");
    index.write().expect("write fixture index");
    let tree_oid = index.write_tree().expect("write fixture tree");
    let tree = repository.find_tree(tree_oid).expect("find fixture tree");
    let signature = Signature::now("Fixture", "fixture@example.com").expect("fixture signature");
    let parent = repository
        .head()
        .ok()
        .and_then(|head| head.target())
        .map(|oid| repository.find_commit(oid).expect("find fixture parent"));
    let parents = parent.iter().collect::<Vec<_>>();
    repository
        .commit(Some("HEAD"), &signature, &signature, message, &tree, &parents)
        .expect("commit fixture")
        .to_string()
}

fn fixture() -> Fixture {
    let directory = tempfile::tempdir().expect("create fixture directory");
    let repository = Repository::init(directory.path()).expect("initialize fixture repository");
    write(directory.path(), "src/lib.rs", BASE_CONTENT.as_bytes());
    let base_oid = commit(&repository, "base");
    write(directory.path(), "src/lib.rs", HEAD_CONTENT.as_bytes());
    let head_oid = commit(&repository, "head");
    Fixture { directory, base_oid, head_oid }
}

fn scope(base_oid: String, head_oid: String) -> ReviewAnalysisScope {
    ReviewAnalysisScope {
        provider_kind: ProviderKind::GitHub,
        provider_account_id: "account-1".to_string(),
        provider_repository_id: "repository-1".to_string(),
        pull_request_id: "pull-request-1".to_string(),
        base_oid,
        head_oid,
    }
}

fn complete_file() -> ProviderReviewFile {
    ProviderReviewFile {
        collector_id: "0:src/lib.rs".to_string(),
        path: "src/lib.rs".to_string(),
        previous_path: None,
        status: ProviderReviewFileStatus::Modified,
        patch: Some(COMPLETE_PATCH.to_vec()),
        coverage: ProviderPatchCoverage::Complete { hunk_count: 1, line_count: 2 },
    }
}

fn fence(target_tip_oid: String, head_oid: String) -> ProviderReviewFence {
    ProviderReviewFence {
        target_repository_id: "repository-1".to_string(),
        target_ref: "main".to_string(),
        target_tip_oid,
        head_oid,
    }
}

fn capture(fixture: &Fixture, files: Vec<ProviderReviewFile>) -> ProviderReviewCapture {
    let fence = fence(fixture.base_oid.clone(), fixture.head_oid.clone());
    ProviderReviewCapture {
        scope: scope(fixture.base_oid.clone(), fixture.head_oid.clone()),
        candidate_base_oid: fixture.base_oid.clone(),
        candidate_source: ProviderReviewCandidateSource::GithubPinnedCompare,
        before: fence.clone(),
        after: fence,
        complete_inventory: true,
        expected_file_count: files.len(),
        observed_file_count: files.len(),
        terminal_page_observed: true,
        files,
    }
}

fn no_newline_capture(
    base_content: &[u8],
    head_content: &[u8],
    patch: &[u8],
) -> (TempDir, ProviderReviewCapture) {
    let directory = tempfile::tempdir().expect("create fixture directory");
    let repository = Repository::init(directory.path()).expect("initialize fixture repository");
    write(directory.path(), "src/lib.rs", base_content);
    let base_oid = commit(&repository, "base");
    write(directory.path(), "src/lib.rs", head_content);
    let head_oid = commit(&repository, "head");
    let file = ProviderReviewFile {
        collector_id: "0:src/lib.rs".to_string(),
        path: "src/lib.rs".to_string(),
        previous_path: None,
        status: ProviderReviewFileStatus::Modified,
        patch: Some(patch.to_vec()),
        coverage: ProviderPatchCoverage::Complete { hunk_count: 1, line_count: 2 },
    };
    let capture = ProviderReviewCapture {
        scope: scope(base_oid.clone(), head_oid.clone()),
        candidate_base_oid: base_oid.clone(),
        candidate_source: ProviderReviewCandidateSource::GithubPinnedCompare,
        before: fence(base_oid.clone(), head_oid.clone()),
        after: fence(base_oid, head_oid),
        complete_inventory: true,
        expected_file_count: 1,
        observed_file_count: 1,
        terminal_page_observed: true,
        files: vec![file],
    };
    (directory, capture)
}

#[test]
fn reconciles_complete_raw_patch_against_candidate_tree() {
    let fixture = fixture();
    let reconciled = reconcile_review_capture(
        fixture.directory.path().to_str().expect("fixture path"),
        capture(&fixture, vec![complete_file()]),
    )
    .expect("reconcile fixture");

    assert_eq!(reconciled.inventory.scope.base_oid, fixture.base_oid);
    assert_eq!(reconciled.inventory.scope.head_oid, fixture.head_oid);
    assert_eq!(reconciled.proof.complete_patch_file_count, 1);
    assert_eq!(reconciled.inventory.files.len(), 1);
}

#[test]
fn refuses_patch_counter_and_raw_line_mismatches() {
    let fixture = fixture();
    let mut malformed = complete_file();
    malformed.coverage = ProviderPatchCoverage::Complete { hunk_count: 1, line_count: 1 };
    let counter = reconcile_review_capture(
        fixture.directory.path().to_str().expect("fixture path"),
        capture(&fixture, vec![malformed]),
    );
    assert!(matches!(counter, Err(Error::Validation { .. })));

    let mut mismatched = complete_file();
    mismatched.patch = Some(b"@@ -1 +1 @@\n-before\n+other\n".to_vec());
    let raw = reconcile_review_capture(
        fixture.directory.path().to_str().expect("fixture path"),
        capture(&fixture, vec![mismatched]),
    );
    assert!(matches!(raw, Err(Error::Validation { .. })));
}

#[test]
fn reconciles_raw_no_newline_markers() {
    let (directory, capture) = no_newline_capture(b"before", b"after", NO_NEWLINE_PATCH);

    let reconciled =
        reconcile_review_capture(directory.path().to_str().expect("fixture path"), capture)
            .expect("reconcile no-newline markers");
    assert_eq!(reconciled.proof.complete_patch_file_count, 1);
    let analysis = analyze_pull_request(
        directory.path().to_str().expect("fixture path"),
        &reconciled.inventory,
    )
    .expect("analyze no-newline markers");
    assert!(analysis.files[0].section_tree.is_some());
}

#[test]
fn reconciles_each_no_newline_transition() {
    let transitions: [(&[u8], &[u8], &[u8]); 2] = [
        (b"before", b"after\n", OLD_NO_NEWLINE_PATCH),
        (b"before\n", b"after", NEW_NO_NEWLINE_PATCH),
    ];
    for (base_content, head_content, patch) in transitions {
        let (directory, capture) = no_newline_capture(base_content, head_content, patch);
        reconcile_review_capture(directory.path().to_str().expect("fixture path"), capture)
            .expect("reconcile no-newline transition");
    }
}

#[test]
fn refuses_no_newline_marker_attached_to_the_wrong_provider_line() {
    let (directory, capture) = no_newline_capture(b"before", b"after", MISPLACED_NO_NEWLINE_PATCH);
    let result =
        reconcile_review_capture(directory.path().to_str().expect("fixture path"), capture);
    assert!(matches!(result, Err(Error::Validation { .. })));
}

#[test]
fn refuses_a_raw_no_newline_marker_mismatch() {
    let (directory, capture) =
        no_newline_capture(b"before", b"after", TRUNCATED_NO_NEWLINE_MARKER_PATCH);
    let result =
        reconcile_review_capture(directory.path().to_str().expect("fixture path"), capture);
    assert!(matches!(result, Err(Error::Validation { .. })));
}

#[test]
fn retains_unavailable_provider_coverage_without_anchors() {
    let fixture = fixture();
    let mut file = complete_file();
    file.patch = None;
    file.coverage = ProviderPatchCoverage::Unavailable {
        reason: ReviewLineUnavailableReason::ProviderTooLarge,
    };
    let reconciled = reconcile_review_capture(
        fixture.directory.path().to_str().expect("fixture path"),
        capture(&fixture, vec![file]),
    )
    .expect("reconcile unavailable fixture");

    assert_eq!(reconciled.proof.unavailable_patch_file_count, 1);
    assert!(matches!(
        reconciled.inventory.files[0].line_coverage,
        ReviewFileLineCoverage::Unavailable { .. }
    ));
}

#[test]
fn analyzes_unavailable_non_utf8_local_evidence_without_anchors() {
    let directory = tempfile::tempdir().expect("create fixture directory");
    let repository = Repository::init(directory.path()).expect("initialize fixture repository");
    write(directory.path(), "src/lib.rs", b"stable\n\xff\n");
    let base_oid = commit(&repository, "base");
    write(directory.path(), "src/lib.rs", b"stable\n\xfe\n");
    let head_oid = commit(&repository, "head");
    let capture = ProviderReviewCapture {
        scope: scope(base_oid.clone(), head_oid.clone()),
        candidate_base_oid: base_oid.clone(),
        candidate_source: ProviderReviewCandidateSource::GithubPinnedCompare,
        before: fence(base_oid.clone(), head_oid.clone()),
        after: fence(base_oid, head_oid),
        complete_inventory: true,
        expected_file_count: 1,
        observed_file_count: 1,
        terminal_page_observed: true,
        files: vec![ProviderReviewFile {
            collector_id: "0:src/lib.rs".to_string(),
            path: "src/lib.rs".to_string(),
            previous_path: None,
            status: ProviderReviewFileStatus::Modified,
            patch: None,
            coverage: ProviderPatchCoverage::Unavailable {
                reason: ReviewLineUnavailableReason::ProviderOmitted,
            },
        }],
    };
    let reconciled =
        reconcile_review_capture(directory.path().to_str().expect("fixture path"), capture)
            .expect("reconcile unavailable non-utf8 evidence");
    let analysis = analyze_pull_request(
        directory.path().to_str().expect("fixture path"),
        &reconciled.inventory,
    )
    .expect("analyze unavailable non-utf8 evidence");

    assert!(analysis.files[0].section_tree.is_none());
}

#[test]
fn reconciles_the_frozen_complete_file_limit() {
    let directory = tempfile::tempdir().expect("create fixture directory");
    let repository = Repository::init(directory.path()).expect("initialize fixture repository");
    let base_oid = commit(&repository, "base");
    let mut files = Vec::new();
    for index in 0..MAX_REVIEW_ANALYSIS_FILES {
        let path = format!("src/file-{index:04}.rs");
        write(directory.path(), &path, b"value\n");
        files.push(ProviderReviewFile {
            collector_id: format!("{index}:{path}"),
            path,
            previous_path: None,
            status: ProviderReviewFileStatus::Added,
            patch: Some(ADDED_PATCH.to_vec()),
            coverage: ProviderPatchCoverage::Complete { hunk_count: 1, line_count: 1 },
        });
    }
    let head_oid = commit(&repository, "head");
    let capture = ProviderReviewCapture {
        scope: scope(base_oid.clone(), head_oid.clone()),
        candidate_base_oid: base_oid.clone(),
        candidate_source: ProviderReviewCandidateSource::GithubPinnedCompare,
        before: fence(base_oid.clone(), head_oid.clone()),
        after: fence(base_oid.clone(), head_oid.clone()),
        complete_inventory: true,
        expected_file_count: files.len(),
        observed_file_count: files.len(),
        terminal_page_observed: true,
        files,
    };
    let reconciled =
        reconcile_review_capture(directory.path().to_str().expect("fixture path"), capture)
            .expect("reconcile complete file limit");

    assert_eq!(reconciled.inventory.files.len(), MAX_REVIEW_ANALYSIS_FILES);
    assert_eq!(reconciled.proof.complete_patch_file_count, MAX_REVIEW_ANALYSIS_FILES);
}

#[test]
fn refuses_inventory_above_the_frozen_file_limit_before_git_access() {
    let fixture = fixture();
    let files = (0..=MAX_REVIEW_ANALYSIS_FILES)
        .map(|index| ProviderReviewFile {
            collector_id: format!("{index}:src/file-{index:04}.rs"),
            path: format!("src/file-{index:04}.rs"),
            previous_path: None,
            status: ProviderReviewFileStatus::Added,
            patch: None,
            coverage: ProviderPatchCoverage::Unavailable {
                reason: ReviewLineUnavailableReason::AggregateBudget,
            },
        })
        .collect::<Vec<_>>();
    let result = reconcile_review_capture(
        fixture.directory.path().to_str().expect("fixture path"),
        capture(&fixture, files),
    );
    assert!(matches!(result, Err(Error::Validation { .. })));
}

#[test]
fn retains_capture_order_and_normalizes_gitlab_same_path_history() {
    let directory = tempfile::tempdir().expect("create fixture directory");
    let repository = Repository::init(directory.path()).expect("initialize fixture repository");
    write(directory.path(), "src/a.rs", b"a0\n");
    write(directory.path(), "src/z.rs", b"z0\n");
    let base_oid = commit(&repository, "base");
    write(directory.path(), "src/a.rs", b"a1\n");
    write(directory.path(), "src/z.rs", b"z1\n");
    let head_oid = commit(&repository, "head");
    let files = vec![
        ProviderReviewFile {
            collector_id: "0:src/z.rs".to_string(),
            path: "src/z.rs".to_string(),
            previous_path: Some("src/z.rs".to_string()),
            status: ProviderReviewFileStatus::Modified,
            patch: Some(b"@@ -1 +1 @@\n-z0\n+z1\n".to_vec()),
            coverage: ProviderPatchCoverage::Complete { hunk_count: 1, line_count: 2 },
        },
        ProviderReviewFile {
            collector_id: "1:src/a.rs".to_string(),
            path: "src/a.rs".to_string(),
            previous_path: Some("src/a.rs".to_string()),
            status: ProviderReviewFileStatus::Modified,
            patch: Some(b"@@ -1 +1 @@\n-a0\n+a1\n".to_vec()),
            coverage: ProviderPatchCoverage::Complete { hunk_count: 1, line_count: 2 },
        },
    ];
    let capture = ProviderReviewCapture {
        scope: ReviewAnalysisScope {
            provider_kind: ProviderKind::GitLab,
            provider_account_id: "account-1".to_string(),
            provider_repository_id: "repository-1".to_string(),
            pull_request_id: "pull-request-1".to_string(),
            base_oid: base_oid.clone(),
            head_oid: head_oid.clone(),
        },
        candidate_base_oid: base_oid.clone(),
        candidate_source: ProviderReviewCandidateSource::GitlabDiffRefs,
        before: fence(base_oid.clone(), head_oid.clone()),
        after: fence(base_oid, head_oid),
        complete_inventory: true,
        expected_file_count: files.len(),
        observed_file_count: files.len(),
        terminal_page_observed: true,
        files,
    };

    let reconciled =
        reconcile_review_capture(directory.path().to_str().expect("fixture path"), capture)
            .expect("reconcile ordered gitlab diff");

    assert_eq!(reconciled.inventory.files[0].id, "file-0000");
    assert_eq!(reconciled.inventory.files[0].path, "src/z.rs");
    assert_eq!(reconciled.inventory.files[1].id, "file-0001");
    assert_eq!(reconciled.inventory.files[1].path, "src/a.rs");
    assert_eq!(reconciled.inventory.files[0].previous_path, None);
}

#[test]
fn binds_scope_and_acquisition_fence_into_the_digest() {
    let fixture = fixture();
    let first = reconcile_review_capture(
        fixture.directory.path().to_str().expect("fixture path"),
        capture(&fixture, vec![complete_file()]),
    )
    .expect("reconcile first capture");
    let mut fenced = capture(&fixture, vec![complete_file()]);
    fenced.scope.provider_account_id = "account-2".to_string();
    fenced.before.target_ref = "release".to_string();
    fenced.after.target_ref = "release".to_string();
    let second =
        reconcile_review_capture(fixture.directory.path().to_str().expect("fixture path"), fenced)
            .expect("reconcile fenced capture");

    assert_ne!(first.proof.digest, second.proof.digest);
}

#[test]
fn rejects_an_aggregate_capture_over_the_byte_limit_before_git_access() {
    let fixture = fixture();
    let files = (0..MAX_REVIEW_ANALYSIS_FILES)
        .map(|index| {
            let path = format!("src/{}{:04}", "a".repeat(MAX_REVIEW_PATH_BYTES - 8), index);
            let previous_path =
                format!("old/{}{:04}", "b".repeat(MAX_REVIEW_PATH_BYTES - 8), index);
            ProviderReviewFile {
                collector_id: format!("{index}:{path}"),
                path,
                previous_path: Some(previous_path),
                status: ProviderReviewFileStatus::Renamed,
                patch: None,
                coverage: ProviderPatchCoverage::Unavailable {
                    reason: ReviewLineUnavailableReason::AggregateBudget,
                },
            }
        })
        .collect::<Vec<_>>();
    let capture = capture(&fixture, files);
    let dynamic_bytes = capture.files.iter().fold(0usize, |total, file| {
        total
            + file.collector_id.len()
            + file.path.len()
            + file.previous_path.as_ref().expect("fixture previous path").len()
    });
    assert!(dynamic_bytes > MAX_REVIEW_ANALYSIS_JSON_BYTES);
    let result = reconcile_review_capture("/not/a/repository", capture);

    assert!(matches!(result, Err(Error::Validation { .. })));
}
