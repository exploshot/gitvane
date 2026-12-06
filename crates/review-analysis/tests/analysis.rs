use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use git2::{IndexAddOption, Repository, Signature};
use review_analysis::{
    MAX_REVIEW_ANALYSIS_INVENTORY_FILES, analyze_pull_request,
    analyze_pull_request_with_rules_and_publication, project_review_density,
    validate_review_analysis,
};
use shared_errors::Error;
use shared_types::{
    ReviewAnalysisInventory, ReviewAnalysisScope, ReviewChangeKind, ReviewDensity,
    ReviewFileLineCoverage, ReviewInventoryCompleteness, ReviewInventoryFile,
    ReviewLineUnavailableReason, ReviewNoTextualChangeReason, ReviewNodeId, ReviewOrderRuleTable,
    provider::ProviderKind,
};
use tempfile::TempDir;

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

fn write_files(root: &Path, files: &[(&str, &str)]) {
    for (path, content) in files {
        let target = root.join(path);
        fs::create_dir_all(target.parent().expect("fixture file has a parent"))
            .expect("create fixture directory");
        fs::write(target, content).expect("write fixture file");
    }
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

fn rust_import_fixture(head_content: &str) -> Fixture {
    let directory = tempfile::tempdir().expect("create fixture directory");
    let repository = Repository::init(directory.path()).expect("initialize fixture repository");
    write_files(directory.path(), &[("src/lib.rs", "pub fn value() -> u8 { 1 }\n")]);
    let base_oid = commit(&repository, "base");
    write_files(directory.path(), &[("src/lib.rs", head_content)]);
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

fn empty_file_fixture() -> Fixture {
    let directory = tempfile::tempdir().expect("create fixture directory");
    let repository = Repository::init(directory.path()).expect("initialize fixture repository");
    let base_oid = commit(&repository, "base");
    write_files(directory.path(), &[("src/empty.rs", "")]);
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
                id: "file-empty".to_string(),
                path: "src/empty.rs".to_string(),
                previous_path: None,
                line_coverage: ReviewFileLineCoverage::NoTextualChanges {
                    reason: ReviewNoTextualChangeReason::Empty,
                },
            }],
        },
    }
}

fn binary_file_fixture() -> Fixture {
    let directory = tempfile::tempdir().expect("create fixture directory");
    let repository = Repository::init(directory.path()).expect("initialize fixture repository");
    let binary_path = directory.path().join("src/binary.bin");
    fs::create_dir_all(binary_path.parent().expect("binary fixture has a parent"))
        .expect("create binary fixture directory");
    fs::write(&binary_path, b"\0base").expect("write binary base");
    let base_oid = commit(&repository, "base");
    fs::write(&binary_path, b"\0head").expect("write binary head");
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
                id: "file-binary".to_string(),
                path: "src/binary.bin".to_string(),
                previous_path: None,
                line_coverage: ReviewFileLineCoverage::NoTextualChanges {
                    reason: ReviewNoTextualChangeReason::Binary,
                },
            }],
        },
    }
}

#[cfg(unix)]
fn mode_only_fixture(head_content: &str) -> Fixture {
    let directory = tempfile::tempdir().expect("create fixture directory");
    let repository = Repository::init(directory.path()).expect("initialize fixture repository");
    let script_path = directory.path().join("src/script.sh");
    write_files(directory.path(), &[("src/script.sh", "#!/bin/sh\necho stable\n")]);
    fs::set_permissions(&script_path, fs::Permissions::from_mode(0o644)).expect("set regular mode");
    let base_oid = commit(&repository, "base");
    write_files(directory.path(), &[("src/script.sh", head_content)]);
    fs::set_permissions(&script_path, fs::Permissions::from_mode(0o755))
        .expect("set executable mode");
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
                id: "file-mode".to_string(),
                path: "src/script.sh".to_string(),
                previous_path: None,
                line_coverage: ReviewFileLineCoverage::NoTextualChanges {
                    reason: ReviewNoTextualChangeReason::ModeOnly,
                },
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
    let analysis = analyze_pull_request(
        fixture.directory.path().to_str().expect("fixture path is UTF-8"),
        &fixture.inventory,
    )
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
    let analysis = analyze_pull_request(
        fixture.directory.path().to_str().expect("fixture path is UTF-8"),
        &fixture.inventory,
    )
    .expect("analyze Python triple string change");

    assert_eq!(analysis.files.len(), fixture.inventory.files.len());
    assert_eq!(analysis.files[0].change_kind, ReviewChangeKind::Runtime);
}

#[test]
fn blank_line_changes_inside_javascript_template_literals_are_runtime_changes() {
    let with_blank = "const value = `first\n\nlast`;\n";
    let without_blank = "const value = `first\nlast`;\n";
    for (base, head) in [(with_blank, without_blank), (without_blank, with_blank)] {
        let fixture = source_fixture("src/template.js", base, head);
        let analysis = analyze_pull_request(
            fixture.directory.path().to_str().expect("fixture path is UTF-8"),
            &fixture.inventory,
        )
        .expect("analyze JavaScript template literal change");

        assert!(!analysis.files.is_empty());
        assert_eq!(analysis.files.len(), fixture.inventory.files.len());
        assert_eq!(analysis.files[0].change_kind, ReviewChangeKind::Runtime);
    }
}

#[test]
fn rust_imports_beyond_the_nesting_limit_are_rejected() {
    const EXCESSIVE_IMPORT_NESTING_DEPTH: usize = 128;

    let import = format!(
        "use {}leaf{};\npub fn value() -> u8 {{ 2 }}\n",
        "{".repeat(EXCESSIVE_IMPORT_NESTING_DEPTH),
        "}".repeat(EXCESSIVE_IMPORT_NESTING_DEPTH),
    );
    let fixture = rust_import_fixture(&import);
    let result = analyze_pull_request(
        fixture.directory.path().to_str().expect("fixture path is UTF-8"),
        &fixture.inventory,
    );

    assert!(
        matches!(result, Err(Error::Validation { reason }) if reason.contains("maximum nesting depth"))
    );
}

#[test]
fn partition_precedes_detail_and_first_stack_publishes_while_others_remain_pending() {
    let fixture = fixture();
    let pending = RefCell::new(Vec::new());
    let mut published = 0;
    let rules = ReviewOrderRuleTable { maximum_stack_files: 2, ..Default::default() };
    let (analysis, _) = analyze_pull_request_with_rules_and_publication(
        fixture.directory.path().to_str().expect("fixture path is UTF-8"),
        &fixture.inventory,
        &rules,
        &shared_errors::ReviewOrderRuleSource::Global,
        &mut |_, _, _, _| Ok(()),
        &mut |partition| {
            assert!(partition.files.is_empty(), "file detail must follow the manifest");
            assert!(partition.stacks.len() > 1);
            assert_eq!(
                partition.stacks.iter().map(|stack| stack.file_ids.len()).sum::<usize>(),
                fixture.inventory.files.len(),
            );
            *pending.borrow_mut() = partition.stacks.iter().map(|stack| stack.id.clone()).collect();
            Ok("generation".to_owned())
        },
        &mut |pages| {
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
    let result = analyze_pull_request_with_rules_and_publication(
        fixture.directory.path().to_str().expect("fixture path is UTF-8"),
        &inventory,
        &ReviewOrderRuleTable::default(),
        &shared_errors::ReviewOrderRuleSource::Global,
        &mut |_, _, _, _| Ok(()),
        &mut |_| {
            began = true;
            Ok("generation".to_owned())
        },
        &mut |_| {
            published += 1;
            Ok(())
        },
    );
    assert!(
        matches!(result, Err(Error::Validation { reason }) if reason == OVERSIZED_ANCHOR_REASON)
    );
    assert!(!began);
    assert_eq!(published, 0);
}

#[test]
fn no_text_coverage_requires_matching_local_provenance() {
    let fixture = empty_file_fixture();
    let repository_path = fixture.directory.path().to_str().expect("fixture path is UTF-8");
    let analysis = analyze_pull_request(repository_path, &fixture.inventory)
        .expect("empty file is valid no-text coverage");
    assert_eq!(analysis.files.len(), 1);
    assert!(analysis.files[0].section_tree.is_none());

    let mut false_binary = fixture.inventory.clone();
    false_binary.files[0].line_coverage =
        ReviewFileLineCoverage::NoTextualChanges { reason: ReviewNoTextualChangeReason::Binary };
    assert!(analyze_pull_request(repository_path, &false_binary).is_err());

    let mut false_rename = fixture.inventory.clone();
    false_rename.files[0].line_coverage = ReviewFileLineCoverage::NoTextualChanges {
        reason: ReviewNoTextualChangeReason::RenameOnly,
    };
    assert!(analyze_pull_request(repository_path, &false_rename).is_err());

    let mut false_mode = fixture.inventory.clone();
    false_mode.files[0].line_coverage =
        ReviewFileLineCoverage::NoTextualChanges { reason: ReviewNoTextualChangeReason::ModeOnly };
    assert!(analyze_pull_request(repository_path, &false_mode).is_err());

    let binary_fixture = binary_file_fixture();
    let binary_path =
        binary_fixture.directory.path().to_str().expect("binary fixture path is UTF-8");
    let binary_analysis = analyze_pull_request(binary_path, &binary_fixture.inventory)
        .expect("binary local diff validates binary no-text coverage");
    assert_eq!(binary_analysis.files.len(), 1);
    assert!(binary_analysis.files[0].section_tree.is_none());
}

#[cfg(unix)]
#[test]
fn mode_only_coverage_requires_exact_tree_mode_evidence() {
    let valid = mode_only_fixture("#!/bin/sh\necho stable\n");
    let valid_path = valid.directory.path().to_str().expect("mode fixture path is UTF-8");
    let analysis = analyze_pull_request(valid_path, &valid.inventory)
        .expect("same blob with executable mode validates mode-only coverage");
    assert_eq!(analysis.files.len(), 1);
    assert!(analysis.files[0].section_tree.is_none());

    let content_changed = mode_only_fixture("#!/bin/sh\necho changed\n");
    let changed_path =
        content_changed.directory.path().to_str().expect("content fixture path is UTF-8");
    assert!(analyze_pull_request(changed_path, &content_changed.inventory).is_err());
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
    let result = analyze_pull_request(
        fixture.directory.path().to_str().expect("fixture path is UTF-8"),
        &false_unavailable,
    );
    assert!(matches!(
        result,
        Err(Error::Validation { reason })
            if reason == "review analysis inventory coverage contradicts the local diff"
    ));
    let analysis = analyze_pull_request(
        fixture.directory.path().to_str().expect("fixture path is UTF-8"),
        &fixture.inventory,
    )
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
        analyze_pull_request(
            fixture.directory.path().to_str().expect("fixture path is UTF-8"),
            &foreign,
        )
        .is_err()
    );

    let mut analysis = analyze_pull_request(
        fixture.directory.path().to_str().expect("fixture path is UTF-8"),
        &fixture.inventory,
    )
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
fn validation_rejects_an_outranked_file_tree_root() {
    let fixture = fixture();
    let mut analysis = analyze_pull_request(
        fixture.directory.path().to_str().expect("fixture path is UTF-8"),
        &fixture.inventory,
    )
    .expect("analyze fixture");
    let style_id = analysis
        .files
        .iter()
        .find(|file| file.path == "src/style.rs")
        .expect("formatting fixture file exists")
        .id
        .clone();
    let (stack_id, old_root) = {
        let stack = analysis
            .stacks
            .iter()
            .find(|stack| stack.file_ids.contains(&style_id))
            .expect("formatting file has a stack");
        assert!(stack.file_ids.len() >= 2);
        (stack.id.clone(), stack.file_ids[0].clone())
    };
    assert_ne!(old_root, style_id);
    let tree = analysis
        .file_tree
        .iter_mut()
        .find(|tree| tree.stack_id == stack_id)
        .expect("stack tree exists");
    for branch in &mut tree.tree.branches {
        branch.parent_id = style_id.clone();
        if branch.child_id == style_id {
            branch.child_id = old_root.clone();
        }
    }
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
fn density_projection_is_stable_and_override_reveals_a_folded_node() {
    let fixture = fixture();
    let analysis = analyze_pull_request(
        fixture.directory.path().to_str().expect("fixture path is UTF-8"),
        &fixture.inventory,
    )
    .expect("analyze fixture");
    let no_overrides = BTreeSet::new();
    let skim = project_review_density(&analysis, ReviewDensity::PointOne, &no_overrides)
        .expect("project skim density");
    let normal = project_review_density(&analysis, ReviewDensity::One, &no_overrides)
        .expect("project normal density");
    let expanded = project_review_density(&analysis, ReviewDensity::Ten, &no_overrides)
        .expect("project expanded density");
    assert!(!skim.visible_nodes.is_empty());
    assert!(normal.visible_nodes.len() > skim.visible_nodes.len());
    assert!(expanded.visible_nodes.len() > normal.visible_nodes.len());
    let snapshot = analysis
        .files
        .iter()
        .find(|file| file.change_kind == ReviewChangeKind::Snapshot)
        .expect("snapshot fixture exists");
    let node = ReviewNodeId::File { file_id: snapshot.id.clone() };
    assert!(normal.folded_nodes.contains(&node));
    let projection =
        project_review_density(&analysis, ReviewDensity::One, &BTreeSet::from([node.clone()]))
            .expect("project override");
    assert!(projection.visible_nodes.contains(&node));
    assert!(projection.expanded_nodes.contains(&node));
}

#[test]
fn density_projection_rejects_stale_override_nodes() {
    let fixture = fixture();
    let analysis = analyze_pull_request(
        fixture.directory.path().to_str().expect("fixture path is UTF-8"),
        &fixture.inventory,
    )
    .expect("analyze fixture");
    assert!(analysis.files.len() >= 11);
    let unknown_file = BTreeSet::from([ReviewNodeId::File { file_id: "file-missing".to_string() }]);
    assert!(project_review_density(&analysis, ReviewDensity::One, &unknown_file).is_err());
    let empty_fixture = empty_file_fixture();
    let empty_analysis = analyze_pull_request(
        empty_fixture.directory.path().to_str().expect("fixture path is UTF-8"),
        &empty_fixture.inventory,
    )
    .expect("analyze empty fixture");
    assert_eq!(empty_analysis.files.len(), 1);
    assert!(empty_analysis.files[0].section_tree.is_none());
    let absent_section = BTreeSet::from([ReviewNodeId::Section {
        file_id: empty_analysis.files[0].id.clone(),
        section_id: "section-0001".to_string(),
    }]);
    assert!(project_review_density(&empty_analysis, ReviewDensity::One, &absent_section).is_err());
    let unknown_section = BTreeSet::from([ReviewNodeId::Section {
        file_id: analysis.files[0].id.clone(),
        section_id: "section-missing".to_string(),
    }]);
    assert!(project_review_density(&analysis, ReviewDensity::One, &unknown_section).is_err());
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
        analyze_pull_request(
            fixture.directory.path().to_str().expect("fixture path is UTF-8"),
            &inventory,
        )
        .is_err()
    );
}

#[test]
fn large_inventory_reaches_repository_access() {
    const LARGE_FILE_COUNT: usize = 3_145;
    let fixture = fixture();
    let inventory = inventory_with_file_count(&fixture.inventory, LARGE_FILE_COUNT);
    assert_eq!(inventory.files.len(), LARGE_FILE_COUNT);
    let directory = tempfile::tempdir().expect("non-repository directory");
    let error =
        analyze_pull_request(directory.path().to_str().expect("fixture path is UTF-8"), &inventory)
            .expect_err("non-repository directory must be reported");
    assert!(shared_errors::is_repository_unavailable_code(error.code()));
}

#[test]
fn oversized_inventory_is_rejected_before_repository_access() {
    let fixture = fixture();
    let actual = MAX_REVIEW_ANALYSIS_INVENTORY_FILES + 1;
    let inventory = inventory_with_file_count(&fixture.inventory, actual);
    let directory = tempfile::tempdir().expect("non-repository directory");
    let error =
        analyze_pull_request(directory.path().to_str().expect("fixture path is UTF-8"), &inventory)
            .expect_err("oversized inventory must be rejected before repository access");

    assert!(matches!(
        error,
        Error::ReviewAnalysisInventoryLimitExceeded {
            actual: received,
            maximum: MAX_REVIEW_ANALYSIS_INVENTORY_FILES,
        } if received == actual
    ));
}
