use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use git_engine::{
    ReviewDiffFileEvidence, ReviewDiffLineOrigin, ReviewDiffPatchEvidence,
    exact_tree_to_tree_review_evidence,
};
use git2::{IndexAddOption, Repository, Signature};
use review_analysis::{
    ProviderPatchCoverage, ProviderReviewCandidateSource, ProviderReviewCapture,
    ProviderReviewFence, ProviderReviewFile, ProviderReviewFileStatus, reconcile_review_capture,
};
use shared_types::{ReviewAnalysisScope, ReviewFileLineCoverage, provider::ProviderKind};
use tempfile::TempDir;

const BULK_PATH: &str = "src/bulk.rs";
const LARGE_HUNK_LINES: usize = 20_000;
const MIN_PATCH_LINES: usize = 30_000;
const MIN_PATCH_BYTES: usize = 200_000;
const MAX_RECONCILE_SCALE: Duration = Duration::from_secs(60);

const SEED_PATH: &str = "src/seed.rs";
const WIDE_FILE_COUNT: usize = 625;
const WIDE_FILE_LINES: usize = 209;
const PROVIDER_PAGE_SIZE: usize = 100;
const MIN_WIDE_FILES: usize = 600;
const MIN_WIDE_LINES: usize = 130_000;

struct Fixture {
    directory: TempDir,
    base_oid: String,
    head_oid: String,
}

impl Fixture {
    fn repo_path(&self) -> &str {
        self.directory.path().to_str().expect("fixture path is UTF-8")
    }
}

fn write_file(root: &Path, path: &str, content: &str) {
    let target = root.join(path);
    fs::create_dir_all(target.parent().expect("fixture file has a parent"))
        .expect("create fixture directory");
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

fn bulk_content(marker: &str) -> String {
    let mut content = String::new();
    for line in 1..=LARGE_HUNK_LINES {
        content.push_str(&format!("{marker} {line}\n"));
    }
    content
}

fn fixture() -> Fixture {
    let directory = tempfile::tempdir().expect("create fixture directory");
    let repository = Repository::init(directory.path()).expect("initialize fixture repository");
    write_file(directory.path(), BULK_PATH, &bulk_content("old"));
    let base_oid = commit(&repository, "base");
    write_file(directory.path(), BULK_PATH, &bulk_content("new"));
    let head_oid = commit(&repository, "head");
    Fixture { directory, base_oid, head_oid }
}

struct RenderedPatch {
    bytes: Vec<u8>,
    hunk_count: usize,
    line_count: usize,
}

fn render_patch(file: &ReviewDiffFileEvidence) -> RenderedPatch {
    let ReviewDiffPatchEvidence::Available { hunks } = &file.patch else {
        panic!("local evidence patch is unavailable");
    };
    let mut bytes = Vec::new();
    let mut line_count = 0usize;
    for hunk in hunks {
        bytes.extend_from_slice(&hunk.raw_header);
        for line in &hunk.lines {
            let origin = match line.origin {
                ReviewDiffLineOrigin::Context => b' ',
                ReviewDiffLineOrigin::Addition => b'+',
                ReviewDiffLineOrigin::Deletion => b'-',
                ReviewDiffLineOrigin::ContextNoNewline
                | ReviewDiffLineOrigin::AdditionNoNewline
                | ReviewDiffLineOrigin::DeletionNoNewline => {
                    panic!("scale fixture must not emit a no-newline marker")
                }
            };
            bytes.push(origin);
            bytes.extend_from_slice(&line.raw_content);
            line_count += 1;
        }
    }
    RenderedPatch { bytes, hunk_count: hunks.len(), line_count }
}

fn local_patch(fixture: &Fixture) -> RenderedPatch {
    let evidence = exact_tree_to_tree_review_evidence(
        fixture.repo_path(),
        &fixture.base_oid,
        &fixture.head_oid,
    )
    .expect("collect exact review evidence");
    let file = evidence.first().expect("scale fixture diff holds one file");
    assert_eq!(evidence.len(), 1);
    render_patch(file)
}

fn capture_files(fixture: &Fixture, files: Vec<ProviderReviewFile>) -> ProviderReviewCapture {
    let fence = ProviderReviewFence {
        target_repository_id: "repository-1".to_string(),
        target_ref: "main".to_string(),
        target_tip_oid: fixture.base_oid.clone(),
        head_oid: fixture.head_oid.clone(),
    };
    ProviderReviewCapture {
        scope: ReviewAnalysisScope {
            provider_kind: ProviderKind::GitHub,
            provider_account_id: "account-1".to_string(),
            provider_repository_id: "repository-1".to_string(),
            pull_request_id: "pull-request-1".to_string(),
            base_oid: fixture.base_oid.clone(),
            head_oid: fixture.head_oid.clone(),
        },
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

fn capture(fixture: &Fixture, patch: &RenderedPatch, bytes: Vec<u8>) -> ProviderReviewCapture {
    capture_files(
        fixture,
        vec![ProviderReviewFile {
            collector_id: format!("0:{BULK_PATH}"),
            path: BULK_PATH.to_string(),
            previous_path: None,
            status: ProviderReviewFileStatus::Modified,
            patch: Some(bytes),
            coverage: ProviderPatchCoverage::Complete {
                hunk_count: patch.hunk_count,
                line_count: patch.line_count,
            },
        }],
    )
}

#[test]
fn reconciles_a_single_large_hunk_without_rescanning_accumulated_lines() {
    let fixture = fixture();
    let patch = local_patch(&fixture);

    assert!(
        patch.line_count >= MIN_PATCH_LINES,
        "scale patch holds {} lines; expected at least {MIN_PATCH_LINES}",
        patch.line_count
    );
    assert!(
        patch.bytes.len() >= MIN_PATCH_BYTES,
        "scale patch holds {} bytes; expected at least {MIN_PATCH_BYTES}",
        patch.bytes.len()
    );

    let capture = capture(&fixture, &patch, patch.bytes.clone());
    let reconciled =
        reconcile_review_capture(fixture.repo_path(), capture).expect("reconcile at scale");

    assert_eq!(reconciled.proof.complete_patch_file_count, 1);
    assert_eq!(reconciled.proof.file_count, 1);
    assert_eq!(reconciled.inventory.files.len(), 1);
}

#[test]
fn large_hunk_verification_degrades_a_single_changed_byte_to_local_evidence() {
    let fixture = fixture();
    let patch = local_patch(&fixture);
    let marker = format!("+new {LARGE_HUNK_LINES}\n");
    let position = patch
        .bytes
        .windows(marker.len())
        .position(|window| window == marker.as_bytes())
        .expect("scale patch carries its final addition");
    let digit = position + marker.len() - 2;
    let mut tampered = patch.bytes.clone();
    tampered[digit] = if tampered[digit] == b'9' { b'8' } else { tampered[digit] + 1 };
    assert_ne!(tampered, patch.bytes);
    assert_eq!(tampered.len(), patch.bytes.len());
    assert!(
        patch.line_count >= MIN_PATCH_LINES,
        "scale patch holds {} lines; expected at least {MIN_PATCH_LINES}",
        patch.line_count
    );

    let reconciled =
        reconcile_review_capture(fixture.repo_path(), capture(&fixture, &patch, tampered))
            .expect("a divergent provider patch degrades to local evidence");

    assert_eq!(reconciled.proof.file_count, 1);
    assert_eq!(reconciled.proof.divergent_file_count, 1);
    assert_eq!(reconciled.proof.corroborated_file_count, 0);
    assert_eq!(reconciled.inventory.files.len(), 1);
    assert_eq!(reconciled.inventory.files[0].path, BULK_PATH);
    assert_eq!(reconciled.inventory.files[0].line_coverage, ReviewFileLineCoverage::Complete);
}

fn evidence_path(file: &ReviewDiffFileEvidence) -> String {
    let path =
        file.new_path.as_ref().or(file.old_path.as_ref()).expect("local evidence carries a path");
    String::from_utf8(path.clone()).expect("local evidence path is UTF-8")
}

fn wide_path(index: usize) -> String {
    format!("src/wide/file-{index:04}.rs")
}

fn wide_content(index: usize) -> String {
    let mut content = String::new();
    for line in 1..=WIDE_FILE_LINES {
        content.push_str(&format!("wide {index} {line}\n"));
    }
    content
}

fn wide_fixture() -> Fixture {
    let directory = tempfile::tempdir().expect("create fixture directory");
    let repository = Repository::init(directory.path()).expect("initialize fixture repository");
    write_file(directory.path(), SEED_PATH, "seed\n");
    let base_oid = commit(&repository, "base");
    for index in 0..WIDE_FILE_COUNT {
        write_file(directory.path(), &wide_path(index), &wide_content(index));
    }
    let head_oid = commit(&repository, "head");
    Fixture { directory, base_oid, head_oid }
}

#[test]
fn a_single_provider_page_over_six_hundred_files_degrades_the_unlisted_files() {
    let fixture = wide_fixture();
    let evidence = exact_tree_to_tree_review_evidence(
        fixture.repo_path(),
        &fixture.base_oid,
        &fixture.head_oid,
    )
    .expect("collect exact review evidence");

    assert!(
        evidence.len() >= MIN_WIDE_FILES,
        "wide fixture holds {} files; expected at least {MIN_WIDE_FILES}",
        evidence.len()
    );

    let mut paged = Vec::new();
    let mut total_lines = 0usize;
    for (index, file) in evidence.iter().enumerate() {
        let patch = render_patch(file);
        total_lines += patch.line_count;
        if index >= PROVIDER_PAGE_SIZE {
            continue;
        }
        let path = evidence_path(file);
        paged.push(ProviderReviewFile {
            collector_id: format!("{index}:{path}"),
            path,
            previous_path: None,
            status: ProviderReviewFileStatus::Added,
            patch: Some(patch.bytes),
            coverage: ProviderPatchCoverage::Complete {
                hunk_count: patch.hunk_count,
                line_count: patch.line_count,
            },
        });
    }

    assert_eq!(paged.len(), PROVIDER_PAGE_SIZE);
    assert!(
        total_lines >= MIN_WIDE_LINES,
        "wide fixture holds {total_lines} patch lines; expected at least {MIN_WIDE_LINES}"
    );

    let reconciled = reconcile_review_capture(fixture.repo_path(), capture_files(&fixture, paged))
        .expect("a single provider page reconciles against the whole local diff");

    assert_eq!(reconciled.proof.file_count, evidence.len());
    assert_eq!(reconciled.inventory.files.len(), evidence.len());
    assert_eq!(reconciled.proof.corroborated_file_count, PROVIDER_PAGE_SIZE);
    assert_eq!(reconciled.proof.divergent_file_count, 0);
    assert_eq!(reconciled.proof.provider_only_file_count, 0);
    assert_eq!(reconciled.proof.complete_patch_file_count, evidence.len());
    assert!(
        reconciled
            .inventory
            .files
            .iter()
            .all(|file| file.line_coverage == ReviewFileLineCoverage::Complete)
    );
}

#[test]
#[ignore = "NGG-701: opt-in scale timing measurement"]
fn measures_reconciliation_scale_budgets() {
    let large = fixture();
    let patch = local_patch(&large);
    assert!(patch.line_count >= MIN_PATCH_LINES);
    let started = Instant::now();
    reconcile_review_capture(large.repo_path(), capture(&large, &patch, patch.bytes.clone()))
        .expect("reconcile large patch");
    let elapsed = started.elapsed();
    assert!(
        elapsed < MAX_RECONCILE_SCALE,
        "reconciliation of {} patch lines took {elapsed:?}; budget is {MAX_RECONCILE_SCALE:?}",
        patch.line_count
    );

    let wide = wide_fixture();
    let evidence =
        exact_tree_to_tree_review_evidence(wide.repo_path(), &wide.base_oid, &wide.head_oid)
            .expect("collect wide review evidence");
    assert!(evidence.len() >= MIN_WIDE_FILES);
    let mut paged = Vec::new();
    for (index, file) in evidence.iter().take(PROVIDER_PAGE_SIZE).enumerate() {
        let path = evidence_path(file);
        let patch = render_patch(file);
        paged.push(ProviderReviewFile {
            collector_id: format!("{index}:{path}"),
            path,
            previous_path: None,
            status: ProviderReviewFileStatus::Added,
            patch: Some(patch.bytes),
            coverage: ProviderPatchCoverage::Complete {
                hunk_count: patch.hunk_count,
                line_count: patch.line_count,
            },
        });
    }
    assert_eq!(paged.len(), PROVIDER_PAGE_SIZE);
    let started = Instant::now();
    reconcile_review_capture(wide.repo_path(), capture_files(&wide, paged))
        .expect("reconcile wide provider page");
    let elapsed = started.elapsed();
    assert!(
        elapsed < MAX_RECONCILE_SCALE,
        "reconciliation of {} files took {elapsed:?}; budget is {MAX_RECONCILE_SCALE:?}",
        evidence.len()
    );
}

#[test]
fn an_absent_provider_listing_over_six_hundred_files_keeps_the_whole_local_diff() {
    let fixture = wide_fixture();
    let evidence = exact_tree_to_tree_review_evidence(
        fixture.repo_path(),
        &fixture.base_oid,
        &fixture.head_oid,
    )
    .expect("collect exact review evidence");

    assert!(
        evidence.len() >= MIN_WIDE_FILES,
        "wide fixture holds {} files; expected at least {MIN_WIDE_FILES}",
        evidence.len()
    );

    let reconciled =
        reconcile_review_capture(fixture.repo_path(), capture_files(&fixture, Vec::new()))
            .expect("an empty provider listing reconciles against the whole local diff");

    assert_eq!(reconciled.proof.file_count, evidence.len());
    assert_eq!(reconciled.proof.corroborated_file_count, 0);
    assert_eq!(reconciled.proof.divergent_file_count, 0);
    assert_eq!(reconciled.inventory.files.len(), evidence.len());
}
