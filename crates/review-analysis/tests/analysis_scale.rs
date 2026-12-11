use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use git_engine::{
    ReviewDiffFileEvidence, ReviewDiffLineOrigin, ReviewDiffPatchEvidence,
    exact_tree_to_tree_review_evidence,
};
use git2::{IndexAddOption, Repository, Signature};
use review_analysis::{analyze_pull_request, analyze_pull_request_with_rules_and_phase_durations};
use shared_errors::ReviewOrderRuleSource;
use shared_types::{
    DiffSide, ReviewAnalysisInventory, ReviewAnalysisScope, ReviewChangeKind,
    ReviewFileLineCoverage, ReviewInventoryCompleteness, ReviewInventoryFile, ReviewOrderRuleTable,
    ReviewPriority, provider::ProviderKind,
};
use tempfile::TempDir;

const PLAIN_FILE_COUNT: usize = 1_999;
const PLAIN_FILE_LINES: usize = 50;
const DENSE_PATH: &str = "src/dense/hot.rs";
const DENSE_HUNK_COUNT: usize = 1_000;
const DENSE_HUNK_STRIDE: usize = 12;

const MIN_SCALE_FILES: usize = 1_500;
const MIN_SCALE_HUNKS: usize = 2_400;
const MIN_SCALE_BASE_LINES: usize = 100_000;
const MIN_DENSE_HUNKS: usize = 800;
const MIN_PHASE_BUDGET_FILES: usize = 600;
const MIN_PHASE_BUDGET_CHANGED_LINES: usize = 120_000;
const MIN_PHASE_COUNT: usize = 2;
const BOUNDED_DIFF_FILE_COUNT: usize = 128;
const MIN_BOUNDED_DIFF_FILES: usize = 64;
const BOUNDED_AUTHORITATIVE_DIFF_CEILING: Duration = Duration::from_millis(1_500);
const SCALE_AUTHORITATIVE_DIFF_CEILING: Duration = Duration::from_secs(20);

const RELEASE_CEILING_SETUP_MS: u64 = 60;
const RELEASE_CEILING_AUTHORITATIVE_DIFF_MS: u64 = 250;
const RELEASE_CEILING_FILE_BUILD_MS: u64 = 450;
const RELEASE_CEILING_RELATION_GRAPH_MS: u64 = 220;
const RELEASE_CEILING_STACK_GROUPING_MS: u64 = 40;
const RELEASE_CEILING_NODE_ORDERING_MS: u64 = 60;
const RELEASE_CEILING_VALIDATION_MS: u64 = 100;
const DEBUG_UNOPTIMIZED_SHARED_RUNNER_CEILING_MULTIPLIER: u64 = 20;
const AUTHORITATIVE_DIFF_METRIC: &str = "review_authoritative_diff_ms";

const SMALL_DOCS_PATH: &str = "docs/guide.md";
const SMALL_IMPORTS_PATH: &str = "src/imports.rs";
const SMALL_RUNTIME_PATH: &str = "src/runtime.rs";

struct Fixture {
    directory: TempDir,
    inventory: ReviewAnalysisInventory,
    base_line_count: usize,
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

fn review_scope(base_oid: String, head_oid: String) -> ReviewAnalysisScope {
    ReviewAnalysisScope {
        provider_kind: ProviderKind::GitHub,
        provider_account_id: "account-1".to_string(),
        provider_repository_id: "repository-1".to_string(),
        pull_request_id: "pull-request-1".to_string(),
        base_oid,
        head_oid,
    }
}

fn review_inventory(scope: ReviewAnalysisScope, paths: &[String]) -> ReviewAnalysisInventory {
    let mut sorted = paths.to_vec();
    sorted.sort();
    let files = sorted
        .into_iter()
        .enumerate()
        .map(|(index, path)| ReviewInventoryFile {
            id: format!("file-{:04}", index + 1),
            path,
            previous_path: None,
            line_coverage: ReviewFileLineCoverage::Complete,
        })
        .collect();
    ReviewAnalysisInventory { scope, completeness: ReviewInventoryCompleteness::Complete, files }
}

fn plain_path(index: usize) -> String {
    format!("src/plain/file-{index:04}.rs")
}

fn plain_content(index: usize, changed: bool) -> String {
    let marker = if changed { "new" } else { "old" };
    let mut content = String::new();
    for line in 1..=PLAIN_FILE_LINES {
        content.push_str(&format!("let value_{line}_{index} = \"{marker}\";\n"));
    }
    content
}

fn dense_content(changed: bool) -> String {
    let mut content = String::new();
    for line in 1..=(DENSE_HUNK_COUNT * DENSE_HUNK_STRIDE) {
        if (line - 1) % DENSE_HUNK_STRIDE == 0 {
            let marker = if changed { "new" } else { "old" };
            content.push_str(&format!("let marker_{line} = \"{marker}\";\n"));
        } else {
            content.push_str(&format!("let shared_{line} = {line};\n"));
        }
    }
    content
}

fn count_lines(content: &str) -> usize {
    content.bytes().filter(|byte| *byte == b'\n').count()
}

fn count_changed_lines(evidence: &[ReviewDiffFileEvidence]) -> usize {
    evidence
        .iter()
        .map(|file| match &file.patch {
            ReviewDiffPatchEvidence::Available { hunks } => hunks
                .iter()
                .flat_map(|hunk| hunk.lines.iter())
                .filter(|line| {
                    matches!(
                        line.origin,
                        ReviewDiffLineOrigin::Addition
                            | ReviewDiffLineOrigin::AdditionNoNewline
                            | ReviewDiffLineOrigin::Deletion
                            | ReviewDiffLineOrigin::DeletionNoNewline
                    )
                })
                .count(),
            ReviewDiffPatchEvidence::Unavailable { .. } => 0,
        })
        .sum()
}

fn debug_ceiling(release_ms: u64) -> Duration {
    Duration::from_millis(release_ms * DEBUG_UNOPTIMIZED_SHARED_RUNNER_CEILING_MULTIPLIER)
}

fn scale_fixture() -> Fixture {
    let directory = tempfile::tempdir().expect("create fixture directory");
    let repository = Repository::init(directory.path()).expect("initialize fixture repository");
    let mut paths = Vec::with_capacity(PLAIN_FILE_COUNT + 1);
    let mut base_line_count = 0usize;
    let dense_base = dense_content(false);
    base_line_count += count_lines(&dense_base);
    write_file(directory.path(), DENSE_PATH, &dense_base);
    paths.push(DENSE_PATH.to_string());
    for index in 0..PLAIN_FILE_COUNT {
        let path = plain_path(index);
        let content = plain_content(index, false);
        base_line_count += count_lines(&content);
        write_file(directory.path(), &path, &content);
        paths.push(path);
    }
    let base_oid = commit(&repository, "base");
    write_file(directory.path(), DENSE_PATH, &dense_content(true));
    for index in 0..PLAIN_FILE_COUNT {
        write_file(directory.path(), &plain_path(index), &plain_content(index, true));
    }
    let head_oid = commit(&repository, "head");
    let inventory = review_inventory(review_scope(base_oid, head_oid), &paths);
    Fixture { directory, inventory, base_line_count }
}

fn small_fixture() -> Fixture {
    let directory = tempfile::tempdir().expect("create fixture directory");
    let repository = Repository::init(directory.path()).expect("initialize fixture repository");
    let base = [
        (SMALL_DOCS_PATH, "old guide\n"),
        (SMALL_IMPORTS_PATH, "use alpha::one;\n"),
        (SMALL_RUNTIME_PATH, "let total = 1;\n"),
    ];
    let head = [
        (SMALL_DOCS_PATH, "new guide\n"),
        (SMALL_IMPORTS_PATH, "use alpha::two;\n"),
        (SMALL_RUNTIME_PATH, "let total = 2;\n"),
    ];
    let mut base_line_count = 0usize;
    for (path, content) in base {
        base_line_count += count_lines(content);
        write_file(directory.path(), path, content);
    }
    let base_oid = commit(&repository, "base");
    for (path, content) in head {
        write_file(directory.path(), path, content);
    }
    let head_oid = commit(&repository, "head");
    let paths = head.iter().map(|(path, _)| (*path).to_string()).collect::<Vec<_>>();
    let inventory = review_inventory(review_scope(base_oid, head_oid), &paths);
    Fixture { directory, inventory, base_line_count }
}

fn bounded_diff_fixture() -> Fixture {
    let directory = tempfile::tempdir().expect("create fixture directory");
    let repository = Repository::init(directory.path()).expect("initialize fixture repository");
    let paths = (0..BOUNDED_DIFF_FILE_COUNT).map(plain_path).collect::<Vec<_>>();
    let mut base_line_count = 0;
    for (index, path) in paths.iter().enumerate() {
        let content = plain_content(index, false);
        base_line_count += count_lines(&content);
        write_file(directory.path(), path, &content);
    }
    let base_oid = commit(&repository, "base");
    for (index, path) in paths.iter().enumerate() {
        write_file(directory.path(), path, &plain_content(index, true));
    }
    let head_oid = commit(&repository, "head");
    let inventory = review_inventory(review_scope(base_oid, head_oid), &paths);
    Fixture { directory, inventory, base_line_count }
}

#[test]
fn analyzes_two_thousand_files_without_rereading_a_revision_per_hunk() {
    let fixture = scale_fixture();
    let repo_path = fixture.repo_path();
    let review_scope = &fixture.inventory.scope;
    let evidence = exact_tree_to_tree_review_evidence(
        repo_path,
        &review_scope.base_oid,
        &review_scope.head_oid,
    )
    .expect("collect exact review evidence");
    let hunk_total = evidence
        .iter()
        .map(|file| match &file.patch {
            ReviewDiffPatchEvidence::Available { hunks } => hunks.len(),
            ReviewDiffPatchEvidence::Unavailable { .. } => 0,
        })
        .sum::<usize>();
    let changed_line_total = count_changed_lines(&evidence);

    assert!(
        fixture.base_line_count >= MIN_SCALE_BASE_LINES,
        "scale fixture base tree holds {} lines; expected at least {MIN_SCALE_BASE_LINES}",
        fixture.base_line_count
    );
    assert!(
        evidence.len() >= MIN_SCALE_FILES,
        "scale fixture diff holds {} files; expected at least {MIN_SCALE_FILES}",
        evidence.len()
    );
    assert!(
        hunk_total >= MIN_SCALE_HUNKS,
        "scale fixture diff holds {hunk_total} hunks; expected at least {MIN_SCALE_HUNKS}"
    );
    assert!(
        evidence.len() >= MIN_PHASE_BUDGET_FILES,
        "phase budget fixture holds {} files; expected at least {MIN_PHASE_BUDGET_FILES}",
        evidence.len()
    );
    assert!(
        changed_line_total >= MIN_PHASE_BUDGET_CHANGED_LINES,
        "phase budget fixture holds {changed_line_total} changed lines; expected at least \
         {MIN_PHASE_BUDGET_CHANGED_LINES}"
    );

    let analysis = analyze_pull_request(repo_path, &fixture.inventory).expect("analyze at scale");

    let dense_sections = analysis
        .files
        .iter()
        .find(|file| file.path == DENSE_PATH)
        .and_then(|file| file.section_tree.as_ref())
        .map(|tree| tree.sections.len())
        .expect("dense file carries a section tree");
    let section_total = analysis
        .files
        .iter()
        .filter_map(|file| file.section_tree.as_ref())
        .map(|tree| tree.sections.len())
        .sum::<usize>();

    assert!(
        dense_sections >= MIN_DENSE_HUNKS,
        "dense file carries {dense_sections} sections; expected at least {MIN_DENSE_HUNKS}"
    );
    assert_eq!(analysis.files.len(), evidence.len());
    assert_eq!(section_total, hunk_total);
}

#[test]
#[ignore = "NGG-701: opt-in scale timing measurement"]
fn measures_analysis_scale_phase_budgets() {
    let fixture = scale_fixture();
    let started = Instant::now();
    let (_, durations) = analyze_pull_request_with_rules_and_phase_durations(
        fixture.repo_path(),
        &fixture.inventory,
        &ReviewOrderRuleTable::default(),
        &ReviewOrderRuleSource::Global,
    )
    .expect("analyze at scale");
    let elapsed = started.elapsed();

    let phase_ceilings = [
        ("setup", durations.setup, RELEASE_CEILING_SETUP_MS),
        ("authoritative-diff", durations.authoritative_diff, RELEASE_CEILING_AUTHORITATIVE_DIFF_MS),
        ("file-build", durations.file_build, RELEASE_CEILING_FILE_BUILD_MS),
        ("relation-graph", durations.relation_graph, RELEASE_CEILING_RELATION_GRAPH_MS),
        ("stack-grouping", durations.stack_grouping, RELEASE_CEILING_STACK_GROUPING_MS),
        ("node-ordering", durations.node_ordering, RELEASE_CEILING_NODE_ORDERING_MS),
        ("validation", durations.validation, RELEASE_CEILING_VALIDATION_MS),
    ];
    let phase_population = phase_ceilings.iter().count();
    assert!(phase_population >= MIN_PHASE_COUNT);
    for (phase_name, measured, release_ceiling_ms) in phase_ceilings {
        let ceiling = debug_ceiling(release_ceiling_ms);
        assert!(
            measured < ceiling,
            "phase {phase_name} took {measured:?}; debug-build ceiling is {ceiling:?} \
             ({release_ceiling_ms} ms release target x{DEBUG_UNOPTIMIZED_SHARED_RUNNER_CEILING_MULTIPLIER})"
        );
    }

    let release_total_ms = RELEASE_CEILING_SETUP_MS
        + RELEASE_CEILING_AUTHORITATIVE_DIFF_MS
        + RELEASE_CEILING_FILE_BUILD_MS
        + RELEASE_CEILING_RELATION_GRAPH_MS
        + RELEASE_CEILING_STACK_GROUPING_MS
        + RELEASE_CEILING_NODE_ORDERING_MS
        + RELEASE_CEILING_VALIDATION_MS;
    let total_ceiling = debug_ceiling(release_total_ms);
    let total_measured = durations.setup
        + durations.authoritative_diff
        + durations.file_build
        + durations.relation_graph
        + durations.stack_grouping
        + durations.node_ordering
        + durations.validation;
    assert!(
        total_measured < total_ceiling,
        "phase total took {total_measured:?}; debug-build ceiling is {total_ceiling:?} \
         ({release_total_ms} ms release target x{DEBUG_UNOPTIMIZED_SHARED_RUNNER_CEILING_MULTIPLIER}); wall-clock elapsed \
         was {elapsed:?}"
    );
    assert!(
        elapsed < total_ceiling,
        "wall-clock elapsed for the whole entry point was {elapsed:?}; debug-build ceiling \
         derived from the named phases is {total_ceiling:?} ({release_total_ms} ms release \
         target x{DEBUG_UNOPTIMIZED_SHARED_RUNNER_CEILING_MULTIPLIER}); phase total measured \
         was {total_measured:?}"
    );
}

#[test]
fn records_authoritative_diff_for_bounded_review_inventory() {
    let fixture = scale_fixture();
    let population = fixture.inventory.files.len();
    assert!(population >= MIN_SCALE_FILES);
    let (_, durations) = analyze_pull_request_with_rules_and_phase_durations(
        fixture.repo_path(),
        &fixture.inventory,
        &ReviewOrderRuleTable::default(),
        &ReviewOrderRuleSource::Global,
    )
    .expect("analyze bounded review inventory");
    eprintln!(
        "{AUTHORITATIVE_DIFF_METRIC}={} files={population}",
        durations.authoritative_diff.as_millis()
    );
    assert!(
        durations.authoritative_diff <= SCALE_AUTHORITATIVE_DIFF_CEILING,
        "authoritative diff took {:?} for {population} files; ceiling is {:?}",
        durations.authoritative_diff,
        SCALE_AUTHORITATIVE_DIFF_CEILING
    );
}

#[test]
fn bounded_authoritative_diff_stays_within_recorded_ceiling() {
    let fixture = bounded_diff_fixture();
    let population = fixture.inventory.files.len();
    assert!(population >= MIN_BOUNDED_DIFF_FILES);
    let (_, durations) = analyze_pull_request_with_rules_and_phase_durations(
        fixture.repo_path(),
        &fixture.inventory,
        &ReviewOrderRuleTable::default(),
        &ReviewOrderRuleSource::Global,
    )
    .expect("analyze bounded review inventory");
    eprintln!(
        "{AUTHORITATIVE_DIFF_METRIC}={} files={population}",
        durations.authoritative_diff.as_millis()
    );
    assert!(
        durations.authoritative_diff <= BOUNDED_AUTHORITATIVE_DIFF_CEILING,
        "authoritative diff took {:?} for {population} files; ceiling is {:?}",
        durations.authoritative_diff,
        BOUNDED_AUTHORITATIVE_DIFF_CEILING
    );
}

#[test]
fn small_fixture_analysis_is_byte_stable_and_classification_is_unchanged() {
    let fixture = small_fixture();
    let repo_path = fixture.repo_path();
    let analysis = analyze_pull_request(repo_path, &fixture.inventory).expect("analyze fixture");
    let repeated = analyze_pull_request(repo_path, &fixture.inventory).expect("reanalyze fixture");

    assert_eq!(fixture.base_line_count, 3);
    assert_eq!(
        analysis.to_validated_json(&fixture.inventory).expect("serialize analysis"),
        repeated.to_validated_json(&fixture.inventory).expect("serialize repeated analysis")
    );

    let observed = analysis
        .files
        .iter()
        .map(|file| (file.path.as_str(), file.change_kind, file.review_priority))
        .collect::<Vec<_>>();
    assert_eq!(
        observed,
        vec![
            (SMALL_DOCS_PATH, ReviewChangeKind::Docs, ReviewPriority::Skim),
            (SMALL_IMPORTS_PATH, ReviewChangeKind::Imports, ReviewPriority::Skim),
            (SMALL_RUNTIME_PATH, ReviewChangeKind::Runtime, ReviewPriority::Secondary),
        ]
    );

    for file in &analysis.files {
        let sections =
            &file.section_tree.as_ref().expect("complete coverage carries a section tree").sections;
        assert_eq!(sections.len(), 1);
        let anchors = sections
            .first()
            .map(|section| &section.changed_line_ranges)
            .expect("section carries anchors");
        let ranges = anchors
            .iter()
            .map(|anchor| {
                (anchor.file_path.as_str(), anchor.side, anchor.line_start, anchor.line_end)
            })
            .collect::<Vec<_>>();
        assert_eq!(
            ranges,
            vec![
                (file.path.as_str(), DiffSide::Old, 1, 1),
                (file.path.as_str(), DiffSide::New, 1, 1),
            ]
        );
    }

    assert_eq!(analysis.stacks.len(), 2);
}
