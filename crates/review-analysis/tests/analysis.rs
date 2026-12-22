use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;

use git2::Repository;
use review_analysis::{MAX_REVIEW_ANALYSIS_INVENTORY_FILES, validate_review_analysis};
use shared_errors::Error;
use shared_types::{
    ReviewAnalysisInventory, ReviewAnalysisScope, ReviewChangeKind, ReviewFileLineCoverage,
    ReviewInventoryCompleteness, ReviewInventoryFile, ReviewLineUnavailableReason,
    ReviewNoTextualChangeReason, ReviewOrderRuleTable, provider::ProviderKind,
};
use tempfile::TempDir;
use test_support::{commit_worktree as commit, write_files};

const INITIAL_FILES: &[(&str, &str)] = &[
    ("Cargo.toml", "[package]\nname=\"fixture\"\n"),
    ("docs/readme.md", "old docs\n"),
    ("generated/api.gen.ts", "export const oldValue = 1;\n"),
    ("snap/__snapshots__/view.snap", "old snapshot\n"),
    ("src/imports.ts", "import { oldValue } from './old';\n"),
    ("src/semantic.js", "function value() { returna; }\n"),
    ("src/blank.rs", "pub fn blank() {}\n"),
    ("src/large.rs", "pub fn old_large() {}\n"),
    ("src/lib.rs", "pub fn old_runtime() {}\n"),
    ("src/style.rs", "let value=1;\n"),
    ("src/selectors.css", ".foo .bar { color: red; }\n"),
    ("stories/button.stories.ts", "export const Old = {};\n"),
    ("tests/lib_test.rs", "fn old_test() {}\n"),
    ("types/model.d.ts", "export type Model = string;\n"),
    ("config/app.yaml", "enabled: false\n"),
];

const UPDATED_FILES: &[(&str, &str)] = &[
    ("Cargo.toml", "[package]\nname=\"fixture\"\n[dependencies]\nserde=\"1\"\n"),
    ("docs/readme.md", "new docs\n"),
    ("generated/api.gen.ts", "export const generatedValue = 2;\n"),
    ("snap/__snapshots__/view.snap", "new snapshot\n"),
    ("src/imports.ts", "import { newValue } from './new';\n"),
    ("src/semantic.js", "function value() { return a; }\n"),
    ("src/blank.rs", "pub fn blank() {}\n\n"),
    ("src/large.rs", "pub fn new_large() {}\n"),
    ("src/lib.rs", "pub fn new_runtime() { println!(\"changed\"); }\n"),
    ("src/style.rs", "let value = 1;\n"),
    ("src/selectors.css", ".foo.bar { color: red; }\n"),
    ("stories/button.stories.ts", "export const New = {};\n"),
    ("tests/lib_test.rs", "fn new_test() { assert!(true); }\n"),
    ("types/model.d.ts", "export type Model = number;\n"),
    ("config/app.yaml", "enabled: true\n"),
];
const OVERSIZED_ANCHOR_REASON: &str = "anchor source blob exceeds the reconciliation read budget";

struct Fixture {
    directory: TempDir,
    inventory: ReviewAnalysisInventory,
}

fn fixture() -> Fixture {
    let directory = tempfile::tempdir().expect("create fixture directory");
    let repository = Repository::init(directory.path()).expect("initialize fixture repository");
    write_files(directory.path(), INITIAL_FILES);
    let base_oid = commit(&repository, "base");
    write_files(directory.path(), UPDATED_FILES);
    let head_oid = commit(&repository, "head");
    let files = UPDATED_FILES
        .iter()
        .enumerate()
        .map(|(index, (path, _))| ReviewInventoryFile {
            id: format!("file-{:04}", index + 1),
            path: (*path).to_string(),
            previous_path: None,
            line_coverage: ReviewFileLineCoverage::Complete,
        })
        .collect();
    Fixture {
        directory,
        inventory: ReviewAnalysisInventory {
            scope: ReviewAnalysisScope {
                provider_kind: ProviderKind::GitHub,
                provider_account_id: "account-1".to_string(),
                provider_repository_id: "repository-1".to_string(),
                pull_request_id: "pull-request-1".to_string(),
                base_oid,
                head_oid,
            },
            completeness: ReviewInventoryCompleteness::Complete,
            files,
        },
    }
}

fn single_file_fixture() -> Fixture {
    let directory = tempfile::tempdir().expect("create fixture directory");
    let repository = Repository::init(directory.path()).expect("initialize fixture repository");
    write_files(directory.path(), &[("src/lib.rs", "pub fn value() -> u8 { 1 }\n")]);
    let base_oid = commit(&repository, "base");
    write_files(directory.path(), &[("src/lib.rs", "pub fn value() -> u8 { 2 }\n")]);
    let head_oid = commit(&repository, "head");
    Fixture {
        directory,
        inventory: ReviewAnalysisInventory {
            scope: ReviewAnalysisScope {
                provider_kind: ProviderKind::GitHub,
                provider_account_id: "account-1".to_string(),
                provider_repository_id: "repository-1".to_string(),
                pull_request_id: "pull-request-1".to_string(),
                base_oid,
                head_oid,
            },
            completeness: ReviewInventoryCompleteness::Complete,
            files: vec![ReviewInventoryFile {
                id: "file-0001".to_string(),
                path: "src/lib.rs".to_string(),
                previous_path: None,
                line_coverage: ReviewFileLineCoverage::Complete,
            }],
        },
    }
}

fn source_fixture(path: &str, base_content: &str, head_content: &str) -> Fixture {
    let directory = tempfile::tempdir().expect("create fixture directory");
    let repository = Repository::init(directory.path()).expect("initialize fixture repository");
    write_files(directory.path(), &[(path, base_content)]);
    let base_oid = commit(&repository, "base");
    write_files(directory.path(), &[(path, head_content)]);
    let head_oid = commit(&repository, "head");
    Fixture {
        directory,
        inventory: ReviewAnalysisInventory {
            scope: ReviewAnalysisScope {
                provider_kind: ProviderKind::GitHub,
                provider_account_id: "account-1".to_string(),
                provider_repository_id: "repository-1".to_string(),
                pull_request_id: "pull-request-1".to_string(),
                base_oid,
                head_oid,
            },
            completeness: ReviewInventoryCompleteness::Complete,
            files: vec![ReviewInventoryFile {
                id: "file-source".to_string(),
                path: path.to_string(),
                previous_path: None,
                line_coverage: ReviewFileLineCoverage::Complete,
            }],
        },
    }
}

fn inventory_with_file_count(
    source: &ReviewAnalysisInventory,
    count: usize,
) -> ReviewAnalysisInventory {
    let files = (0..count)
        .map(|index| ReviewInventoryFile {
            id: format!("file-{index:04}"),
            path: format!("src/bounded-{index:04}.rs"),
            previous_path: None,
            line_coverage: ReviewFileLineCoverage::NoTextualChanges {
                reason: ReviewNoTextualChangeReason::ModeOnly,
            },
        })
        .collect();
    ReviewAnalysisInventory {
        scope: source.scope.clone(),
        completeness: source.completeness,
        files,
    }
}

#[test]
fn small_text_pr_builds_real_old_and_new_anchors() {
    let fixture = single_file_fixture();
    let analysis = review_analysis::analyze_pull_request_with_rules_and_hotspots(
        fixture.directory.path().to_str().expect("fixture path is UTF-8"),
        &fixture.inventory,
        review_analysis::ReviewOrderRuleInput {
            table: &shared_types::ReviewOrderRuleTable::default(),
            source: &shared_errors::ReviewOrderRuleSource::Global,
        },
        &review_analysis::ReviewHotspotInput::Available(std::collections::BTreeMap::new()),
        git_engine::exact_tree_to_tree_review_evidence(
            fixture.directory.path().to_str().expect("fixture path is UTF-8"),
            &fixture.inventory.scope.base_oid,
            &fixture.inventory.scope.head_oid,
        )
        .expect("local review evidence"),
        review_analysis::ReviewAnalysisCallbacks {
            progress: &mut |_, _, _, _| Ok(()),
            begin: &mut |_| Ok(String::new()),
            publish: &mut |_| Ok(()),
        },
    )
    .map(|(analysis, _)| analysis)
    .expect("analyze fixture");
    assert_eq!(analysis.files.len(), 1);
    assert_eq!(analysis.stacks.len(), 1);
    assert_eq!(analysis.file_tree.len(), 1);
    let sections =
        &analysis.files[0].section_tree.as_ref().expect("text fixture has sections").sections;
    assert_eq!(sections.len(), 1);
    let anchors = &sections[0].changed_line_ranges;
    assert_eq!(anchors.len(), 2);
    let sides = anchors.iter().map(|anchor| anchor.side).collect::<Vec<_>>();
    assert_eq!(sides, vec![shared_types::DiffSide::Old, shared_types::DiffSide::New]);
    assert!(anchors.iter().all(|anchor| anchor.context_hash.len() == 64));
    assert!(anchors.iter().all(|anchor| anchor.target_hash.len() == 64));
}

#[test]
fn blank_line_changes_inside_python_triple_strings_are_runtime_changes() {
    let fixture = source_fixture(
        "src/docstring.py",
        "def value():\n    text = \"\"\"first\nlast\"\"\"\n",
        "def value():\n    text = \"\"\"first\n\nlast\"\"\"\n",
    );
    let analysis = review_analysis::analyze_pull_request_with_rules_and_hotspots(
        fixture.directory.path().to_str().expect("fixture path is UTF-8"),
        &fixture.inventory,
        review_analysis::ReviewOrderRuleInput {
            table: &shared_types::ReviewOrderRuleTable::default(),
            source: &shared_errors::ReviewOrderRuleSource::Global,
        },
        &review_analysis::ReviewHotspotInput::Available(std::collections::BTreeMap::new()),
        git_engine::exact_tree_to_tree_review_evidence(
            fixture.directory.path().to_str().expect("fixture path is UTF-8"),
            &fixture.inventory.scope.base_oid,
            &fixture.inventory.scope.head_oid,
        )
        .expect("local review evidence"),
        review_analysis::ReviewAnalysisCallbacks {
            progress: &mut |_, _, _, _| Ok(()),
            begin: &mut |_| Ok(String::new()),
            publish: &mut |_| Ok(()),
        },
    )
    .map(|(analysis, _)| analysis)
    .expect("analyze Python triple string change");

    assert_eq!(analysis.files.len(), fixture.inventory.files.len());
    assert_eq!(analysis.files[0].change_kind, ReviewChangeKind::Runtime);
}

#[test]
fn partition_precedes_detail_and_first_stack_publishes_while_others_remain_pending() {
    let fixture = fixture();
    let pending = RefCell::new(Vec::new());
    let mut published = 0;
    let rules = ReviewOrderRuleTable { maximum_stack_files: 2, ..Default::default() };
    let (analysis, _) = review_analysis::analyze_pull_request_with_rules_and_hotspots(
        fixture.directory.path().to_str().expect("fixture path is UTF-8"),
        &fixture.inventory,
        review_analysis::ReviewOrderRuleInput {
            table: &rules,
            source: &shared_errors::ReviewOrderRuleSource::Global,
        },
        &review_analysis::ReviewHotspotInput::Available(std::collections::BTreeMap::new()),
        git_engine::exact_tree_to_tree_review_evidence(
            fixture.directory.path().to_str().expect("fixture path is UTF-8"),
            &fixture.inventory.scope.base_oid,
            &fixture.inventory.scope.head_oid,
        )
        .expect("local review evidence"),
        review_analysis::ReviewAnalysisCallbacks {
            progress: &mut |_, _, _, _| Ok(()),
            begin: &mut |partition| {
                assert!(partition.files.is_empty(), "file detail must follow the manifest");
                assert!(partition.stacks.len() > 1);
                assert_eq!(
                    partition.stacks.iter().map(|stack| stack.file_ids.len()).sum::<usize>(),
                    fixture.inventory.files.len(),
                );
                *pending.borrow_mut() =
                    partition.stacks.iter().map(|stack| stack.id.clone()).collect();
                Ok("generation".to_owned())
            },
            publish: &mut |pages| {
                for page in pages {
                    let mut remaining = pending.borrow_mut();
                    assert_eq!(page.stack.id, remaining.remove(0));
                    assert!(!page.files.is_empty());
                    if published == 0 {
                        assert!(
                            !remaining.is_empty(),
                            "other stacks remain pending after the first page"
                        );
                    }
                    published += 1;
                }
                Ok(())
            },
        },
    )
    .expect("publish review stacks");
    assert!(analysis.stacks.len() > 1);
    assert_eq!(published, analysis.stacks.len());
    assert!(pending.borrow().is_empty());
}

#[test]
fn oversized_anchor_revision_fails_before_publication_begins() {
    let fixture = fixture();
    let repository = Repository::open(fixture.directory.path()).expect("open fixture repository");
    let unchanged_line = "xxxxx\n";
    let unchanged_line_count = git_engine::MAX_BLOB_TEXT_BYTES / unchanged_line.len() + 1;
    let oversized_prefix = unchanged_line.repeat(unchanged_line_count);
    fs::write(
        fixture.directory.path().join("src/oversized.txt"),
        format!("{oversized_prefix}old\n"),
    )
    .expect("write oversized base blob");
    let base_oid = commit(&repository, "oversized base");
    fs::write(
        fixture.directory.path().join("src/oversized.txt"),
        format!("{oversized_prefix}new\n"),
    )
    .expect("write oversized head blob");
    let head_oid = commit(&repository, "replacement head");
    let mut inventory = fixture.inventory.clone();
    inventory.scope.base_oid = base_oid;
    inventory.scope.head_oid = head_oid;
    inventory.files = vec![ReviewInventoryFile {
        id: "oversized-file".to_string(),
        path: "src/oversized.txt".to_string(),
        previous_path: None,
        line_coverage: ReviewFileLineCoverage::Complete,
    }];
    let mut began = false;
    let mut published = 0;
    let result = review_analysis::analyze_pull_request_with_rules_and_hotspots(
        fixture.directory.path().to_str().expect("fixture path is UTF-8"),
        &inventory,
        review_analysis::ReviewOrderRuleInput {
            table: &ReviewOrderRuleTable::default(),
            source: &shared_errors::ReviewOrderRuleSource::Global,
        },
        &review_analysis::ReviewHotspotInput::Available(std::collections::BTreeMap::new()),
        git_engine::exact_tree_to_tree_review_evidence(
            fixture.directory.path().to_str().expect("fixture path is UTF-8"),
            &inventory.scope.base_oid,
            &inventory.scope.head_oid,
        )
        .expect("local review evidence"),
        review_analysis::ReviewAnalysisCallbacks {
            progress: &mut |_, _, _, _| Ok(()),
            begin: &mut |_| {
                began = true;
                Ok("generation".to_owned())
            },
            publish: &mut |_| {
                published += 1;
                Ok(())
            },
        },
    );
    assert!(
        matches!(result, Err(Error::Validation { reason }) if reason == OVERSIZED_ANCHOR_REASON)
    );
    assert!(!began);
    assert_eq!(published, 0);
}

#[test]
fn mixed_fixture_classification_and_unavailable_coverage_are_exact() {
    let fixture = fixture();
    let mut false_unavailable = fixture.inventory.clone();
    let large = false_unavailable
        .files
        .iter_mut()
        .find(|file| file.path == "src/large.rs")
        .expect("large fixture file exists");
    large.line_coverage = ReviewFileLineCoverage::Unavailable {
        reason: ReviewLineUnavailableReason::ProviderTooLarge,
    };
    let result = review_analysis::analyze_pull_request_with_rules_and_hotspots(
        fixture.directory.path().to_str().expect("fixture path is UTF-8"),
        &false_unavailable,
        review_analysis::ReviewOrderRuleInput {
            table: &shared_types::ReviewOrderRuleTable::default(),
            source: &shared_errors::ReviewOrderRuleSource::Global,
        },
        &review_analysis::ReviewHotspotInput::Available(std::collections::BTreeMap::new()),
        git_engine::exact_tree_to_tree_review_evidence(
            fixture.directory.path().to_str().expect("fixture path is UTF-8"),
            &false_unavailable.scope.base_oid,
            &false_unavailable.scope.head_oid,
        )
        .expect("local review evidence"),
        review_analysis::ReviewAnalysisCallbacks {
            progress: &mut |_, _, _, _| Ok(()),
            begin: &mut |_| Ok(String::new()),
            publish: &mut |_| Ok(()),
        },
    )
    .map(|(analysis, _)| analysis);
    assert!(matches!(
        result,
        Err(Error::Validation { reason })
            if reason == "review analysis inventory coverage contradicts the local diff"
    ));
    let analysis = review_analysis::analyze_pull_request_with_rules_and_hotspots(
        fixture.directory.path().to_str().expect("fixture path is UTF-8"),
        &fixture.inventory,
        review_analysis::ReviewOrderRuleInput {
            table: &shared_types::ReviewOrderRuleTable::default(),
            source: &shared_errors::ReviewOrderRuleSource::Global,
        },
        &review_analysis::ReviewHotspotInput::Available(std::collections::BTreeMap::new()),
        git_engine::exact_tree_to_tree_review_evidence(
            fixture.directory.path().to_str().expect("fixture path is UTF-8"),
            &fixture.inventory.scope.base_oid,
            &fixture.inventory.scope.head_oid,
        )
        .expect("local review evidence"),
        review_analysis::ReviewAnalysisCallbacks {
            progress: &mut |_, _, _, _| Ok(()),
            begin: &mut |_| Ok(String::new()),
            publish: &mut |_| Ok(()),
        },
    )
    .map(|(analysis, _)| analysis)
    .expect("analyze fixture");
    assert!(analysis.files.len() >= 11);
    assert!(analysis.confidence.is_none());
    let actual = analysis
        .files
        .iter()
        .map(|file| (file.path.as_str(), file.change_kind))
        .collect::<BTreeMap<_, _>>();
    let expected = BTreeMap::from([
        ("Cargo.toml", ReviewChangeKind::Dependency),
        ("config/app.yaml", ReviewChangeKind::Config),
        ("docs/readme.md", ReviewChangeKind::Docs),
        ("generated/api.gen.ts", ReviewChangeKind::Generated),
        ("snap/__snapshots__/view.snap", ReviewChangeKind::Snapshot),
        ("src/imports.ts", ReviewChangeKind::Imports),
        ("src/blank.rs", ReviewChangeKind::Formatting),
        ("src/semantic.js", ReviewChangeKind::Runtime),
        ("src/selectors.css", ReviewChangeKind::Runtime),
        ("src/large.rs", ReviewChangeKind::Runtime),
        ("src/lib.rs", ReviewChangeKind::Runtime),
        ("src/style.rs", ReviewChangeKind::Formatting),
        ("stories/button.stories.ts", ReviewChangeKind::Storybook),
        ("tests/lib_test.rs", ReviewChangeKind::Test),
        ("types/model.d.ts", ReviewChangeKind::Type),
    ]);
    assert_eq!(actual, expected);
    let large = analysis
        .files
        .iter()
        .find(|file| file.path == "src/large.rs")
        .expect("large fixture file exists");
    assert!(large.section_tree.is_some());
    assert_eq!(large.line_coverage, ReviewFileLineCoverage::Complete);
    let assigned = analysis.stacks.iter().flat_map(|stack| stack.file_ids.iter()).count();
    assert!(assigned >= 11);
    assert_eq!(assigned, analysis.files.len());
}

#[test]
fn validation_rejects_populated_out_of_diff_inventory_and_wrong_anchor() {
    let fixture = fixture();
    assert!(fixture.inventory.files.len() >= 11);
    let mut foreign = fixture.inventory.clone();
    foreign.files[0].path = "foreign/not-in-diff.rs".to_string();
    assert!(
        review_analysis::analyze_pull_request_with_rules_and_hotspots(
            fixture.directory.path().to_str().expect("fixture path is UTF-8"),
            &foreign,
            review_analysis::ReviewOrderRuleInput {
                table: &shared_types::ReviewOrderRuleTable::default(),
                source: &shared_errors::ReviewOrderRuleSource::Global
            },
            &review_analysis::ReviewHotspotInput::Available(std::collections::BTreeMap::new()),
            git_engine::exact_tree_to_tree_review_evidence(
                fixture.directory.path().to_str().expect("fixture path is UTF-8"),
                &foreign.scope.base_oid,
                &foreign.scope.head_oid
            )
            .expect("local review evidence"),
            review_analysis::ReviewAnalysisCallbacks {
                progress: &mut |_, _, _, _| Ok(()),
                begin: &mut |_| Ok(String::new()),
                publish: &mut |_| Ok(())
            },
        )
        .map(|(analysis, _)| analysis)
        .is_err()
    );

    let mut analysis = review_analysis::analyze_pull_request_with_rules_and_hotspots(
        fixture.directory.path().to_str().expect("fixture path is UTF-8"),
        &fixture.inventory,
        review_analysis::ReviewOrderRuleInput {
            table: &shared_types::ReviewOrderRuleTable::default(),
            source: &shared_errors::ReviewOrderRuleSource::Global,
        },
        &review_analysis::ReviewHotspotInput::Available(std::collections::BTreeMap::new()),
        git_engine::exact_tree_to_tree_review_evidence(
            fixture.directory.path().to_str().expect("fixture path is UTF-8"),
            &fixture.inventory.scope.base_oid,
            &fixture.inventory.scope.head_oid,
        )
        .expect("local review evidence"),
        review_analysis::ReviewAnalysisCallbacks {
            progress: &mut |_, _, _, _| Ok(()),
            begin: &mut |_| Ok(String::new()),
            publish: &mut |_| Ok(()),
        },
    )
    .map(|(analysis, _)| analysis)
    .expect("analyze fixture");
    let anchored = analysis
        .files
        .iter_mut()
        .find_map(|file| file.section_tree.as_mut())
        .expect("fixture has anchored file");
    assert!(!anchored.sections.is_empty());
    anchored.sections[0].changed_line_ranges[0].line_start = 999_999;
    assert!(
        validate_review_analysis(
            fixture.directory.path().to_str().expect("fixture path is UTF-8"),
            &analysis,
            &fixture.inventory,
        )
        .is_err()
    );
}

#[test]
fn truncated_inventory_is_rejected_before_analysis() {
    let fixture = fixture();
    let mut inventory = fixture.inventory;
    assert!(inventory.files.len() >= 11);
    inventory.completeness = ReviewInventoryCompleteness::Truncated {
        reason: shared_types::ReviewInventoryTruncationReason::ProviderTruncated,
    };
    assert!(
        review_analysis::analyze_pull_request_with_rules_and_hotspots(
            fixture.directory.path().to_str().expect("fixture path is UTF-8"),
            &inventory,
            review_analysis::ReviewOrderRuleInput {
                table: &shared_types::ReviewOrderRuleTable::default(),
                source: &shared_errors::ReviewOrderRuleSource::Global
            },
            &review_analysis::ReviewHotspotInput::Available(std::collections::BTreeMap::new()),
            git_engine::exact_tree_to_tree_review_evidence(
                fixture.directory.path().to_str().expect("fixture path is UTF-8"),
                &inventory.scope.base_oid,
                &inventory.scope.head_oid
            )
            .expect("local review evidence"),
            review_analysis::ReviewAnalysisCallbacks {
                progress: &mut |_, _, _, _| Ok(()),
                begin: &mut |_| Ok(String::new()),
                publish: &mut |_| Ok(())
            },
        )
        .map(|(analysis, _)| analysis)
        .is_err()
    );
}

#[test]
fn oversized_inventory_is_rejected_before_repository_access() {
    let fixture = fixture();
    let actual = MAX_REVIEW_ANALYSIS_INVENTORY_FILES + 1;
    let inventory = inventory_with_file_count(&fixture.inventory, actual);
    let directory = tempfile::tempdir().expect("non-repository directory");
    let error = review_analysis::analyze_pull_request_with_rules_and_hotspots(
        directory.path().to_str().expect("fixture path is UTF-8"),
        &inventory,
        review_analysis::ReviewOrderRuleInput {
            table: &shared_types::ReviewOrderRuleTable::default(),
            source: &shared_errors::ReviewOrderRuleSource::Global,
        },
        &review_analysis::ReviewHotspotInput::Available(std::collections::BTreeMap::new()),
        Vec::new(),
        review_analysis::ReviewAnalysisCallbacks {
            progress: &mut |_, _, _, _| Ok(()),
            begin: &mut |_| Ok(String::new()),
            publish: &mut |_| Ok(()),
        },
    )
    .map(|(analysis, _)| analysis)
    .expect_err("oversized inventory must be rejected before repository access");

    assert!(matches!(
        error,
        Error::ReviewAnalysisInventoryLimitExceeded {
            actual: received,
            maximum: MAX_REVIEW_ANALYSIS_INVENTORY_FILES,
        } if received == actual
    ));
}
