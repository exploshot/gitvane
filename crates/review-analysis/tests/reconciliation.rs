use std::fs;
use std::path::Path;

use git2::{IndexAddOption, Repository, Signature};
use review_analysis::{
    ProviderPatchCoverage, ProviderReviewCandidateSource, ProviderReviewCapture,
    ProviderReviewFence, ProviderReviewFile, ProviderReviewFileStatus, ReviewInventorySource,
    analyze_pull_request, reconcile_review_capture,
};
use shared_errors::Error;
use shared_types::{
    MAX_REVIEW_ANALYSIS_JSON_BYTES, MAX_REVIEW_PATH_BYTES, ReviewAnalysisScope,
    ReviewFileLineCoverage, ReviewLineUnavailableReason, provider::ProviderKind,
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
const PROVIDER_PATCH_LINE_LIMIT: usize = 16_384;
const PROVIDER_PATCH_HUNK_LIMIT: usize = 1_024;
const PROVIDER_FILE_COUNT_LIMIT: usize = 50_000;
const PROVIDER_FILE_COUNT_OVER_LIMIT: usize = 50_001;
const PROVIDER_FILE_COUNT_FOR_ALLOCATION_LIMIT: usize = 49_000;
const MIN_PROVIDER_FILE_POPULATION: usize = 10_000;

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

fn dual_fixture() -> Fixture {
    let directory = tempfile::tempdir().expect("create fixture directory");
    let repository = Repository::init(directory.path()).expect("initialize fixture repository");
    write(directory.path(), "src/a.rs", b"a0\n");
    write(directory.path(), "src/z.rs", b"z0\n");
    let base_oid = commit(&repository, "base");
    write(directory.path(), "src/a.rs", b"a1\n");
    write(directory.path(), "src/z.rs", b"z1\n");
    let head_oid = commit(&repository, "head");
    Fixture { directory, base_oid, head_oid }
}

fn dual_file(index: usize, path: &str, old: &str, new: &str) -> ProviderReviewFile {
    ProviderReviewFile {
        collector_id: format!("{index}:{path}"),
        path: path.to_string(),
        previous_path: None,
        status: ProviderReviewFileStatus::Modified,
        patch: Some(format!("@@ -1 +1 @@\n-{old}\n+{new}\n").into_bytes()),
        coverage: ProviderPatchCoverage::Complete { hunk_count: 1, line_count: 2 },
    }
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

fn short_provider_files(count: usize) -> Vec<ProviderReviewFile> {
    (0..count)
        .map(|index| ProviderReviewFile {
            collector_id: format!("c{index}"),
            path: format!("f{index}"),
            previous_path: None,
            status: ProviderReviewFileStatus::Modified,
            patch: None,
            coverage: ProviderPatchCoverage::Unavailable {
                reason: ReviewLineUnavailableReason::AggregateBudget,
            },
        })
        .collect()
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
        prefer_local: false,
        files,
    }
}

#[test]
fn rejects_provider_patch_with_more_than_the_parsed_line_limit() {
    let directory = tempfile::tempdir().expect("create fixture directory");
    let repository = Repository::init(directory.path()).expect("initialize fixture repository");
    write(directory.path(), "src/lib.rs", BASE_CONTENT.as_bytes());
    let base_oid = commit(&repository, "base");
    let mut head_content = String::new();
    let mut patch = format!("@@ -1 +1,{} @@\n-before\n", PROVIDER_PATCH_LINE_LIMIT);
    for index in 0..PROVIDER_PATCH_LINE_LIMIT {
        let line = format!("after-{index}\n");
        head_content.push_str(&line);
        patch.push('+');
        patch.push_str(&line);
    }
    write(directory.path(), "src/lib.rs", head_content.as_bytes());
    let head_oid = commit(&repository, "head");
    let parsed_line_count = PROVIDER_PATCH_LINE_LIMIT + 1;
    assert!(parsed_line_count > PROVIDER_PATCH_LINE_LIMIT);
    assert!(patch.len() < MAX_REVIEW_ANALYSIS_JSON_BYTES);

    let fixture = Fixture { directory, base_oid, head_oid };
    let mut file = complete_file();
    file.patch = Some(patch.into_bytes());
    file.coverage =
        ProviderPatchCoverage::Complete { hunk_count: 1, line_count: parsed_line_count };
    let reconciled = reconcile_review_capture(
        fixture.directory.path().to_str().expect("fixture path"),
        capture(&fixture, vec![file]),
    )
    .expect("oversized patch falls back to local evidence");

    assert!(!reconciled.inventory.files.is_empty());
    assert_eq!(reconciled.proof.divergent_file_count, 1);
    assert_eq!(reconciled.proof.inventory_source, ReviewInventorySource::Local);
}

#[test]
fn rejects_provider_patch_with_more_than_the_parsed_hunk_limit() {
    let fixture = fixture();
    let hunk_header = b"@@ -0,0 +0,0 @@\n";
    let mut oversized_patch = Vec::new();
    for _ in 0..=PROVIDER_PATCH_HUNK_LIMIT {
        oversized_patch.extend_from_slice(hunk_header);
    }
    let mut ordinary_mismatch = Vec::new();
    for _ in 0..2 {
        ordinary_mismatch.extend_from_slice(hunk_header);
    }
    assert!(oversized_patch.len() < MAX_REVIEW_ANALYSIS_JSON_BYTES);

    let mut oversized_file = complete_file();
    oversized_file.patch = Some(oversized_patch);
    oversized_file.coverage = ProviderPatchCoverage::Complete {
        hunk_count: PROVIDER_PATCH_HUNK_LIMIT + 1,
        line_count: 0,
    };
    let oversized = reconcile_review_capture(
        fixture.directory.path().to_str().expect("fixture path"),
        capture(&fixture, vec![oversized_file]),
    )
    .expect("oversized patch falls back to local evidence");

    let mut mismatch_file = complete_file();
    mismatch_file.patch = Some(ordinary_mismatch);
    mismatch_file.coverage = ProviderPatchCoverage::Complete { hunk_count: 2, line_count: 0 };
    let mismatch = reconcile_review_capture(
        fixture.directory.path().to_str().expect("fixture path"),
        capture(&fixture, vec![mismatch_file]),
    )
    .expect("ordinary hunk mismatch falls back to local evidence");

    assert!(!oversized.inventory.files.is_empty());
    assert!(!mismatch.inventory.files.is_empty());
    assert_ne!(oversized.proof.digest, mismatch.proof.digest);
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
        prefer_local: false,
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
    assert_eq!(reconciled.proof.corroborated_file_count, 1);
    assert_eq!(reconciled.proof.inventory_source, ReviewInventorySource::Provider);
    assert_eq!(reconciled.inventory.files.len(), 1);
}

#[test]
fn degrades_patch_counter_and_raw_line_mismatches_to_local_evidence() {
    let fixture = fixture();
    let mut malformed = complete_file();
    malformed.coverage = ProviderPatchCoverage::Complete { hunk_count: 1, line_count: 1 };
    let counter = reconcile_review_capture(
        fixture.directory.path().to_str().expect("fixture path"),
        capture(&fixture, vec![malformed]),
    )
    .expect("reconcile a divergent provider counter");

    let mut mismatched = complete_file();
    mismatched.patch = Some(b"@@ -1 +1 @@\n-before\n+other\n".to_vec());
    let raw = reconcile_review_capture(
        fixture.directory.path().to_str().expect("fixture path"),
        capture(&fixture, vec![mismatched]),
    )
    .expect("reconcile a divergent provider patch");

    for reconciled in [&counter, &raw] {
        assert_eq!(reconciled.inventory.files.len(), 1);
        assert_eq!(reconciled.proof.divergent_file_count, 1);
        assert_eq!(reconciled.proof.corroborated_file_count, 0);
        assert_eq!(reconciled.proof.complete_patch_file_count, 1);
        assert_eq!(reconciled.inventory.files[0].line_coverage, ReviewFileLineCoverage::Complete);
    }
    let analysis = analyze_pull_request(
        fixture.directory.path().to_str().expect("fixture path"),
        &raw.inventory,
    )
    .expect("analyze divergent provider evidence");
    assert!(analysis.files[0].section_tree.is_some());
}

#[test]
fn records_provider_patch_rejection_reason_in_the_reconciliation_proof() {
    let fixture = fixture();
    let mut first_failure = complete_file();
    first_failure.patch = Some(b"invalid patch\n".to_vec());
    let first = reconcile_review_capture(
        fixture.directory.path().to_str().expect("fixture path"),
        capture(&fixture, vec![first_failure]),
    )
    .expect("reconcile rejected provider patch");

    let mut second_failure = complete_file();
    second_failure.patch = Some(b"@@ -1 +1 @@\n-before\n+other\n".to_vec());
    let second = reconcile_review_capture(
        fixture.directory.path().to_str().expect("fixture path"),
        capture(&fixture, vec![second_failure]),
    )
    .expect("reconcile mismatched provider patch");

    assert_ne!(first.proof.digest, second.proof.digest);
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
        let reconciled =
            reconcile_review_capture(directory.path().to_str().expect("fixture path"), capture)
                .expect("reconcile no-newline transition");
        assert_eq!(reconciled.proof.complete_patch_file_count, 1);
        assert_eq!(reconciled.proof.corroborated_file_count, 1);
        assert_eq!(reconciled.proof.divergent_file_count, 0);
    }
}

#[test]
fn degrades_a_no_newline_marker_on_the_wrong_provider_line() {
    let (directory, capture) = no_newline_capture(b"before", b"after", MISPLACED_NO_NEWLINE_PATCH);
    let reconciled =
        reconcile_review_capture(directory.path().to_str().expect("fixture path"), capture)
            .expect("reconcile a misplaced no-newline marker");

    assert_eq!(reconciled.inventory.files.len(), 1);
    assert_eq!(reconciled.proof.divergent_file_count, 1);
    assert_eq!(reconciled.inventory.files[0].line_coverage, ReviewFileLineCoverage::Complete);
}

#[test]
fn degrades_a_raw_no_newline_marker_mismatch() {
    let (directory, capture) =
        no_newline_capture(b"before", b"after", TRUNCATED_NO_NEWLINE_MARKER_PATCH);
    let reconciled =
        reconcile_review_capture(directory.path().to_str().expect("fixture path"), capture)
            .expect("reconcile a truncated no-newline marker");

    assert_eq!(reconciled.inventory.files.len(), 1);
    assert_eq!(reconciled.proof.divergent_file_count, 1);
    assert_eq!(reconciled.inventory.files[0].line_coverage, ReviewFileLineCoverage::Complete);
}

#[test]
fn degrades_provider_omitted_coverage_to_local_line_evidence() {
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
    .expect("reconcile provider-omitted coverage");

    assert_eq!(reconciled.inventory.files.len(), 1);
    assert_eq!(reconciled.proof.unavailable_patch_file_count, 0);
    assert_eq!(reconciled.proof.corroborated_file_count, 0);
    assert_eq!(reconciled.proof.divergent_file_count, 0);
    assert_eq!(reconciled.inventory.files[0].line_coverage, ReviewFileLineCoverage::Complete);
    let analysis = analyze_pull_request(
        fixture.directory.path().to_str().expect("fixture path"),
        &reconciled.inventory,
    )
    .expect("analyze provider-omitted coverage");
    assert!(analysis.files[0].section_tree.is_some());
}

#[test]
fn rejects_unavailable_inventory_coverage_when_local_lines_are_complete() {
    let fixture = fixture();
    let mut reconciled = reconcile_review_capture(
        fixture.directory.path().to_str().expect("fixture path"),
        capture(&fixture, vec![complete_file()]),
    )
    .expect("reconcile complete local evidence");
    reconciled.inventory.files[0].line_coverage = ReviewFileLineCoverage::Unavailable {
        reason: ReviewLineUnavailableReason::ProviderOmitted,
    };

    assert!(matches!(
        analyze_pull_request(
            fixture.directory.path().to_str().expect("fixture path"),
            &reconciled.inventory
        ),
        Err(Error::Validation { .. })
    ));
}

#[test]
fn degrades_a_truncated_provider_page_to_local_line_evidence() {
    let fixture = dual_fixture();
    let reconciled = reconcile_review_capture(
        fixture.directory.path().to_str().expect("fixture path"),
        capture(&fixture, vec![dual_file(0, "src/z.rs", "z0", "z1")]),
    )
    .expect("reconcile a truncated provider page");

    assert_eq!(reconciled.inventory.files.len(), 2);
    assert_eq!(reconciled.proof.file_count, 2);
    assert_eq!(reconciled.proof.corroborated_file_count, 1);
    assert_eq!(reconciled.proof.divergent_file_count, 0);
    assert_eq!(reconciled.proof.provider_only_file_count, 0);
    assert_eq!(reconciled.proof.inventory_source, ReviewInventorySource::Local);
    assert_eq!(reconciled.proof.discrepancy.local_only_file_count, 1);
    assert_eq!(reconciled.proof.complete_patch_file_count, 2);
    let analysis = analyze_pull_request(
        fixture.directory.path().to_str().expect("fixture path"),
        &reconciled.inventory,
    )
    .expect("analyze a truncated provider page");
    assert_eq!(analysis.files.len(), 2);
    assert!(analysis.files.iter().all(|file| file.section_tree.is_some()));
}

#[test]
fn counts_provider_files_absent_from_the_local_diff() {
    let fixture = dual_fixture();
    let phantom = dual_file(2, "src/phantom.rs", "p0", "p1");
    let reconciled = reconcile_review_capture(
        fixture.directory.path().to_str().expect("fixture path"),
        capture(
            &fixture,
            vec![
                dual_file(0, "src/a.rs", "a0", "a1"),
                dual_file(1, "src/z.rs", "z0", "z1"),
                phantom,
            ],
        ),
    )
    .expect("reconcile a provider-only file");

    assert_eq!(reconciled.inventory.files.len(), 2);
    assert_eq!(reconciled.proof.corroborated_file_count, 2);
    assert_eq!(reconciled.proof.provider_only_file_count, 1);
    assert_eq!(reconciled.proof.inventory_source, ReviewInventorySource::Local);
    assert_eq!(reconciled.proof.discrepancy.provider_only_file_count, 1);
    assert!(reconciled.inventory.files.iter().all(|file| file.path != "src/phantom.rs"));
}

#[test]
fn records_incomplete_provider_inventory_even_when_observations_match() {
    let fixture = fixture();
    let mut incomplete = capture(&fixture, vec![complete_file()]);
    incomplete.complete_inventory = false;
    incomplete.terminal_page_observed = false;
    incomplete.expected_file_count = 3;
    let reconciled = reconcile_review_capture(
        fixture.directory.path().to_str().expect("fixture path"),
        incomplete,
    )
    .expect("reconcile incomplete provider capture");

    assert!(!reconciled.inventory.files.is_empty());
    assert_eq!(reconciled.inventory.files.len(), 1);
    assert_eq!(reconciled.proof.inventory_source, ReviewInventorySource::Local);
    assert!(!reconciled.proof.discrepancy.provider_complete_inventory);
    assert!(!reconciled.proof.discrepancy.provider_terminal_page_observed);
    assert_eq!(reconciled.proof.discrepancy.provider_expected_file_count, 3);
    assert_eq!(reconciled.proof.discrepancy.provider_observed_file_count, 1);
}

#[test]
fn rejects_duplicate_provider_collector_identity() {
    let fixture = dual_fixture();
    let mut repeated = dual_file(1, "src/z.rs", "z0", "z1");
    repeated.collector_id = "0:src/a.rs".to_string();
    let result = reconcile_review_capture(
        fixture.directory.path().to_str().expect("fixture path"),
        capture(&fixture, vec![dual_file(0, "src/a.rs", "a0", "a1"), repeated]),
    );

    assert!(matches!(result, Err(Error::Validation { .. })));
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
        prefer_local: false,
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
fn reconciles_a_complete_large_inventory() {
    const LARGE_FILE_COUNT: usize = 3_145;
    let directory = tempfile::tempdir().expect("create fixture directory");
    let repository = Repository::init(directory.path()).expect("initialize fixture repository");
    let base_oid = commit(&repository, "base");
    let mut files = Vec::new();
    for index in 0..LARGE_FILE_COUNT {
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
        prefer_local: false,
        files,
    };
    let reconciled =
        reconcile_review_capture(directory.path().to_str().expect("fixture path"), capture)
            .expect("reconcile complete large inventory");

    assert!(reconciled.inventory.files.len() > 3_000);
    assert_eq!(reconciled.inventory.files.len(), LARGE_FILE_COUNT);
    assert_eq!(reconciled.proof.complete_patch_file_count, LARGE_FILE_COUNT);
    assert_eq!(reconciled.proof.corroborated_file_count, LARGE_FILE_COUNT);
    assert_eq!(reconciled.proof.inventory_source, ReviewInventorySource::Provider);
}

#[test]
fn orders_the_inventory_by_local_path_and_normalizes_gitlab_same_path_history() {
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
        prefer_local: false,
        files,
    };

    let reconciled =
        reconcile_review_capture(directory.path().to_str().expect("fixture path"), capture)
            .expect("reconcile ordered gitlab diff");

    assert_eq!(reconciled.inventory.files.len(), 2);
    assert_eq!(reconciled.inventory.files[0].id, "file-0000");
    assert_eq!(reconciled.inventory.files[0].path, "src/a.rs");
    assert_eq!(reconciled.inventory.files[1].id, "file-0001");
    assert_eq!(reconciled.inventory.files[1].path, "src/z.rs");
    assert_eq!(reconciled.inventory.files[0].previous_path, None);
    assert_eq!(reconciled.proof.corroborated_file_count, 2);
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
    let mut files = (0..(MAX_REVIEW_ANALYSIS_JSON_BYTES / (2 * MAX_REVIEW_PATH_BYTES) + 1))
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
    files[0].collector_id.clear();
    let capture = capture(&fixture, files);
    let dynamic_bytes = capture.files.iter().fold(0usize, |total, file| {
        total
            + file.collector_id.len()
            + file.path.len()
            + file.previous_path.as_ref().expect("fixture previous path").len()
    });
    assert!(dynamic_bytes > MAX_REVIEW_ANALYSIS_JSON_BYTES);
    let result = reconcile_review_capture("/not/a/repository", capture);

    assert!(matches!(
        result,
        Err(Error::Validation { reason })
            if reason == "provider review capture bytes exceed the capture limit"
    ));
}

#[test]
fn rejects_provider_file_count_over_the_inventory_limit_before_git_access() {
    let fixture = fixture();
    let files = short_provider_files(PROVIDER_FILE_COUNT_OVER_LIMIT);
    assert!(files.len() >= MIN_PROVIDER_FILE_POPULATION);
    let capture = capture(&fixture, files);
    assert!(capture.files.len() > PROVIDER_FILE_COUNT_LIMIT);

    let result = reconcile_review_capture("/not/a/repository", capture);

    assert!(matches!(
        result,
        Err(Error::Validation { reason })
            if reason == "provider review capture file count exceeds the limit"
    ));
}

#[test]
fn charges_provider_file_index_allocations_against_the_capture_budget() {
    let fixture = fixture();
    let files = short_provider_files(PROVIDER_FILE_COUNT_FOR_ALLOCATION_LIMIT);
    assert!(files.len() >= MIN_PROVIDER_FILE_POPULATION);
    let capture = capture(&fixture, files);
    let string_bytes = capture
        .files
        .iter()
        .fold(0usize, |total, file| total + file.collector_id.len() + file.path.len());
    assert!(string_bytes < MAX_REVIEW_ANALYSIS_JSON_BYTES);

    let result = reconcile_review_capture("/not/a/repository", capture);

    assert!(matches!(
        result,
        Err(Error::Validation { reason })
            if reason == "provider review capture bytes exceed the capture limit"
    ));
}
