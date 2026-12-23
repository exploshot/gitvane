use std::time::{Duration, Instant};

use shared_errors::ReviewOrderRuleSource;
use shared_types::{
    ReviewAnalysisInventory, ReviewAnalysisScope, ReviewFileLineCoverage,
    ReviewInventoryCompleteness, ReviewInventoryFile, ReviewOrderRuleTable, provider::ProviderKind,
};
use tempfile::TempDir;
use test_support::{commit_worktree as commit, write_file};

const PLAIN_FILE_COUNT: usize = 1_999;
const PLAIN_CSHARP_FILE_COUNT: usize = 100;
const PLAIN_FILE_LINES: usize = 50;
const DENSE_PATH: &str = "src/dense/hot.rs";
const DENSE_HUNK_COUNT: usize = 1_000;
const DENSE_HUNK_STRIDE: usize = 12;

const MIN_SCALE_FILES: usize = 1_500;
const SCALE_AUTHORITATIVE_DIFF_CEILING: Duration = Duration::from_secs(20);

const AUTHORITATIVE_DIFF_METRIC: &str = "review_authoritative_diff_ms";

struct Fixture {
    directory: TempDir,
    inventory: ReviewAnalysisInventory,
}

impl Fixture {
    fn repo_path(&self) -> &str {
        self.directory.path().to_str().expect("fixture path is UTF-8")
    }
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

fn plain_csharp_path(index: usize) -> String {
    format!("src/plain/file-{index:04}.cs")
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

fn scale_fixture() -> Fixture {
    let (directory, repository) = test_support::repository();
    let mut paths = Vec::with_capacity(PLAIN_FILE_COUNT + PLAIN_CSHARP_FILE_COUNT + 1);
    write_file(directory.path(), DENSE_PATH, dense_content(false));
    paths.push(DENSE_PATH.to_string());
    for index in 0..PLAIN_FILE_COUNT {
        let path = plain_path(index);
        write_file(directory.path(), &path, plain_content(index, false));
        paths.push(path);
    }
    for index in 0..PLAIN_CSHARP_FILE_COUNT {
        let path = plain_csharp_path(index);
        write_file(directory.path(), &path, plain_content(index, false));
        paths.push(path);
    }
    let base_oid = commit(&repository, "base");
    write_file(directory.path(), DENSE_PATH, dense_content(true));
    for index in 0..PLAIN_FILE_COUNT {
        write_file(directory.path(), &plain_path(index), plain_content(index, true));
    }
    for index in 0..PLAIN_CSHARP_FILE_COUNT {
        write_file(directory.path(), &plain_csharp_path(index), plain_content(index, true));
    }
    let head_oid = commit(&repository, "head");
    let inventory = review_inventory(review_scope(base_oid, head_oid), &paths);
    Fixture { directory, inventory }
}

#[test]
fn records_authoritative_diff_for_bounded_review_inventory() {
    let fixture = scale_fixture();
    let population = fixture.inventory.files.len();
    assert!(population >= MIN_SCALE_FILES);
    let csharp_files =
        fixture.inventory.files.iter().filter(|file| file.path.ends_with(".cs")).count();
    assert_eq!(csharp_files, PLAIN_CSHARP_FILE_COUNT);
    let local_diff_started = Instant::now();
    let evidence = git_engine::exact_tree_to_tree_review_evidence(
        fixture.repo_path(),
        &fixture.inventory.scope.base_oid,
        &fixture.inventory.scope.head_oid,
    )
    .expect("local review evidence");
    let local_diff_duration = local_diff_started.elapsed();
    let (analysis, mut durations) = review_analysis::analyze_pull_request_with_rules_and_hotspots(
        fixture.repo_path(),
        &fixture.inventory,
        review_analysis::ReviewOrderRuleInput {
            table: &ReviewOrderRuleTable::default(),
            source: &ReviewOrderRuleSource::Global,
        },
        &review_analysis::ReviewHotspotInput::Available(std::collections::BTreeMap::new()),
        evidence,
        review_analysis::ReviewAnalysisCallbacks {
            progress: &mut |_, _, _, _| Ok(()),
            begin: &mut |_| Ok(String::new()),
            publish: &mut |_| Ok(()),
        },
    )
    .expect("analyze bounded review inventory");
    durations.authoritative_diff += local_diff_duration;
    eprintln!(
        "{AUTHORITATIVE_DIFF_METRIC}={} files={population}",
        durations.authoritative_diff.as_millis()
    );
    assert_eq!(analysis.files.len(), population);
    assert!(!analysis.files.iter().any(|file| file.explanation.contains("plain word scan")));
    assert!(
        durations.authoritative_diff <= SCALE_AUTHORITATIVE_DIFF_CEILING,
        "authoritative diff took {:?} for {population} files; ceiling is {:?}",
        durations.authoritative_diff,
        SCALE_AUTHORITATIVE_DIFF_CEILING
    );
}
