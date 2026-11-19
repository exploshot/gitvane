use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use git_engine::{ReviewDiffFileEvidence, exact_tree_to_tree_review_evidence};
use git2::{IndexAddOption, Repository, Signature};
use review_analysis::{
    ReviewAnalysisCallbacks, ReviewHotspotInput, ReviewOrderRuleInput, analyze_pull_request,
    analyze_pull_request_with_rules, analyze_pull_request_with_rules_and_hotspots,
    analyze_pull_request_with_rules_and_phase_durations, validate_review_analysis,
    validate_review_analysis_with_rules,
};
use shared_errors::{Error, ReviewOrderRuleSource, ReviewOrderRulesRejection};
use shared_types::{
    REVIEW_ORDER_RULE_TABLE_VERSION, REVIEW_SIGNAL_COUNT, REVIEW_SIGNALS, ReviewAnalysis,
    ReviewAnalysisInventory, ReviewAnalysisScope, ReviewChangeKind, ReviewDerivationRule,
    ReviewFile, ReviewFileLineCoverage, ReviewInventoryCompleteness, ReviewInventoryFile,
    ReviewNodeId, ReviewOrderReason, ReviewOrderRuleOverride, ReviewOrderRuleTable,
    ReviewOrderRules, ReviewRelationEvidence, ReviewRelationKind, ReviewRole, ReviewSignalValue,
    ReviewStack, ReviewStackCohesion, UNRELATED_STACK_ID, UNRELATED_STACK_TITLE,
    provider::ProviderKind,
};
use tempfile::TempDir;

const DOCS_PATH: &str = "docs/notes.md";
const CALLER_ONE_PATH: &str = "src/caller_one.rs";
const CALLER_TWO_PATH: &str = "src/caller_two.rs";
const ENGINE_PATH: &str = "src/engine.rs";
const TEST_PATH: &str = "tests/engine.rs";
const LOCAL_ENGINE_PATH: &str = "crates/a/src/engine.rs";
const LOCAL_ENGINE_TEST_PATH: &str = "crates/a/tests/engine.rs";
const OTHER_ENGINE_PATH: &str = "crates/b/src/engine.rs";
const REPEATED_CONTEXT_PATH: &str = "src/repeated.rs";
const INSERTED_HUNK_SOURCE: &str = "fn inserted() {\n    let value = 2;\n}\n";
const PATH_AFFINITY_FILE_COUNT: usize = 3;
const PATH_AFFINITY_RELATION_COUNT: usize = 1;
const SAME_STEM_CASE_COUNT: usize = 32;
const SAME_STEM_MAX_DIRECTORY_LOOKUPS_PER_TEST: usize = 2;
const LOCAL_SHARED_DIRECTORY: &str = "crates/a";
const SIBLING_ALPHA_PATH: &str = "src/alpha.rs";
const SIBLING_BETA_PATH: &str = "src/beta.rs";

const FIXTURE_FILE_COUNT: usize = 5;
const EXPECTED_RELATION_COUNT: usize = 7;
const EXPECTED_FILE_RELATION_COUNT: usize = 5;
const EXPECTED_SECTION_RELATION_COUNT: usize = 2;
const EXPECTED_STACK_COUNT: usize = 2;
const EXPECTED_RELATED_FILE_COUNT: usize = 4;
const EXPECTED_SECTION_COUNT: usize = 6;
const ENGINE_SECTION_COUNT: usize = 2;
const ENGINE_PADDING_LINES: usize = 16;
const SHARED_SYMBOL: &str = "compute_total";
const SHARED_SYMBOL_DEPENDENTS: u32 = 2;
const ENGINE_OUTGOING_RELATIONS: usize = 5;
const SPECIFIC_SECTION_TITLES: usize = 3;
const NESTED_MODULE_REVIEW_FILE_COUNT: usize = 2;

const REPOSITORY_ID: &str = "repository-1";
const OTHER_REPOSITORY_ID: &str = "repository-2";
const SPLIT_STACK_MAXIMUM: u32 = 2;
const SPLIT_STACK_COUNT: usize = 3;
const SINGLE_FANOUT: u32 = 1;
const REJECTED_FANOUT: u32 = 0;
const UNMATCHED_SOURCE_GLOB: &str = "nothing/*.in";
const UNMATCHED_DERIVED_GLOB: &str = "nothing/*.out";
const DIGEST_MISMATCH: &str = "review analysis rule digest does not match the effective rules";
const REMOVED_DEFINITION_PATH: &str = "src/removed.rs";
const NEW_CALLER_PATH: &str = "src/new_caller.rs";
const NEW_DEFINITION_PATH: &str = "src/active.rs";
const REMOVED_CALL_PATH: &str = "src/old_caller.rs";
const REMOVED_SYMBOL: &str = "ghost";
const SURVIVING_SYMBOL: &str = "live";
const EXPECTED_CURRENT_SYMBOL_RELATIONS: usize = 2;
const SIDE_EFFECT_MODULE_PATH: &str = "src/polyfill.ts";
const SIDE_EFFECT_IMPORTER_PATH: &str = "src/importer.ts";
const ESCAPED_STRING_CALLER_PATH: &str = "src/escaped_caller.ts";
const ESCAPED_STRING_DEFINITION_PATH: &str = "src/phantom_dependency.rs";
const ESCAPED_STRING_SYMBOL: &str = "phantom_dependency";
const TEMPLATE_CALLER_PATH: &str = "src/template_caller.ts";
const TEMPLATE_DEFINITION_PATH: &str = "src/template_dependency.rs";
const TEMPLATE_TEXT_DEFINITION_PATH: &str = "src/template_text.rs";
const TEMPLATE_SYMBOL: &str = "template_dependency";
const TEMPLATE_TEXT_SYMBOL: &str = "template_decoy";
const NESTED_TEMPLATE_CALLER_PATH: &str = "src/nested_template.ts";
const NESTED_TEMPLATE_TEXT_PATH: &str = "src/bar.rs";
const NESTED_TEMPLATE_EXPRESSION_PATH: &str = "src/qux.rs";
const NESTED_TEMPLATE_TEXT_SYMBOL: &str = "bar";
const NESTED_TEMPLATE_EXPRESSION_SYMBOL: &str = "qux";
const OVERSIZED_RELATED_COMPONENT_FILES: usize = 41;
const OVERSIZED_RELATED_COMPONENT_MAXIMUM: u32 = 40;
const EXPECTED_RELATED_STACK_FLOOR: usize = 1;
const DERIVATION_SOURCE_GLOB: &str = "src/[c]aller_one.rs";
const DERIVATION_DERIVED_GLOB: &str = "src/[c]aller_two.rs";
const EXPECTED_DERIVATION_RELATION_COUNT: usize = 1;
const SCRIPT_IMPORT_FIXTURE_FILE_COUNT: usize = 3;
const MISSING_EXPLICIT_IMPORT_FIXTURE_FILE_COUNT: usize = 2;
const OVER_LIMIT_IMPORT_FIXTURE_FILE_COUNT: usize = 2;
const CONFIG_CONSUMER_FIXTURE_FILE_COUNT: usize = 2;
const MAX_SCRIPT_IMPORT_SEGMENTS: usize = 16;
const OVER_LIMIT_SCRIPT_IMPORT_SEGMENTS: usize = MAX_SCRIPT_IMPORT_SEGMENTS + 1;
const CONFIG_CONSUMER_SECTION_COUNT: usize = 1;
const RESTRICTED_VISIBILITY_RELATION_COUNT: usize = 1;
const MULTILINE_RUST_IMPORT_RELATION_COUNT: usize = 1;
const JAVASCRIPT_SPECIFIER_TYPESCRIPT_RELATION_COUNT: usize = 1;
const OVERLONG_IDENTIFIER_PREFIX_BYTES: usize = 128;
const DOTTED_TEST_SUBJECT_FILE_COUNT: usize = 3;
const DOTTED_TEST_SUBJECT_RELATION_COUNT: usize = 1;
const PYTHON_EXTENSION_FILE_COUNT: usize = 3;
const PYTHON_EXTENSION_SYMBOL_RELATION_COUNT: usize = 2;

struct Fixture {
    directory: TempDir,
    inventory: ReviewAnalysisInventory,
}

fn engine_source(first: &str, last: &str) -> String {
    let mut lines = vec![first.to_string()];
    for index in 0..ENGINE_PADDING_LINES {
        lines.push(format!("    let padding_{index:02} = {index};"));
    }
    lines.push(last.to_string());
    lines.push(String::new());
    lines.join("\n")
}

fn sources(head: bool) -> Vec<(&'static str, String)> {
    let docs = match head {
        true => "New release note.\n",
        false => "Old release note.\n",
    };
    let caller_one = match head {
        true => "use crate::engine::compute_total;\npub fn run_one() -> u32 { compute_total(1) }\n",
        false => "pub fn run_one() -> u32 { 0 }\n",
    };
    let caller_two = match head {
        true => "use crate::engine::compute_total;\npub fn run_two() -> u32 { compute_total(2) }\n",
        false => "pub fn run_two() -> u32 { 0 }\n",
    };
    let engine = match head {
        true => engine_source(
            "pub fn describe_total() -> u32 { 1 }",
            "pub fn compute_total(count: u32) -> u32 { count }",
        ),
        false => engine_source(
            "pub fn describe_total() -> u32 { 0 }",
            "pub fn legacy_total(count: u32) -> u32 { count }",
        ),
    };
    let engine_test = match head {
        true => "fn total_is_stable() { assert_eq!(1, 1); }\n",
        false => "fn total_was_stable() { assert_eq!(0, 0); }\n",
    };
    vec![
        (DOCS_PATH, docs.to_string()),
        (CALLER_ONE_PATH, caller_one.to_string()),
        (CALLER_TWO_PATH, caller_two.to_string()),
        (ENGINE_PATH, engine),
        (TEST_PATH, engine_test.to_string()),
    ]
}

fn write_files(root: &Path, files: &[(&'static str, String)]) {
    for (path, content) in files {
        let target = root.join(path);
        fs::create_dir_all(target.parent().expect("fixture file has a parent"))
            .expect("create fixture directory");
        fs::write(target, content).expect("write fixture file");
    }
}

fn write_owned_files(root: &Path, files: &[(String, String)]) {
    for (path, content) in files {
        let target = root.join(path);
        fs::create_dir_all(target.parent().expect("fixture file has a parent"))
            .expect("create fixture directory");
        fs::write(target, content).expect("write fixture file");
    }
}

fn dynamic_fixture(base: &[(String, String)], head: &[(String, String)]) -> Fixture {
    let directory = tempfile::tempdir().expect("create fixture directory");
    let repository = Repository::init(directory.path()).expect("initialize fixture repository");
    write_owned_files(directory.path(), base);
    let base_oid = commit(&repository, "base");
    write_owned_files(directory.path(), head);
    let head_oid = commit(&repository, "head");
    let files = head
        .iter()
        .enumerate()
        .map(|(index, (path, _))| ReviewInventoryFile {
            id: format!("file-{:04}", index + 1),
            path: path.clone(),
            previous_path: None,
            line_coverage: ReviewFileLineCoverage::Complete,
        })
        .collect::<Vec<_>>();
    Fixture {
        directory,
        inventory: ReviewAnalysisInventory {
            scope: ReviewAnalysisScope {
                provider_kind: ProviderKind::GitHub,
                provider_account_id: "account-1".to_string(),
                provider_repository_id: REPOSITORY_ID.to_string(),
                pull_request_id: "pull-request-1".to_string(),
                base_oid,
                head_oid,
            },
            completeness: ReviewInventoryCompleteness::Complete,
            files,
        },
    }
}

fn escaped_string_fixture() -> Fixture {
    dynamic_fixture(
        &[
            (
                ESCAPED_STRING_CALLER_PATH.to_string(),
                "const message = \"plain text\";\n".to_string(),
            ),
            (
                ESCAPED_STRING_DEFINITION_PATH.to_string(),
                format!("pub fn {ESCAPED_STRING_SYMBOL}() {{ let value = 0; }}\n"),
            ),
        ],
        &[
            (
                ESCAPED_STRING_CALLER_PATH.to_string(),
                format!(r#"const message = "escaped \" {ESCAPED_STRING_SYMBOL}";"#),
            ),
            (
                ESCAPED_STRING_DEFINITION_PATH.to_string(),
                format!("pub fn {ESCAPED_STRING_SYMBOL}() {{ let value = 1; }}\n"),
            ),
        ],
    )
}

fn oversized_related_fixture() -> Fixture {
    let mut base = Vec::with_capacity(OVERSIZED_RELATED_COMPONENT_FILES);
    let mut head = Vec::with_capacity(OVERSIZED_RELATED_COMPONENT_FILES);
    for index in 0..OVERSIZED_RELATED_COMPONENT_FILES {
        let path = format!("src/related_{index:02}.rs");
        let (old, new) = match index {
            0 => (
                "pub fn shared_anchor() { let value = 0; }\n".to_string(),
                "pub fn shared_anchor() { let value = 1; }\n".to_string(),
            ),
            _ => (
                format!("pub fn caller_{index}() {{}}\n"),
                format!("pub fn caller_{index}() {{ shared_anchor(); }}\n"),
            ),
        };
        base.push((path.clone(), old));
        head.push((path, new));
    }
    dynamic_fixture(&base, &head)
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
    write_files(directory.path(), &sources(false));
    let base_oid = commit(&repository, "base");
    write_files(directory.path(), &sources(true));
    let head_oid = commit(&repository, "head");
    let files = sources(true)
        .iter()
        .enumerate()
        .map(|(index, (path, _))| ReviewInventoryFile {
            id: format!("file-{:04}", index + 1),
            path: (*path).to_string(),
            previous_path: None,
            line_coverage: ReviewFileLineCoverage::Complete,
        })
        .collect::<Vec<_>>();
    assert_eq!(files.len(), FIXTURE_FILE_COUNT);
    Fixture {
        directory,
        inventory: ReviewAnalysisInventory {
            scope: ReviewAnalysisScope {
                provider_kind: ProviderKind::GitHub,
                provider_account_id: "account-1".to_string(),
                provider_repository_id: REPOSITORY_ID.to_string(),
                pull_request_id: "pull-request-1".to_string(),
                base_oid,
                head_oid,
            },
            completeness: ReviewInventoryCompleteness::Complete,
            files,
        },
    }
}

fn deleted_symbol_fixture() -> Fixture {
    let directory = tempfile::tempdir().expect("create fixture directory");
    let repository = Repository::init(directory.path()).expect("initialize fixture repository");
    let base = [
        (REMOVED_DEFINITION_PATH, "pub fn ghost() {}\n"),
        (NEW_CALLER_PATH, "pub fn run() {}\n"),
        (NEW_DEFINITION_PATH, "pub fn former() {}\n"),
        (REMOVED_CALL_PATH, "pub fn old_caller() { live(); }\n"),
    ];
    let head = [
        (REMOVED_DEFINITION_PATH, "pub fn replacement() {}\n"),
        (NEW_CALLER_PATH, "pub fn run() { ghost(); live(); }\n"),
        (NEW_DEFINITION_PATH, "pub fn live() {}\n"),
        (REMOVED_CALL_PATH, "pub fn old_caller() {}\n"),
    ];
    write_files(directory.path(), &base.map(|(path, content)| (path, content.to_string())));
    let base_oid = commit(&repository, "base");
    write_files(directory.path(), &head.map(|(path, content)| (path, content.to_string())));
    let head_oid = commit(&repository, "head");
    let files = head
        .iter()
        .enumerate()
        .map(|(index, (path, _))| ReviewInventoryFile {
            id: format!("file-{:04}", index + 1),
            path: (*path).to_string(),
            previous_path: None,
            line_coverage: ReviewFileLineCoverage::Complete,
        })
        .collect::<Vec<_>>();
    assert_eq!(files.len(), head.len());
    Fixture {
        directory,
        inventory: ReviewAnalysisInventory {
            scope: ReviewAnalysisScope {
                provider_kind: ProviderKind::GitHub,
                provider_account_id: "account-1".to_string(),
                provider_repository_id: REPOSITORY_ID.to_string(),
                pull_request_id: "pull-request-1".to_string(),
                base_oid,
                head_oid,
            },
            completeness: ReviewInventoryCompleteness::Complete,
            files,
        },
    }
}

fn local_evidence(fixture: &Fixture) -> Vec<ReviewDiffFileEvidence> {
    exact_tree_to_tree_review_evidence(
        &repository_path(fixture),
        &fixture.inventory.scope.base_oid,
        &fixture.inventory.scope.head_oid,
    )
    .expect("local review evidence")
}

fn repository_path(fixture: &Fixture) -> String {
    fixture.directory.path().to_string_lossy().into_owned()
}

fn analyze(fixture: &Fixture) -> ReviewAnalysis {
    analyze_pull_request(&repository_path(fixture), &fixture.inventory)
        .expect("analyze fixture pull request")
}

fn path_affinity_fixture() -> Fixture {
    let directory = tempfile::tempdir().expect("create fixture directory");
    let repository = Repository::init(directory.path()).expect("initialize fixture repository");
    let base = [
        (LOCAL_ENGINE_PATH, "pub fn local_engine() -> u32 { 0 }\n".to_string()),
        (LOCAL_ENGINE_TEST_PATH, "fn engine_test() { assert_eq!(0, 0); }\n".to_string()),
        (OTHER_ENGINE_PATH, "pub fn other_engine() -> u32 { 0 }\n".to_string()),
    ];
    let head = [
        (LOCAL_ENGINE_PATH, "pub fn local_engine() -> u32 { 1 }\n".to_string()),
        (LOCAL_ENGINE_TEST_PATH, "fn engine_test() { assert_eq!(1, 1); }\n".to_string()),
        (OTHER_ENGINE_PATH, "pub fn other_engine() -> u32 { 1 }\n".to_string()),
    ];
    write_files(directory.path(), &base);
    let base_oid = commit(&repository, "base");
    write_files(directory.path(), &head);
    let head_oid = commit(&repository, "head");
    let files = head
        .iter()
        .enumerate()
        .map(|(index, (path, _))| ReviewInventoryFile {
            id: format!("file-{:04}", index + 1),
            path: (*path).to_string(),
            previous_path: None,
            line_coverage: ReviewFileLineCoverage::Complete,
        })
        .collect::<Vec<_>>();
    assert_eq!(files.len(), PATH_AFFINITY_FILE_COUNT);
    Fixture {
        directory,
        inventory: ReviewAnalysisInventory {
            scope: ReviewAnalysisScope {
                provider_kind: ProviderKind::GitHub,
                provider_account_id: "account-1".to_string(),
                provider_repository_id: REPOSITORY_ID.to_string(),
                pull_request_id: "pull-request-1".to_string(),
                base_oid,
                head_oid,
            },
            completeness: ReviewInventoryCompleteness::Complete,
            files,
        },
    }
}

fn repeated_context_fixture() -> Fixture {
    let directory = tempfile::tempdir().expect("create fixture directory");
    let repository = Repository::init(directory.path()).expect("initialize fixture repository");
    let path = REPEATED_CONTEXT_PATH;
    let padding = "    let padding = 0;\n".repeat(16);
    let base_source = format!(
        "fn repeated() {{\n{padding}    let value = 0;\n{padding}    let value = 0;\n{padding}}}\n"
    );
    let head_source = format!(
        "fn repeated() {{\n{padding}    let value = 1;\n{padding}    let value = 1;\n{padding}}}\n"
    );
    write_files(directory.path(), &[(path, base_source)]);
    let base_oid = commit(&repository, "base");
    write_files(directory.path(), &[(path, head_source)]);
    let head_oid = commit(&repository, "head");
    Fixture {
        directory,
        inventory: ReviewAnalysisInventory {
            scope: ReviewAnalysisScope {
                provider_kind: ProviderKind::GitHub,
                provider_account_id: "account-1".to_string(),
                provider_repository_id: REPOSITORY_ID.to_string(),
                pull_request_id: "pull-request-1".to_string(),
                base_oid,
                head_oid,
            },
            completeness: ReviewInventoryCompleteness::Complete,
            files: vec![ReviewInventoryFile {
                id: "repeated-file".to_string(),
                path: path.to_string(),
                previous_path: None,
                line_coverage: ReviewFileLineCoverage::Complete,
            }],
        },
    }
}

fn repeated_stem_fixture() -> Fixture {
    let directory = tempfile::tempdir().expect("create fixture directory");
    let repository = Repository::init(directory.path()).expect("initialize fixture repository");
    let mut base = Vec::with_capacity(SAME_STEM_CASE_COUNT * 2);
    let mut head = Vec::with_capacity(SAME_STEM_CASE_COUNT * 2);
    for index in 0..SAME_STEM_CASE_COUNT {
        let subject_path = format!("packages/p{index:02}/src/core.rs");
        let test_path = format!("packages/p{index:02}/tests/core.rs");
        base.push((subject_path.clone(), "pub fn core() -> u32 { 0 }\n".to_string()));
        base.push((test_path.clone(), "fn core_test() {}\n".to_string()));
        head.push((subject_path, "pub fn core() -> u32 { 1 }\n".to_string()));
        head.push((test_path, "fn core_test() { assert_eq!(1, 1); }\n".to_string()));
    }
    for (path, content) in &base {
        let target = directory.path().join(path);
        fs::create_dir_all(target.parent().expect("fixture file has a parent"))
            .expect("create fixture directory");
        fs::write(target, content).expect("write fixture file");
    }
    let base_oid = commit(&repository, "base");
    for (path, content) in &head {
        let target = directory.path().join(path);
        fs::create_dir_all(target.parent().expect("fixture file has a parent"))
            .expect("create fixture directory");
        fs::write(target, content).expect("write fixture file");
    }
    let head_oid = commit(&repository, "head");
    let files = head
        .iter()
        .enumerate()
        .map(|(index, (path, _))| ReviewInventoryFile {
            id: format!("file-{index:04}"),
            path: path.clone(),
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
                provider_repository_id: REPOSITORY_ID.to_string(),
                pull_request_id: "pull-request-1".to_string(),
                base_oid,
                head_oid,
            },
            completeness: ReviewInventoryCompleteness::Complete,
            files,
        },
    }
}

#[test]
fn test_subject_prefers_closest_shared_directory() {
    let fixture = path_affinity_fixture();
    let analysis = analyze(&fixture);
    let relations = analysis
        .relations
        .iter()
        .filter(|relation| relation.kind == ReviewRelationKind::TestSubject)
        .collect::<Vec<_>>();
    assert_eq!(relations.len(), PATH_AFFINITY_RELATION_COUNT);
    assert_eq!(relations[0].from_node_id, file_node(&analysis, LOCAL_ENGINE_PATH));
    assert_eq!(relations[0].to_node_id, file_node(&analysis, LOCAL_ENGINE_TEST_PATH));
    assert_eq!(
        relations[0].evidence,
        shared_types::ReviewRelationEvidence::PathAffinity {
            shared_prefix: LOCAL_SHARED_DIRECTORY.to_string(),
        }
    );
}

#[test]
fn cycle_breaking_keeps_acyclic_dependents_after_the_cycle() {
    const DEPENDENT: &str = "src/z_alpha.test.ts";
    const ALPHA: &str = "src/z_alpha.ts";
    const BETA: &str = "src/z_beta.ts";
    let fixture = dynamic_fixture(
        &[
            (DEPENDENT.to_string(), "export const before = 0;\n".to_string()),
            (ALPHA.to_string(), "export const before = 0;\n".to_string()),
            (BETA.to_string(), "export const before = 0;\n".to_string()),
        ],
        &[
            (DEPENDENT.to_string(), "const after = 1;\n".to_string()),
            (ALPHA.to_string(), "import './z_beta';\nexport const after = 1;\n".to_string()),
            (BETA.to_string(), "import './z_alpha';\nexport const after = 1;\n".to_string()),
        ],
    );
    let analysis = analyze(&fixture);

    assert!(analysis.files.len() >= 3);
    assert!(
        file_of(&analysis, ALPHA).ranking.order_rank
            < file_of(&analysis, DEPENDENT).ranking.order_rank
    );
}

#[test]
fn script_hunk_lexer_preserves_a_block_comment_opened_before_the_hunk() {
    const IMPORTER: &str = "src/importer.ts";
    const TARGET: &str = "src/target.ts";
    const LIVE_TARGET: &str = "src/live.ts";
    const PREFIX: &str = "/*\nfirst\nsecond\nthird\nfourth\nfifth\nsixth\nseventh\neighth\n";
    const EXPECTED_FILES: usize = 3;
    let fixture = dynamic_fixture(
        &[
            (
                IMPORTER.to_string(),
                format!(
                    "{PREFIX}old\n*/\nimport {{ live }} from './live';\nexport const value = 0;\n"
                ),
            ),
            (TARGET.to_string(), "export const target = 0;\n".to_string()),
            (LIVE_TARGET.to_string(), "export const live = 0;\n".to_string()),
        ],
        &[
            (
                IMPORTER.to_string(),
                format!(
                    "{PREFIX}import {{ target }} from './target';\n*/\nimport {{ live as current }} from './live';\nexport const value = 1;\n"
                ),
            ),
            (TARGET.to_string(), "export const target = 1;\n".to_string()),
            (LIVE_TARGET.to_string(), "export const live = 1;\n".to_string()),
        ],
    );
    let analysis = analyze(&fixture);
    let false_imports = analysis
        .relations
        .iter()
        .filter(|relation| {
            relation.kind == ReviewRelationKind::ModuleImport
                && relation.from_node_id == file_node(&analysis, TARGET)
                && relation.to_node_id == file_node(&analysis, IMPORTER)
        })
        .collect::<Vec<_>>();

    assert!(analysis.files.len() >= EXPECTED_FILES);
    assert!(analysis.relations.iter().any(|relation| {
        relation.kind == ReviewRelationKind::ModuleImport
            && relation.from_node_id == file_node(&analysis, LIVE_TARGET)
            && relation.to_node_id == file_node(&analysis, IMPORTER)
    }));
    assert!(false_imports.is_empty());
}

#[test]
fn test_subject_prefers_matching_extension_and_rejects_ambiguous_extensions() {
    const JAVASCRIPT: &str = "src/foo.js";
    const TYPESCRIPT: &str = "src/foo.ts";
    const TEST: &str = "src/foo.test.ts";
    const AMBIGUOUS_JAVASCRIPT: &str = "src/bar.js";
    const AMBIGUOUS_JSX: &str = "src/bar.jsx";
    const AMBIGUOUS_TEST: &str = "src/bar.test.ts";
    const EXPECTED_FILES: usize = 6;
    const EXPECTED_TEST_RELATIONS: usize = 1;
    let fixture = dynamic_fixture(
        &[
            (JAVASCRIPT.to_string(), "export const beforeJs = 0;\n".to_string()),
            (TYPESCRIPT.to_string(), "export const beforeTs = 0;\n".to_string()),
            (TEST.to_string(), "const beforeTest = 0;\n".to_string()),
            (AMBIGUOUS_JAVASCRIPT.to_string(), "export const beforeBarJs = 0;\n".to_string()),
            (AMBIGUOUS_JSX.to_string(), "export const beforeBarJsx = 0;\n".to_string()),
            (AMBIGUOUS_TEST.to_string(), "const beforeBarTest = 0;\n".to_string()),
        ],
        &[
            (JAVASCRIPT.to_string(), "export const afterJs = 1;\n".to_string()),
            (TYPESCRIPT.to_string(), "export const afterTs = 1;\n".to_string()),
            (TEST.to_string(), "const afterTest = 1;\n".to_string()),
            (AMBIGUOUS_JAVASCRIPT.to_string(), "export const afterBarJs = 1;\n".to_string()),
            (AMBIGUOUS_JSX.to_string(), "export const afterBarJsx = 1;\n".to_string()),
            (AMBIGUOUS_TEST.to_string(), "const afterBarTest = 1;\n".to_string()),
        ],
    );
    let analysis = analyze(&fixture);
    let test_relations = analysis
        .relations
        .iter()
        .filter(|relation| relation.kind == ReviewRelationKind::TestSubject)
        .collect::<Vec<_>>();

    assert!(analysis.files.len() >= EXPECTED_FILES);
    assert!(test_relations.len() >= EXPECTED_TEST_RELATIONS);
    assert_eq!(test_relations.len(), EXPECTED_TEST_RELATIONS);
    assert_eq!(test_relations[0].from_node_id, file_node(&analysis, TYPESCRIPT));
    assert_eq!(test_relations[0].to_node_id, file_node(&analysis, TEST));
    assert_ne!(test_relations[0].from_node_id, file_node(&analysis, JAVASCRIPT));
}

#[test]
fn dotted_test_file_matches_its_full_source_stem() {
    const EXPECTED_SOURCE: &str = "src/foo.bar.ts";
    const WRONG_SOURCE: &str = "src/foo.baz.ts";
    const TEST: &str = "src/foo.bar.test.ts";
    let fixture = dynamic_fixture(
        &[
            (EXPECTED_SOURCE.to_string(), "export const beforeBar = 0;\n".to_string()),
            (WRONG_SOURCE.to_string(), "export const beforeBaz = 0;\n".to_string()),
            (TEST.to_string(), "const beforeTest = 0;\n".to_string()),
        ],
        &[
            (EXPECTED_SOURCE.to_string(), "export const afterBar = 1;\n".to_string()),
            (WRONG_SOURCE.to_string(), "export const afterBaz = 1;\n".to_string()),
            (TEST.to_string(), "const afterTest = 1;\n".to_string()),
        ],
    );
    let analysis = analyze(&fixture);
    let test_relations = analysis
        .relations
        .iter()
        .filter(|relation| relation.kind == ReviewRelationKind::TestSubject)
        .collect::<Vec<_>>();

    assert!(analysis.files.len() >= DOTTED_TEST_SUBJECT_FILE_COUNT);
    assert!(test_relations.len() >= DOTTED_TEST_SUBJECT_RELATION_COUNT);
    assert_eq!(test_relations.len(), DOTTED_TEST_SUBJECT_RELATION_COUNT);
    assert_eq!(test_relations[0].from_node_id, file_node(&analysis, EXPECTED_SOURCE));
    assert_eq!(test_relations[0].to_node_id, file_node(&analysis, TEST));
    assert_ne!(test_relations[0].from_node_id, file_node(&analysis, WRONG_SOURCE));
}

#[test]
fn spec_and_story_files_match_their_source_stem() {
    const SOURCE: &str = "src/foo.bar.ts";
    const SPEC: &str = "src/foo.bar.spec.ts";
    const STORY: &str = "src/foo.bar.stories.ts";
    const UPPERCASE_TEST: &str = "src/foo.bar.TEST.ts";
    const EXPECTED_FILES: usize = 4;
    const EXPECTED_RELATIONS: usize = 3;
    let fixture = dynamic_fixture(
        &[
            (SOURCE.to_string(), "export const before = 0;\n".to_string()),
            (SPEC.to_string(), "const before = 0;\n".to_string()),
            (STORY.to_string(), "const before = 0;\n".to_string()),
            (UPPERCASE_TEST.to_string(), "const before = 0;\n".to_string()),
        ],
        &[
            (SOURCE.to_string(), "export const after = 1;\n".to_string()),
            (SPEC.to_string(), "const after = 1;\n".to_string()),
            (STORY.to_string(), "const after = 1;\n".to_string()),
            (UPPERCASE_TEST.to_string(), "const after = 1;\n".to_string()),
        ],
    );
    let analysis = analyze(&fixture);
    let relations = analysis
        .relations
        .iter()
        .filter(|relation| relation.kind == ReviewRelationKind::TestSubject)
        .collect::<Vec<_>>();

    assert!(analysis.files.len() >= EXPECTED_FILES);
    assert!(relations.len() >= EXPECTED_RELATIONS);
    assert_eq!(relations.len(), EXPECTED_RELATIONS);
    for test in [SPEC, STORY, UPPERCASE_TEST] {
        assert!(relations.iter().any(|relation| {
            relation.from_node_id == file_node(&analysis, SOURCE)
                && relation.to_node_id == file_node(&analysis, test)
        }));
    }
}

#[test]
fn python_stub_and_windows_scripts_produce_symbol_relations() {
    const STUB: &str = "src/stub.pyi";
    const WINDOWS_SCRIPT: &str = "src/window.pyw";
    const CALLER: &str = "src/caller.py";
    const STUB_SYMBOL: &str = "stub_api";
    const WINDOWS_SYMBOL: &str = "window_api";
    let fixture = dynamic_fixture(
        &[
            (STUB.to_string(), "def stub_api(value):\n    return value\n".to_string()),
            (WINDOWS_SCRIPT.to_string(), "def window_api(value):\n    return value\n".to_string()),
            (
                CALLER.to_string(),
                "def call_apis():\n    stub_api(1)\n    window_api(2)\n".to_string(),
            ),
        ],
        &[
            (STUB.to_string(), "def stub_api(item):\n    return item + 1\n".to_string()),
            (
                WINDOWS_SCRIPT.to_string(),
                "def window_api(item):\n    return item + 1\n".to_string(),
            ),
            (
                CALLER.to_string(),
                "def call_apis():\n    stub_api(3)\n    window_api(4)\n".to_string(),
            ),
        ],
    );
    let analysis = analyze(&fixture);
    let symbol_relations = analysis
        .relations
        .iter()
        .filter(|relation| relation.kind == ReviewRelationKind::SymbolDefUse)
        .collect::<Vec<_>>();

    assert!(analysis.files.len() >= PYTHON_EXTENSION_FILE_COUNT);
    assert!(symbol_relations.len() >= PYTHON_EXTENSION_SYMBOL_RELATION_COUNT);
    assert!(symbol_relations.iter().any(|relation| {
        relation.from_node_id == file_node(&analysis, STUB)
            && relation.to_node_id == file_node(&analysis, CALLER)
            && relation.evidence
                == ReviewRelationEvidence::SharedSymbol { symbol: STUB_SYMBOL.to_string() }
    }));
    assert!(symbol_relations.iter().any(|relation| {
        relation.from_node_id == file_node(&analysis, WINDOWS_SCRIPT)
            && relation.to_node_id == file_node(&analysis, CALLER)
            && relation.evidence
                == ReviewRelationEvidence::SharedSymbol { symbol: WINDOWS_SYMBOL.to_string() }
    }));
}

#[test]
fn identical_hunk_contexts_get_distinct_section_ids() {
    let mut fixture = repeated_context_fixture();
    let analysis = analyze(&fixture);
    let sections = &analysis.files[0]
        .section_tree
        .as_ref()
        .expect("repeated context file has sections")
        .sections;
    assert!(sections.len() >= 2);
    let original_ids = sections.iter().map(|section| section.id.clone()).collect::<BTreeSet<_>>();
    assert_eq!(original_ids.len(), sections.len());

    let path = fixture.directory.path().join(REPEATED_CONTEXT_PATH);
    let source = fs::read_to_string(&path).expect("read repeated context fixture");
    fs::write(&path, format!("{INSERTED_HUNK_SOURCE}{source}"))
        .expect("insert unrelated hunk before repeated contexts");
    let repository = Repository::open(fixture.directory.path()).expect("open fixture");
    fixture.inventory.scope.head_oid = commit(&repository, "insert unrelated hunk");
    let updated = analyze(&fixture);
    let updated_sections = &updated.files[0]
        .section_tree
        .as_ref()
        .expect("updated repeated context file has sections")
        .sections;
    let updated_ids =
        updated_sections.iter().map(|section| section.id.clone()).collect::<BTreeSet<_>>();
    assert!(updated_ids.len() > original_ids.len());
    assert!(original_ids.is_subset(&updated_ids));
}

#[test]
fn same_stem_subject_lookup_handles_many_directories() {
    let fixture = repeated_stem_fixture();
    let (analysis, durations) = analyze_pull_request_with_rules_and_phase_durations(
        &repository_path(&fixture),
        &fixture.inventory,
        &ReviewOrderRuleTable::default(),
        &ReviewOrderRuleSource::Global,
    )
    .expect("analyze repeated stem fixture");
    let relations = analysis
        .relations
        .iter()
        .filter(|relation| relation.kind == ReviewRelationKind::TestSubject)
        .collect::<Vec<_>>();
    assert!(relations.len() >= SAME_STEM_CASE_COUNT);
    assert_eq!(relations.len(), SAME_STEM_CASE_COUNT);
    assert!(
        durations.test_subject_directory_lookups
            <= SAME_STEM_CASE_COUNT * SAME_STEM_MAX_DIRECTORY_LOOKUPS_PER_TEST
    );
    let paths = analysis
        .files
        .iter()
        .map(|file| (file.id.as_str(), file.path.as_str()))
        .collect::<std::collections::BTreeMap<_, _>>();
    let matched_pairs = relations
        .iter()
        .filter(|relation| {
            let ReviewNodeId::File { file_id: subject_id } = &relation.from_node_id else {
                return false;
            };
            let ReviewNodeId::File { file_id: test_id } = &relation.to_node_id else {
                return false;
            };
            matches!(
                (paths.get(subject_id.as_str()), paths.get(test_id.as_str())),
                (Some(subject), Some(test))
                    if subject.strip_prefix("packages/").and_then(|path| path.split('/').next())
                        == test.strip_prefix("packages/").and_then(|path| path.split('/').next())
            )
        })
        .count();
    assert_eq!(matched_pairs, SAME_STEM_CASE_COUNT);
}

fn analyze_with(fixture: &Fixture, rules: &ReviewOrderRules) -> ReviewAnalysis {
    let (table, source) = rules.resolve(REPOSITORY_ID);
    analyze_pull_request_with_rules(&repository_path(fixture), &fixture.inventory, table, &source)
        .expect("analyze fixture pull request with rules")
}

fn file_of<'a>(analysis: &'a ReviewAnalysis, path: &str) -> &'a ReviewFile {
    analysis
        .files
        .iter()
        .find(|file| file.path == path)
        .unwrap_or_else(|| panic!("fixture analysis covers {path}"))
}

fn file_id(analysis: &ReviewAnalysis, path: &str) -> String {
    file_of(analysis, path).id.clone()
}

fn file_node(analysis: &ReviewAnalysis, path: &str) -> ReviewNodeId {
    ReviewNodeId::File { file_id: file_id(analysis, path) }
}

fn section_titles(analysis: &ReviewAnalysis, path: &str) -> Vec<String> {
    file_of(analysis, path)
        .section_tree
        .as_ref()
        .map(|tree| tree.sections.iter().map(|section| section.title.clone()).collect())
        .unwrap_or_else(|| panic!("fixture analysis sections {path}"))
}

fn stack_of<'a>(analysis: &'a ReviewAnalysis, path: &str) -> &'a ReviewStack {
    let id = file_id(analysis, path);
    analysis
        .stacks
        .iter()
        .find(|stack| stack.file_ids.contains(&id))
        .unwrap_or_else(|| panic!("fixture analysis places {path} in a stack"))
}

fn defines_title() -> String {
    format!("Defines {SHARED_SYMBOL} - used by {SHARED_SYMBOL_DEPENDENTS} changed hunks")
}

fn calls_title() -> String {
    format!("Calls {SHARED_SYMBOL}, defined in engine.rs")
}

fn split_stack_table() -> ReviewOrderRuleTable {
    ReviewOrderRuleTable { maximum_stack_files: SPLIT_STACK_MAXIMUM, ..Default::default() }
}

fn rules_with(
    global: ReviewOrderRuleTable,
    overrides: Vec<ReviewOrderRuleOverride>,
) -> ReviewOrderRules {
    ReviewOrderRules { version: REVIEW_ORDER_RULE_TABLE_VERSION, global, overrides }
}

#[test]
fn script_imports_prefer_an_explicit_extension_match() {
    const IMPORTER: &str = "src/importer.ts";
    const JAVASCRIPT: &str = "src/foo.js";
    const JSON: &str = "src/foo.json";
    const EXPECTED_IMPORT_RELATIONS: usize = 1;

    let fixture = dynamic_fixture(
        &[
            (IMPORTER.to_string(), "export const old = 0;\n".to_string()),
            (JAVASCRIPT.to_string(), "export const oldJs = 0;\n".to_string()),
            (JSON.to_string(), "export const oldJson = 0;\n".to_string()),
        ],
        &[
            (
                IMPORTER.to_string(),
                "import value from './foo.json';\nexport { value };\n".to_string(),
            ),
            (JAVASCRIPT.to_string(), "export const newJs = 1;\n".to_string()),
            (JSON.to_string(), "export const newJson = 1;\n".to_string()),
        ],
    );
    let analysis = analyze(&fixture);
    let module_relations = analysis
        .relations
        .iter()
        .filter(|relation| relation.kind == ReviewRelationKind::ModuleImport)
        .collect::<Vec<_>>();
    let json_target = file_node(&analysis, JSON);
    let javascript_target = file_node(&analysis, JAVASCRIPT);
    let importer = file_node(&analysis, IMPORTER);

    assert!(analysis.files.len() >= SCRIPT_IMPORT_FIXTURE_FILE_COUNT);
    assert!(module_relations.len() >= EXPECTED_IMPORT_RELATIONS);
    assert_eq!(
        module_relations
            .iter()
            .filter(|relation| {
                relation.from_node_id == json_target && relation.to_node_id == importer
            })
            .count(),
        EXPECTED_IMPORT_RELATIONS,
    );
    assert_eq!(
        module_relations
            .iter()
            .filter(|relation| {
                relation.from_node_id == javascript_target && relation.to_node_id == importer
            })
            .count(),
        0,
    );
}

#[test]
fn script_import_declaration_precedes_require_on_the_same_line() {
    const IMPORTER: &str = "src/importer.ts";
    const IMPORT_TARGET: &str = "src/foo.ts";
    const REQUIRE_TARGET: &str = "src/bar.ts";
    const EXPECTED_FILE_COUNT: usize = 3;
    const EXPECTED_IMPORT_RELATION_COUNT: usize = 1;
    let files = [
        (IMPORT_TARGET, "export const oldFoo = 0;\n", "export const value = 1;\n"),
        (REQUIRE_TARGET, "export const oldBar = 0;\n", "export const other = 1;\n"),
        (
            IMPORTER,
            "export const oldImport = 0;\n",
            "import value from './foo'; const other = require('./bar');\nexport { value, other };\n",
        ),
    ];
    let fixture = rust_import_fixture(&files);
    let analysis = analyze(&fixture);
    let sources = import_sources(&analysis, IMPORTER);

    assert!(analysis.files.len() >= EXPECTED_FILE_COUNT);
    assert!(sources.len() >= EXPECTED_IMPORT_RELATION_COUNT);
    assert_eq!(sources, BTreeSet::from([IMPORT_TARGET.to_string()]));
}

#[test]
fn restricted_visibility_definitions_link_changed_callers() {
    const CALLER: &str = "src/caller.rs";
    const DEFINITION: &str = "src/helper.rs";
    const SYMBOL: &str = "helper";
    let fixture = dynamic_fixture(
        &[
            (CALLER.to_string(), "pub fn call() -> u8 { 0 }\n".to_string()),
            (DEFINITION.to_string(), "pub(crate) fn old_helper() -> u8 { 1 }\n".to_string()),
        ],
        &[
            (CALLER.to_string(), "pub fn call() -> u8 { helper() }\n".to_string()),
            (DEFINITION.to_string(), "pub(crate) fn helper() -> u8 { 2 }\n".to_string()),
        ],
    );
    let analysis = analyze(&fixture);
    let relations = analysis
        .relations
        .iter()
        .filter(|relation| {
            relation.kind == ReviewRelationKind::SymbolDefUse
                && relation.from_node_id == file_node(&analysis, DEFINITION)
                && relation.to_node_id == file_node(&analysis, CALLER)
                && matches!(
                    &relation.evidence,
                    ReviewRelationEvidence::SharedSymbol { symbol } if symbol == SYMBOL
                )
        })
        .count();

    assert!(relations >= RESTRICTED_VISIBILITY_RELATION_COUNT);
    assert_eq!(relations, RESTRICTED_VISIBILITY_RELATION_COUNT);
}

#[test]
fn multiline_rust_imports_link_changed_modules() {
    const IMPORTER: &str = "src/lib.rs";
    const TARGET: &str = "src/foo.rs";
    let fixture = rust_import_fixture(&[
        (
            IMPORTER,
            "pub fn run() {}\n",
            "use crate::foo::{\n    new_item,\n};\npub fn run() { new_item(); }\n",
        ),
        (TARGET, "pub fn old_item() {}\n", "pub fn new_item() {}\n"),
    ]);
    let analysis = analyze(&fixture);
    let sources = import_sources(&analysis, IMPORTER);

    assert!(sources.len() >= MULTILINE_RUST_IMPORT_RELATION_COUNT);
    assert!(sources.contains(TARGET));
}

#[test]
fn multiline_rust_import_preserves_whitespace_between_identifiers() {
    const IMPORTER: &str = "src/lib.rs";
    const TARGET: &str = "src/foo.rs";
    let fixture = rust_import_fixture(&[
        (
            IMPORTER,
            "pub fn run() {}\n",
            "use crate::foo\nas renamed;\npub fn run() { renamed::new_item(); }\n",
        ),
        (TARGET, "pub fn old_item() {}\n", "pub fn new_item() {}\n"),
    ]);
    let analysis = analyze(&fixture);
    let sources = import_sources(&analysis, IMPORTER);

    assert!(sources.contains(TARGET));
}

#[test]
fn javascript_import_specifier_resolves_to_changed_typescript_source() {
    const IMPORTER: &str = "src/importer.ts";
    const TARGET: &str = "src/foo.ts";
    let fixture = dynamic_fixture(
        &[
            (IMPORTER.to_string(), "export const old = 0;\n".to_string()),
            (TARGET.to_string(), "export const oldValue = 0;\n".to_string()),
        ],
        &[
            (
                IMPORTER.to_string(),
                "import { value } from './foo.js';\nexport const current = value;\n".to_string(),
            ),
            (TARGET.to_string(), "export const value = 1;\n".to_string()),
        ],
    );
    let analysis = analyze(&fixture);
    let sources = import_sources(&analysis, IMPORTER);

    assert!(sources.len() >= JAVASCRIPT_SPECIFIER_TYPESCRIPT_RELATION_COUNT);
    assert!(sources.contains(TARGET));
}

#[test]
fn jsx_import_prefers_tsx_when_ts_and_tsx_candidates_exist() {
    const IMPORTER: &str = "src/importer.ts";
    const TYPESCRIPT: &str = "src/foo.ts";
    const TYPESCRIPT_REACT: &str = "src/foo.tsx";
    const EXPECTED_FILE_COUNT: usize = 3;
    const EXPECTED_IMPORT_RELATION_COUNT: usize = 1;
    let files = [
        (TYPESCRIPT, "export const oldValue = 0;\n", "export const value = 1;\n"),
        (TYPESCRIPT_REACT, "export const oldComponent = 0;\n", "export const Component = 1;\n"),
        (
            IMPORTER,
            "export const oldImport = 0;\n",
            "import Component from './foo.jsx';\nexport { Component };\n",
        ),
    ];
    let fixture = rust_import_fixture(&files);
    let analysis = analyze(&fixture);
    let sources = import_sources(&analysis, IMPORTER);

    assert!(analysis.files.len() >= EXPECTED_FILE_COUNT);
    assert!(sources.len() >= EXPECTED_IMPORT_RELATION_COUNT);
    assert_eq!(sources, BTreeSet::from([TYPESCRIPT_REACT.to_string()]));
}

#[test]
fn overlong_identifiers_with_a_shared_prefix_do_not_create_symbol_relations() {
    const DEFINITION: &str = "src/definition.ts";
    const CALLER: &str = "src/caller.ts";
    const EXPECTED_FILES: usize = 2;
    let prefix = "a".repeat(OVERLONG_IDENTIFIER_PREFIX_BYTES);
    let files = [
        (
            DEFINITION,
            "export function before() {}\n".to_string(),
            format!("export function {prefix}A() {{}}\n"),
        ),
        (
            CALLER,
            "export const beforeCall = 0;\n".to_string(),
            format!("export const result = {prefix}B();\n"),
        ),
    ];
    let fixture = dynamic_fixture(
        &files
            .iter()
            .map(|(path, base, _)| ((*path).to_string(), base.clone()))
            .collect::<Vec<_>>(),
        &files
            .iter()
            .map(|(path, _, head)| ((*path).to_string(), head.clone()))
            .collect::<Vec<_>>(),
    );
    let analysis = analyze(&fixture);

    assert!(analysis.files.len() >= EXPECTED_FILES);
    assert!(!analysis.relations.iter().any(|relation| {
        relation.kind == ReviewRelationKind::SymbolDefUse
            && relation.from_node_id == file_node(&analysis, DEFINITION)
            && relation.to_node_id == file_node(&analysis, CALLER)
    }));
}

#[test]
fn require_specifier_ignores_an_earlier_string_literal() {
    const IMPORTER: &str = "src/importer.ts";
    const TARGET: &str = "src/target.ts";
    const EXPECTED_FILES: usize = 2;
    const EXPECTED_IMPORTS: usize = 1;
    let files = [
        (TARGET, "export const before = 0;\n", "export const target = 1;\n"),
        (
            IMPORTER,
            "export const beforeImport = 0;\n",
            "const label = \"x\"; const m = require(\"./target\");\n",
        ),
    ];
    let fixture = rust_import_fixture(&files);
    let analysis = analyze(&fixture);
    let imports = import_sources(&analysis, IMPORTER);

    assert!(analysis.files.len() >= EXPECTED_FILES);
    assert!(imports.len() >= EXPECTED_IMPORTS);
    assert_eq!(imports, BTreeSet::from([TARGET.to_string()]));
}

#[test]
fn jsx_specifier_resolves_to_changed_tsx_source() {
    const IMPORTER: &str = "src/importer.tsx";
    const TARGET: &str = "src/Widget.tsx";
    const EXPECTED_FILES: usize = 2;
    const EXPECTED_IMPORTS: usize = 1;
    let files = [
        (TARGET, "export const Widget = 0;\n", "export const Widget = 1;\n"),
        (
            IMPORTER,
            "export const before = 0;\n",
            "import { Widget } from './Widget.jsx';\nexport const current = Widget;\n",
        ),
    ];
    let fixture = rust_import_fixture(&files);
    let analysis = analyze(&fixture);
    let imports = import_sources(&analysis, IMPORTER);

    assert!(analysis.files.len() >= EXPECTED_FILES);
    assert!(imports.len() >= EXPECTED_IMPORTS);
    assert_eq!(imports, BTreeSet::from([TARGET.to_string()]));
}

#[test]
fn javascript_specifier_replaces_only_the_final_extension() {
    const IMPORTER: &str = "src/importer.ts";
    const TARGET: &str = "src/foo.js.ts";
    let fixture = dynamic_fixture(
        &[
            (IMPORTER.to_string(), "export const old = 0;\n".to_string()),
            (TARGET.to_string(), "export const oldValue = 0;\n".to_string()),
        ],
        &[
            (
                IMPORTER.to_string(),
                "import { value } from './foo.js.js';\nexport const current = value;\n".to_string(),
            ),
            (TARGET.to_string(), "export const value = 1;\n".to_string()),
        ],
    );
    let analysis = analyze(&fixture);
    let sources = import_sources(&analysis, IMPORTER);

    assert!(sources.contains(TARGET));
}

#[test]
fn missing_explicit_json_import_does_not_resolve_to_javascript() {
    const IMPORTER: &str = "src/importer.ts";
    const JAVASCRIPT: &str = "src/foo.js";
    let fixture = dynamic_fixture(
        &[
            (IMPORTER.to_string(), "export const old = 0;\n".to_string()),
            (JAVASCRIPT.to_string(), "export const oldJs = 0;\n".to_string()),
        ],
        &[
            (
                IMPORTER.to_string(),
                "import value from './foo.json';\nexport { value };\n".to_string(),
            ),
            (JAVASCRIPT.to_string(), "export const newJs = 1;\n".to_string()),
        ],
    );
    let analysis = analyze(&fixture);
    let module_relation_count = analysis
        .relations
        .iter()
        .filter(|relation| relation.kind == ReviewRelationKind::ModuleImport)
        .count();

    assert!(analysis.files.len() >= MISSING_EXPLICIT_IMPORT_FIXTURE_FILE_COUNT);
    assert_eq!(module_relation_count, 0);
}

#[test]
fn script_imports_over_the_segment_limit_are_not_resolved_by_prefix() {
    const IMPORTER: &str = "src/importer.ts";
    let segments = (0..OVER_LIMIT_SCRIPT_IMPORT_SEGMENTS)
        .map(|index| format!("part{index}"))
        .collect::<Vec<_>>();
    let truncated_path = format!("src/{}.ts", segments[..MAX_SCRIPT_IMPORT_SEGMENTS].join("/"));
    let specifier = format!("./{}", segments.join("/"));
    let fixture = dynamic_fixture(
        &[
            (IMPORTER.to_string(), "export const old = 0;\n".to_string()),
            (truncated_path.clone(), "export const oldTarget = 0;\n".to_string()),
        ],
        &[
            (
                IMPORTER.to_string(),
                format!("import value from '{specifier}';\nexport {{ value }};\n"),
            ),
            (truncated_path, "export const newTarget = 1;\n".to_string()),
        ],
    );
    let analysis = analyze(&fixture);
    let module_relation_count = analysis
        .relations
        .iter()
        .filter(|relation| relation.kind == ReviewRelationKind::ModuleImport)
        .count();

    assert!(analysis.files.len() >= OVER_LIMIT_IMPORT_FIXTURE_FILE_COUNT);
    assert_eq!(module_relation_count, 0);
}

#[test]
fn configuration_consumers_receive_a_configuration_title() {
    const CONFIG_PATH: &str = "config/app.json";
    const CONSUMER_PATH: &str = "src/settings.ts";
    const EXPECTED_CONFIG_RELATIONS: usize = 1;

    let fixture = dynamic_fixture(
        &[
            (CONFIG_PATH.to_string(), "{\"enabled\":false}\n".to_string()),
            (CONSUMER_PATH.to_string(), "export const enabled = false;\n".to_string()),
        ],
        &[
            (CONFIG_PATH.to_string(), "{\"enabled\":true}\n".to_string()),
            (CONSUMER_PATH.to_string(), "export const enabled = true;\n".to_string()),
        ],
    );
    let rules = rules_with(
        ReviewOrderRuleTable {
            derivations: vec![ReviewDerivationRule {
                kind: ReviewRelationKind::ConfigConsumer,
                source_glob: CONFIG_PATH.to_string(),
                derived_glob: CONSUMER_PATH.to_string(),
            }],
            ..Default::default()
        },
        Vec::new(),
    );
    let analysis = analyze_with(&fixture, &rules);
    let consumer = file_of(&analysis, CONSUMER_PATH);
    let section_titles = consumer
        .section_tree
        .as_ref()
        .map(|tree| tree.sections.iter().map(|section| section.title.as_str()).collect::<Vec<_>>())
        .expect("consumer file has changed sections");
    let config_relations = analysis
        .relations
        .iter()
        .filter(|relation| relation.kind == ReviewRelationKind::ConfigConsumer)
        .count();

    assert!(analysis.files.len() >= CONFIG_CONSUMER_FIXTURE_FILE_COUNT);
    assert!(config_relations >= EXPECTED_CONFIG_RELATIONS);
    assert_eq!(config_relations, EXPECTED_CONFIG_RELATIONS);
    assert!(section_titles.len() >= CONFIG_CONSUMER_SECTION_COUNT);
    assert_eq!(section_titles, vec!["Consumes configuration from app.json"]);
}

#[test]
fn relation_extraction_links_definition_import_and_test_edges() {
    let fixture = fixture();
    let analysis = analyze(&fixture);
    let engine = file_node(&analysis, ENGINE_PATH);
    let caller_one = file_node(&analysis, CALLER_ONE_PATH);
    let caller_two = file_node(&analysis, CALLER_TWO_PATH);
    let engine_test = file_node(&analysis, TEST_PATH);

    assert_eq!(analysis.relations.len(), EXPECTED_RELATION_COUNT);
    let file_relations = analysis
        .relations
        .iter()
        .filter(|relation| {
            matches!(relation.from_node_id, ReviewNodeId::File { .. })
                && matches!(relation.to_node_id, ReviewNodeId::File { .. })
        })
        .count();
    assert_eq!(file_relations, EXPECTED_FILE_RELATION_COUNT);
    assert_eq!(
        analysis.relations.len() - file_relations,
        EXPECTED_SECTION_RELATION_COUNT,
        "section level symbol edges are missing"
    );

    let triples = analysis
        .relations
        .iter()
        .map(|relation| (relation.from_node_id.clone(), relation.to_node_id.clone(), relation.kind))
        .collect::<BTreeSet<_>>();
    assert_eq!(triples.len(), EXPECTED_RELATION_COUNT, "relations repeat a triple");
    let expected = [
        (engine.clone(), caller_one.clone(), ReviewRelationKind::SymbolDefUse),
        (engine.clone(), caller_two.clone(), ReviewRelationKind::SymbolDefUse),
        (engine.clone(), caller_one, ReviewRelationKind::ModuleImport),
        (engine.clone(), caller_two, ReviewRelationKind::ModuleImport),
        (engine, engine_test, ReviewRelationKind::TestSubject),
    ];
    assert_eq!(expected.len(), EXPECTED_FILE_RELATION_COUNT);
    for triple in expected {
        assert!(triples.contains(&triple), "an expected file relation is absent");
    }

    for relation in &analysis.relations {
        assert!(
            relation.kind.admits(&relation.evidence),
            "relation evidence does not match its kind"
        );
        assert_ne!(relation.from_node_id, relation.to_node_id);
        assert!(relation.weight > 0);
    }

    let mut previous: Option<(&ReviewNodeId, &ReviewNodeId, ReviewRelationKind)> = None;
    let mut compared = 0usize;
    for relation in &analysis.relations {
        let current = (&relation.from_node_id, &relation.to_node_id, relation.kind);
        if let Some(previous) = previous {
            assert!(previous < current, "relations are not strictly increasing");
            compared += 1;
        }
        previous = Some(current);
    }
    assert_eq!(compared, EXPECTED_RELATION_COUNT - 1);
}

#[test]
fn derivation_rules_match_bracket_character_classes() {
    let fixture = fixture();
    let rules = rules_with(
        ReviewOrderRuleTable {
            derivations: vec![ReviewDerivationRule {
                kind: ReviewRelationKind::GeneratedFrom,
                source_glob: DERIVATION_SOURCE_GLOB.to_string(),
                derived_glob: DERIVATION_DERIVED_GLOB.to_string(),
            }],
            ..Default::default()
        },
        Vec::new(),
    );
    let analysis = analyze_with(&fixture, &rules);
    let source = file_node(&analysis, CALLER_ONE_PATH);
    let derived = file_node(&analysis, CALLER_TWO_PATH);
    let relations = analysis
        .relations
        .iter()
        .filter(|relation| {
            relation.kind == ReviewRelationKind::GeneratedFrom
                && relation.from_node_id == source
                && relation.to_node_id == derived
        })
        .count();

    assert!(analysis.files.len() >= FIXTURE_FILE_COUNT);
    assert!(analysis.relations.len() >= EXPECTED_RELATION_COUNT);
    assert_eq!(relations, EXPECTED_DERIVATION_RELATION_COUNT);
}

fn rust_import_fixture(files: &[(&str, &str, &str)]) -> Fixture {
    let directory = tempfile::tempdir().expect("create import fixture directory");
    let repository = Repository::init(directory.path()).expect("initialize import fixture");
    for (path, base, _) in files {
        let target = directory.path().join(path);
        fs::create_dir_all(target.parent().expect("import fixture file has a parent"))
            .expect("create import fixture directory");
        fs::write(target, base).expect("write import fixture base");
    }
    let base_oid = commit(&repository, "base");
    for (path, _, head) in files {
        fs::write(directory.path().join(path), head).expect("write import fixture head");
    }
    let head_oid = commit(&repository, "head");
    let inventory = ReviewAnalysisInventory {
        scope: ReviewAnalysisScope {
            provider_kind: ProviderKind::GitHub,
            provider_account_id: "account-1".to_string(),
            provider_repository_id: REPOSITORY_ID.to_string(),
            pull_request_id: "pull-request-1".to_string(),
            base_oid,
            head_oid,
        },
        completeness: ReviewInventoryCompleteness::Complete,
        files: files
            .iter()
            .filter(|(_, base, head)| base != head)
            .enumerate()
            .map(|(index, (path, _, _))| ReviewInventoryFile {
                id: format!("import-file-{index:04}"),
                path: (*path).to_string(),
                previous_path: None,
                line_coverage: ReviewFileLineCoverage::Complete,
            })
            .collect(),
    };
    assert!(!inventory.files.is_empty());
    Fixture { directory, inventory }
}

fn import_sources(analysis: &ReviewAnalysis, importer: &str) -> BTreeSet<String> {
    let importer = file_node(analysis, importer);
    analysis
        .relations
        .iter()
        .filter(|relation| {
            relation.kind == ReviewRelationKind::ModuleImport && relation.to_node_id == importer
        })
        .map(|relation| {
            analysis
                .files
                .iter()
                .find(|file| {
                    relation.from_node_id == ReviewNodeId::File { file_id: file.id.clone() }
                })
                .expect("import source is an analyzed file")
                .path
                .clone()
        })
        .collect()
}

#[test]
fn rust_crate_import_stays_in_the_importing_crate() {
    let files = [
        ("crates/b/src/engine.rs", "pub fn old_b() {}\n", "pub fn new_b() {}\n"),
        ("crates/a/src/engine.rs", "pub fn old_a() {}\n", "pub fn new_a() {}\n"),
        ("crates/a/src/lib.rs", "pub fn old_lib() {}\n", "use crate::engine::new_a;\n"),
        ("crates/c/src/lib.rs", "pub fn old_c() {}\n", "use crate::engine::missing;\n"),
    ];
    let fixture = rust_import_fixture(&files);
    let analysis = analyze(&fixture);
    assert_eq!(analysis.files.len(), files.len());
    assert_eq!(
        import_sources(&analysis, "crates/a/src/lib.rs"),
        BTreeSet::from(["crates/a/src/engine.rs".to_string()])
    );
    assert!(import_sources(&analysis, "crates/c/src/lib.rs").is_empty());
}

#[test]
fn rust_import_over_segment_budget_returns_validation_error() {
    const MODULE_SEGMENT_COUNT: usize = 16;
    const EXPECTED_REASON: &str = "review Rust import exceeds the segment resolution limit";
    let segments =
        (0..MODULE_SEGMENT_COUNT).map(|index| format!("module_{index}")).collect::<Vec<_>>();
    let module_path = segments.join("/");
    let import_path = segments.join("::");
    let target = format!("src/{module_path}.rs");
    let importer_source = "pub fn old_importer() {}\n".to_string();
    let importer_head = format!("use crate::{import_path};\n");
    let base = vec![
        (target.clone(), "pub fn old_item() {}\n".to_string()),
        ("src/lib.rs".to_string(), importer_source),
    ];
    let head =
        vec![(target, "pub fn item() {}\n".to_string()), ("src/lib.rs".to_string(), importer_head)];
    let fixture = dynamic_fixture(&base, &head);
    let result = analyze_pull_request(&repository_path(&fixture), &fixture.inventory);

    assert!(matches!(
        result,
        Err(Error::Validation { reason }) if reason == EXPECTED_REASON
    ));
}

#[test]
fn nested_grouped_rust_imports_resolve_each_module() {
    const EXPECTED_IMPORT_COUNT: usize = 2;
    let files = [
        ("src/foo/bar.rs", "pub fn old_bar() {}\n", "pub fn new_item() {}\n"),
        ("src/foo/baz.rs", "pub fn old_baz() {}\n", "pub fn other_item() {}\n"),
        (
            "src/lib.rs",
            "pub fn old_lib() {}\n",
            "use crate::foo::{bar::new_item, baz::{other_item}};\n",
        ),
    ];
    let fixture = rust_import_fixture(&files);
    let analysis = analyze(&fixture);
    let sources = import_sources(&analysis, "src/lib.rs");

    assert_eq!(analysis.files.len(), files.len());
    assert!(sources.len() >= EXPECTED_IMPORT_COUNT);
    assert_eq!(
        sources,
        BTreeSet::from(["src/foo/bar.rs".to_string(), "src/foo/baz.rs".to_string()])
    );
}

#[test]
fn script_import_with_explicit_extension_resolves_to_extensionless_key() {
    let files = [
        ("src/foo.ts", "export const oldValue = 1;\n", "export const value = 2;\n"),
        (
            "src/importer.ts",
            "export const oldImport = 1;\n",
            "import { value } from './foo.ts';\nexport { value };\n",
        ),
    ];
    let fixture = rust_import_fixture(&files);
    let analysis = analyze(&fixture);
    let importers = import_sources(&analysis, "src/importer.ts");

    assert!(!importers.is_empty());
    assert_eq!(importers, BTreeSet::from(["src/foo.ts".to_string()]));
}

#[test]
fn script_extensionless_import_resolves_to_typescript_declaration() {
    const EXPECTED_FILE_COUNT: usize = 2;
    const EXPECTED_IMPORT_COUNT: usize = 1;
    let files = [
        ("src/types.d.ts", "export type OldType = string;\n", "export type Value = number;\n"),
        (
            "src/importer.ts",
            "export const oldImport = 1;\n",
            "import { Value } from './types';\nexport type Result = Value;\n",
        ),
    ];
    let fixture = rust_import_fixture(&files);
    let analysis = analyze(&fixture);
    let imports = import_sources(&analysis, "src/importer.ts");

    assert!(analysis.files.len() >= EXPECTED_FILE_COUNT);
    assert!(imports.len() >= EXPECTED_IMPORT_COUNT);
    assert_eq!(imports, BTreeSet::from(["src/types.d.ts".to_string()]));
}

#[test]
fn script_extensionless_import_prefers_typescript_implementation_over_declaration() {
    let files = [
        ("src/types.d.ts", "export type OldType = string;\n", "export type Value = number;\n"),
        ("src/types.ts", "export const oldValue = 1;\n", "export const Value = 2;\n"),
        (
            "src/importer.ts",
            "export const oldImport = 1;\n",
            "import { Value } from './types';\nexport const result = Value;\n",
        ),
    ];
    let fixture = rust_import_fixture(&files);
    let analysis = analyze(&fixture);
    let imports = import_sources(&analysis, "src/importer.ts");

    assert_eq!(analysis.files.len(), files.len());
    assert!(!imports.is_empty());
    assert_eq!(imports, BTreeSet::from(["src/types.ts".to_string()]));
}

#[test]
fn script_import_resolves_uppercase_extension_to_extensionless_key() {
    let files = [
        ("src/foo.TS", "export const oldValue = 1;\n", "export const value = 2;\n"),
        (
            "src/importer.ts",
            "export const oldImport = 1;\n",
            "import { value } from './foo';\nexport { value };\n",
        ),
    ];
    let fixture = rust_import_fixture(&files);
    let analysis = analyze(&fixture);
    let importers = import_sources(&analysis, "src/importer.ts");

    assert_eq!(analysis.files.len(), files.len());
    assert!(!importers.is_empty());
    assert_eq!(importers, BTreeSet::from(["src/foo.TS".to_string()]));
}

#[test]
fn script_side_effect_import_creates_module_dependency() {
    let files = [
        (SIDE_EFFECT_MODULE_PATH, "export const oldValue = 1;\n", "export const value = 2;\n"),
        (
            SIDE_EFFECT_IMPORTER_PATH,
            "export const oldImport = 1;\n",
            "import './polyfill';\nexport const value = 2;\n",
        ),
    ];
    let fixture = rust_import_fixture(&files);
    let analysis = analyze(&fixture);
    let importers = import_sources(&analysis, SIDE_EFFECT_IMPORTER_PATH);

    assert!(!importers.is_empty());
    assert_eq!(importers, BTreeSet::from([SIDE_EFFECT_MODULE_PATH.to_string()]));
}

#[test]
fn rust_nested_module_declaration_does_not_resolve_to_crate_root() {
    let files = [
        ("crates/a/src/engine.rs", "pub fn old_root() {}\n", "pub fn new_root() {}\n"),
        (
            "crates/a/src/nested/engine.rs",
            "pub fn local_engine() {}\n",
            "pub fn local_engine() {}\n",
        ),
        ("crates/a/src/nested/mod.rs", "pub fn old_nested() {}\n", "mod engine;\n"),
    ];
    let fixture = rust_import_fixture(&files);
    let analysis = analyze(&fixture);
    assert_eq!(analysis.files.len(), NESTED_MODULE_REVIEW_FILE_COUNT);
    assert!(import_sources(&analysis, "crates/a/src/nested/mod.rs").is_empty());
}

#[test]
fn rust_self_and_super_imports_use_the_importing_module() {
    let files = [
        ("crates/a/src/engine.rs", "pub fn old_root() {}\n", "pub fn new_root() {}\n"),
        ("crates/a/src/nested/engine.rs", "pub fn old_nested() {}\n", "pub fn new_nested() {}\n"),
        (
            "crates/a/src/nested/child/engine.rs",
            "pub fn old_child() {}\n",
            "pub fn new_child() {}\n",
        ),
        (
            "crates/a/src/nested/feature/engine.rs",
            "pub fn old_feature() {}\n",
            "pub fn new_feature() {}\n",
        ),
        ("crates/a/src/nested/mod.rs", "pub fn old_mod() {}\n", "use self::engine::new_nested;\n"),
        (
            "crates/a/src/nested/feature.rs",
            "pub fn old_feature_mod() {}\n",
            "use self::engine::new_feature;\n",
        ),
        (
            "crates/a/src/nested/sibling.rs",
            "pub fn old_sibling() {}\n",
            "use super::engine::new_nested;\n",
        ),
        (
            "crates/a/src/nested/child/mod.rs",
            "pub fn old_inner() {}\n",
            "use super::super::engine::new_root;\n",
        ),
    ];
    let fixture = rust_import_fixture(&files);
    let analysis = analyze(&fixture);
    assert_eq!(analysis.files.len(), files.len());
    for (importer, expected) in [
        ("crates/a/src/nested/mod.rs", "crates/a/src/nested/engine.rs"),
        ("crates/a/src/nested/feature.rs", "crates/a/src/nested/feature/engine.rs"),
        ("crates/a/src/nested/sibling.rs", "crates/a/src/nested/engine.rs"),
        ("crates/a/src/nested/child/mod.rs", "crates/a/src/engine.rs"),
    ] {
        assert_eq!(import_sources(&analysis, importer), BTreeSet::from([expected.to_string()]));
    }
}

#[test]
fn rust_inline_module_imports_use_the_enclosing_module() {
    let files = [
        ("src/engine.rs", "pub fn old_root() {}\n", "pub fn new_root() {}\n"),
        ("src/nested/engine.rs", "pub fn old_nested() {}\n", "pub fn new_nested() {}\n"),
        (
            "src/lib.rs",
            "pub fn old_lib() {}\n",
            "mod nested {\n    use self::engine::new_nested;\n}\n",
        ),
    ];
    let fixture = rust_import_fixture(&files);
    let analysis = analyze(&fixture);
    assert_eq!(analysis.files.len(), files.len());
    assert_eq!(
        import_sources(&analysis, "src/lib.rs"),
        BTreeSet::from(["src/nested/engine.rs".to_string()])
    );
}

#[test]
fn rust_inline_module_comments_and_strings_do_not_close_the_scope() {
    for source in [
        "mod nested {\n    // }\n    use self::engine::new_nested;\n}\n",
        "mod nested {\n    /* } */\n    use self::engine::new_nested;\n}\n",
        "mod nested {\n    let text = \"}\";\n    use self::engine::new_nested;\n}\n",
        "mod nested {\n    /* outer /* } */ inner */\n    use self::engine::new_nested;\n}\n",
        "mod nested {\n    let text = r#\"}\"#;\n    use self::engine::new_nested;\n}\n",
    ] {
        let files = [
            ("src/engine.rs", "pub fn old_root() {}\n", "pub fn new_root() {}\n"),
            ("src/nested/engine.rs", "pub fn old_nested() {}\n", "pub fn new_nested() {}\n"),
            ("src/lib.rs", "pub fn old_lib() {}\n", source),
        ];
        let fixture = rust_import_fixture(&files);
        let analysis = analyze(&fixture);
        assert_eq!(analysis.files.len(), files.len());
        assert_eq!(
            import_sources(&analysis, "src/lib.rs"),
            BTreeSet::from(["src/nested/engine.rs".to_string()]),
            "{source}"
        );
    }
}

#[test]
fn rust_inline_module_char_literal_does_not_close_the_scope() {
    let files = [
        ("src/engine.rs", "pub fn old_root() {}\n", "pub fn new_root() {}\n"),
        ("src/nested/engine.rs", "pub fn old_nested() {}\n", "pub fn new_nested() {}\n"),
        (
            "src/lib.rs",
            "pub fn old_lib() {}\n",
            "mod nested {\n    const CLOSE: char = '}';\n    use self::engine::new_nested;\n}\n",
        ),
    ];
    let fixture = rust_import_fixture(&files);
    let analysis = analyze(&fixture);
    assert_eq!(analysis.files.len(), files.len());
    assert_eq!(
        import_sources(&analysis, "src/lib.rs"),
        BTreeSet::from(["src/nested/engine.rs".to_string()])
    );
}

#[test]
fn rust_inline_module_does_not_import_external_file() {
    let files = [
        ("src/nested.rs", "pub fn old_nested() {}\n", "pub fn new_nested() {}\n"),
        ("src/lib.rs", "pub fn old_lib() {}\n", "mod nested { pub fn local() {} }\n"),
    ];
    let fixture = rust_import_fixture(&files);
    let analysis = analyze(&fixture);
    assert_eq!(analysis.files.len(), files.len());
    assert!(import_sources(&analysis, "src/lib.rs").is_empty());
}

#[test]
fn rust_external_module_declaration_skips_comments_before_semicolon() {
    for declaration in ["mod nested /* comment */;\n", "mod nested // c\n;\n"] {
        let files = [
            ("src/nested.rs", "pub fn old_nested() {}\n", "pub fn new_nested() {}\n"),
            ("src/lib.rs", "pub fn old_lib() {}\n", declaration),
        ];
        let fixture = rust_import_fixture(&files);
        let analysis = analyze(&fixture);
        assert_eq!(analysis.files.len(), files.len());
        assert_eq!(
            import_sources(&analysis, "src/lib.rs"),
            BTreeSet::from(["src/nested.rs".to_string()]),
            "{declaration}"
        );
    }
}

#[test]
fn rust_external_module_on_inline_module_line_uses_inner_scope() {
    let files = [
        ("src/child.rs", "pub fn old_root() {}\n", "pub fn new_root() {}\n"),
        ("src/nested/child.rs", "pub fn old_child() {}\n", "pub fn new_child() {}\n"),
        ("src/lib.rs", "pub fn old_lib() {}\n", "mod nested { mod child; }\n"),
    ];
    let fixture = rust_import_fixture(&files);
    let analysis = analyze(&fixture);
    assert_eq!(analysis.files.len(), files.len());
    assert_eq!(
        import_sources(&analysis, "src/lib.rs"),
        BTreeSet::from(["src/nested/child.rs".to_string()])
    );
}

#[test]
fn rust_macro_invocation_does_not_declare_external_module() {
    let files = [
        ("src/nested.rs", "pub fn old_nested() {}\n", "pub fn new_nested() {}\n"),
        ("src/lib.rs", "pub fn old_lib() {}\n", "stringify!(mod nested);\n"),
    ];
    let fixture = rust_import_fixture(&files);
    let analysis = analyze(&fixture);
    assert_eq!(analysis.files.len(), files.len());
    assert!(import_sources(&analysis, "src/lib.rs").is_empty());
}

#[test]
fn rust_macro_invocation_with_later_opening_delimiter_does_not_declare_external_module() {
    let invocations = [
        "stringify!\n{ mod nested; }\n",
        "stringify!\n(mod nested;)\n",
        "stringify!\n[mod nested;]\n",
        "stringify! // body follows\n\n{ mod nested; }\n",
        "stringify! /* body\ncontinues */\n{ mod nested; }\n",
    ];
    for invocation in invocations {
        let files = [
            ("src/nested.rs", "pub fn old_nested() {}\n", "pub fn new_nested() {}\n"),
            ("src/lib.rs", "pub fn old_lib() {}\n", invocation),
        ];
        let fixture = rust_import_fixture(&files);
        let analysis = analyze(&fixture);
        assert_eq!(analysis.files.len(), files.len());
        assert!(analysis.files.len() >= NESTED_MODULE_REVIEW_FILE_COUNT);
        assert!(import_sources(&analysis, "src/lib.rs").is_empty(), "{invocation}");
    }
}

#[test]
fn rust_macro_definition_does_not_declare_external_module() {
    let files = [
        ("src/nested.rs", "pub fn old_nested() {}\n", "pub fn new_nested() {}\n"),
        ("src/lib.rs", "pub fn old_lib() {}\n", "macro_rules! define { () => { mod nested; } }\n"),
    ];
    let fixture = rust_import_fixture(&files);
    let analysis = analyze(&fixture);
    assert_eq!(analysis.files.len(), files.len());
    assert!(import_sources(&analysis, "src/lib.rs").is_empty());
}

#[test]
fn rust_macro_definition_with_later_opening_delimiter_does_not_declare_external_module() {
    let definitions = [
        "macro_rules! define\n{ () => { mod nested; } }\n",
        "macro_rules! define // body follows\n\n{ () => { mod nested; } }\n",
        "macro_rules! define /* body\ncontinues */\n{ () => { mod nested; } }\n",
    ];
    for definition in definitions {
        let files = [
            ("src/nested.rs", "pub fn old_nested() {}\n", "pub fn new_nested() {}\n"),
            ("src/lib.rs", "pub fn old_lib() {}\n", definition),
        ];
        let fixture = rust_import_fixture(&files);
        let analysis = analyze(&fixture);
        assert_eq!(analysis.files.len(), files.len());
        assert!(import_sources(&analysis, "src/lib.rs").is_empty(), "{definition}");
        let nested = file_node(&analysis, "src/nested.rs");
        let root = file_node(&analysis, "src/lib.rs");
        let pair_kinds = analysis
            .relations
            .iter()
            .filter(|relation| {
                (relation.from_node_id == nested && relation.to_node_id == root)
                    || (relation.from_node_id == root && relation.to_node_id == nested)
            })
            .map(|relation| relation.kind)
            .collect::<Vec<_>>();
        assert_eq!(pair_kinds, vec![ReviewRelationKind::SiblingPath], "{definition}");
    }
}

#[test]
fn rust_same_line_nested_inline_module_import_uses_full_scope() {
    let files = [
        ("src/engine.rs", "pub fn old_root() {}\n", "pub fn new_root() {}\n"),
        ("src/outer/engine.rs", "pub fn old_outer() {}\n", "pub fn new_outer() {}\n"),
        ("src/outer/inner/engine.rs", "pub fn old_inner() {}\n", "pub fn new_inner() {}\n"),
        (
            "src/lib.rs",
            "pub fn old_lib() {}\n",
            "mod outer { mod inner { use self::engine::new_inner; } }\n",
        ),
    ];
    let fixture = rust_import_fixture(&files);
    let analysis = analyze(&fixture);
    assert_eq!(analysis.files.len(), files.len());
    assert_eq!(
        import_sources(&analysis, "src/lib.rs"),
        BTreeSet::from(["src/outer/inner/engine.rs".to_string()])
    );
}

#[test]
fn rust_external_modules_on_one_line_are_all_recorded() {
    let files = [
        ("src/a.rs", "pub fn old_a() {}\n", "pub fn new_a() {}\n"),
        ("src/b.rs", "pub fn old_b() {}\n", "pub fn new_b() {}\n"),
        ("src/lib.rs", "pub fn old_lib() {}\n", "mod a; mod b;\n"),
    ];
    let fixture = rust_import_fixture(&files);
    let analysis = analyze(&fixture);
    assert_eq!(analysis.files.len(), files.len());
    assert_eq!(
        import_sources(&analysis, "src/lib.rs"),
        BTreeSet::from(["src/a.rs".to_string(), "src/b.rs".to_string()])
    );
}

#[test]
fn rust_inline_module_visibility_keeps_import_in_the_module() {
    for visibility in ["pub", "pub(crate)", "pub(super)", "pub(in crate::outer)"] {
        for same_line in [false, true] {
            let source = if same_line {
                format!("{visibility} mod nested {{ use self::engine::new_nested; }}\n")
            } else {
                format!("{visibility} mod nested {{\n    use self::engine::new_nested;\n}}\n")
            };
            let files = [
                ("src/engine.rs", "pub fn old_root() {}\n", "pub fn new_root() {}\n"),
                ("src/nested/engine.rs", "pub fn old_nested() {}\n", "pub fn new_nested() {}\n"),
                ("src/lib.rs", "pub fn old_lib() {}\n", source.as_str()),
            ];
            let fixture = rust_import_fixture(&files);
            let analysis = analyze(&fixture);
            assert_eq!(analysis.files.len(), files.len());
            assert_eq!(
                import_sources(&analysis, "src/lib.rs"),
                BTreeSet::from(["src/nested/engine.rs".to_string()]),
                "{source}"
            );
        }
    }
}

#[test]
fn rust_inline_module_import_on_the_declaration_line_uses_that_module() {
    let files = [
        ("src/engine.rs", "pub fn old_root() {}\n", "pub fn new_root() {}\n"),
        ("src/nested/engine.rs", "pub fn old_nested() {}\n", "pub fn new_nested() {}\n"),
        ("src/lib.rs", "pub fn old_lib() {}\n", "mod nested { use self::engine::new_nested; }\n"),
    ];
    let fixture = rust_import_fixture(&files);
    let analysis = analyze(&fixture);
    assert_eq!(analysis.files.len(), files.len());
    assert_eq!(
        import_sources(&analysis, "src/lib.rs"),
        BTreeSet::from(["src/nested/engine.rs".to_string()])
    );
}

#[test]
fn rust_inline_module_super_import_uses_the_parent_module() {
    let files = [
        ("src/engine.rs", "pub fn old_root() {}\n", "pub fn new_root() {}\n"),
        ("src/nested/engine.rs", "pub fn old_nested() {}\n", "pub fn new_nested() {}\n"),
        (
            "src/lib.rs",
            "pub fn old_lib() {}\n",
            "mod nested {\n    mod child {\n        use super::engine::new_nested;\n    }\n}\n",
        ),
    ];
    let fixture = rust_import_fixture(&files);
    let analysis = analyze(&fixture);
    assert_eq!(analysis.files.len(), files.len());
    assert_eq!(
        import_sources(&analysis, "src/lib.rs"),
        BTreeSet::from(["src/nested/engine.rs".to_string()])
    );
}

#[test]
fn rust_binary_crate_imports_use_the_binary_source_root() {
    let files = [
        ("src/engine.rs", "pub fn old_lib() {}\n", "pub fn new_lib() {}\n"),
        ("src/bin/tool/engine.rs", "pub fn old_tool() {}\n", "pub fn new_tool() {}\n"),
        ("src/bin/tool.rs", "fn old_main() {}\n", "use crate::engine::new_tool;\n"),
        ("src/bin/other/engine.rs", "pub fn old_other() {}\n", "pub fn new_other() {}\n"),
        ("src/bin/other/main.rs", "fn old_main() {}\n", "use crate::engine::new_other;\n"),
    ];
    let fixture = rust_import_fixture(&files);
    let analysis = analyze(&fixture);
    assert_eq!(analysis.files.len(), files.len());
    for (importer, expected) in [
        ("src/bin/tool.rs", "src/bin/tool/engine.rs"),
        ("src/bin/other/main.rs", "src/bin/other/engine.rs"),
    ] {
        assert_eq!(import_sources(&analysis, importer), BTreeSet::from([expected.to_string()]));
    }
}

#[test]
fn deleted_symbols_do_not_create_current_definition_use_relations() {
    let fixture = deleted_symbol_fixture();
    let analysis = analyze(&fixture);
    let current_relations = analysis
        .relations
        .iter()
        .filter(|relation| relation.kind == ReviewRelationKind::SymbolDefUse)
        .collect::<Vec<_>>();
    assert_eq!(current_relations.len(), EXPECTED_CURRENT_SYMBOL_RELATIONS);
    assert!(current_relations.iter().all(|relation| {
        matches!(
            &relation.evidence,
            ReviewRelationEvidence::SharedSymbol { symbol } if symbol == SURVIVING_SYMBOL
        )
    }));
    assert!(current_relations.iter().all(|relation| {
        relation.from_node_id != file_node(&analysis, REMOVED_DEFINITION_PATH)
            && relation.to_node_id != file_node(&analysis, REMOVED_CALL_PATH)
    }));
    assert!(current_relations.iter().any(|relation| {
        relation.from_node_id == file_node(&analysis, NEW_DEFINITION_PATH)
            && relation.to_node_id == file_node(&analysis, NEW_CALLER_PATH)
    }));
    assert!(current_relations.iter().all(|relation| {
        !matches!(
            &relation.evidence,
            ReviewRelationEvidence::SharedSymbol { symbol } if symbol == REMOVED_SYMBOL
        )
    }));
}

#[test]
fn roles_follow_the_surviving_relation_set() {
    let fixture = fixture();
    let analysis = analyze(&fixture);
    assert_eq!(analysis.files.len(), FIXTURE_FILE_COUNT);
    let expected = [
        (ENGINE_PATH, ReviewRole::Contract),
        (CALLER_ONE_PATH, ReviewRole::Caller),
        (CALLER_TWO_PATH, ReviewRole::Caller),
        (TEST_PATH, ReviewRole::Test),
        (DOCS_PATH, ReviewRole::Isolated),
    ];
    assert_eq!(expected.len(), FIXTURE_FILE_COUNT);
    for (path, role) in expected {
        assert_eq!(file_of(&analysis, path).ranking.role, role, "unexpected role for {path}");
    }
}

fn sibling_only_sources(head: bool) -> Vec<(&'static str, String)> {
    let alpha = match head {
        true => "let solo_alpha = 2;\n",
        false => "let solo_alpha = 1;\n",
    };
    let beta = match head {
        true => "let solo_beta = 3;\n",
        false => "let solo_beta = 1;\n",
    };
    vec![(SIBLING_ALPHA_PATH, alpha.to_string()), (SIBLING_BETA_PATH, beta.to_string())]
}

fn sibling_only_fixture() -> Fixture {
    let directory = tempfile::tempdir().expect("create fixture directory");
    let repository = Repository::init(directory.path()).expect("initialize fixture repository");
    write_files(directory.path(), &sibling_only_sources(false));
    let base_oid = commit(&repository, "base");
    write_files(directory.path(), &sibling_only_sources(true));
    let head_oid = commit(&repository, "head");
    let files = sibling_only_sources(true)
        .iter()
        .enumerate()
        .map(|(index, (path, _))| ReviewInventoryFile {
            id: format!("file-{:04}", index + 1),
            path: (*path).to_string(),
            previous_path: None,
            line_coverage: ReviewFileLineCoverage::Complete,
        })
        .collect::<Vec<_>>();
    Fixture {
        directory,
        inventory: ReviewAnalysisInventory {
            scope: ReviewAnalysisScope {
                provider_kind: ProviderKind::GitHub,
                provider_account_id: "account-1".to_string(),
                provider_repository_id: REPOSITORY_ID.to_string(),
                pull_request_id: "pull-request-1".to_string(),
                base_oid,
                head_oid,
            },
            completeness: ReviewInventoryCompleteness::Complete,
            files,
        },
    }
}

#[test]
fn hotspot_file_precedes_tied_unrelated_file_in_review_order() {
    let first = "docs/alpha.md";
    let second = "notes/beta.md";
    let fixture = dynamic_fixture(
        &[(first.to_owned(), "before\n".to_owned()), (second.to_owned(), "before\n".to_owned())],
        &[(first.to_owned(), "after\n".to_owned()), (second.to_owned(), "after\n".to_owned())],
    );
    let baseline = analyze(&fixture);
    assert!(baseline.files.len() >= 2);
    assert!(
        file_of(&baseline, first).ranking.order_rank
            < file_of(&baseline, second).ranking.order_rank
    );
    let mut hotspots = BTreeMap::new();
    hotspots.insert(second.to_owned(), 3);
    let (analysis, _) = analyze_pull_request_with_rules_and_hotspots(
        &repository_path(&fixture),
        &fixture.inventory,
        ReviewOrderRuleInput {
            table: &ReviewOrderRuleTable::default(),
            source: &ReviewOrderRuleSource::Global,
        },
        &ReviewHotspotInput::Available(hotspots),
        local_evidence(&fixture),
        ReviewAnalysisCallbacks {
            progress: &mut |_, _, _, _| Ok(()),
            begin: &mut |_| Ok("generation".to_owned()),
            publish: &mut |_| Ok(()),
        },
    )
    .expect("hotspot review analysis");
    assert!(analysis.files.len() >= 2);
    assert!(
        file_of(&analysis, second).ranking.order_rank
            < file_of(&analysis, first).ranking.order_rank
    );
}

#[test]
fn unavailable_hotspot_history_is_recorded_before_review_publication() {
    let fixture = fixture();
    let mut published_summary = None;
    let (analysis, _) = analyze_pull_request_with_rules_and_hotspots(
        &repository_path(&fixture),
        &fixture.inventory,
        ReviewOrderRuleInput {
            table: &ReviewOrderRuleTable::default(),
            source: &ReviewOrderRuleSource::Global,
        },
        &ReviewHotspotInput::Unavailable { reason: "broken unrelated ref".to_owned() },
        local_evidence(&fixture),
        ReviewAnalysisCallbacks {
            progress: &mut |_, _, _, _| Ok(()),
            begin: &mut |partition| {
                published_summary = Some(partition.summary.clone());
                Ok("generation".to_owned())
            },
            publish: &mut |_| Ok(()),
        },
    )
    .expect("review without hotspot history");
    assert!(analysis.files.len() >= 2);
    assert!(analysis.summary.contains("Hotspot history unavailable: broken unrelated ref"));
    assert_eq!(published_summary, Some(analysis.summary));
}

#[test]
fn hotspot_analysis_callbacks_report_progress_and_publish() {
    let fixture = fixture();
    let mut progress_calls = 0;
    let mut begin_calls = 0;
    let mut publish_calls = 0;
    let (analysis, _) = analyze_pull_request_with_rules_and_hotspots(
        &repository_path(&fixture),
        &fixture.inventory,
        ReviewOrderRuleInput {
            table: &ReviewOrderRuleTable::default(),
            source: &ReviewOrderRuleSource::Global,
        },
        &ReviewHotspotInput::Available(BTreeMap::new()),
        local_evidence(&fixture),
        ReviewAnalysisCallbacks {
            progress: &mut |_, _, _, _| {
                progress_calls += 1;
                Ok(())
            },
            begin: &mut |_| {
                begin_calls += 1;
                Ok("generation".to_owned())
            },
            publish: &mut |_| {
                publish_calls += 1;
                Ok(())
            },
        },
    )
    .expect("analysis callbacks");
    assert!(!analysis.files.is_empty());
    assert!(progress_calls >= analysis.files.len());
    assert_eq!(begin_calls, 1);
    assert!(publish_calls > 0);
}

#[test]
fn sibling_path_fallback_does_not_confer_contract_or_caller_role() {
    let fixture = sibling_only_fixture();
    let analysis = analyze(&fixture);
    assert_eq!(analysis.files.len(), 2);
    let relation_kinds =
        analysis.relations.iter().map(|relation| relation.kind).collect::<Vec<_>>();
    assert_eq!(relation_kinds, vec![ReviewRelationKind::SiblingPath]);
    for path in [SIBLING_ALPHA_PATH, SIBLING_BETA_PATH] {
        let role = file_of(&analysis, path).ranking.role;
        assert_eq!(role, ReviewRole::Isolated, "unexpected role for {path}");
    }
}

#[test]
fn stack_grouping_separates_the_related_component_from_singletons() {
    let fixture = fixture();
    let analysis = analyze(&fixture);
    assert_eq!(analysis.stacks.len(), EXPECTED_STACK_COUNT);

    let related = stack_of(&analysis, ENGINE_PATH);
    assert_eq!(related.file_ids.len(), EXPECTED_RELATED_FILE_COUNT);
    assert_eq!(
        related.title,
        format!("{SHARED_SYMBOL} and its {SHARED_SYMBOL_DEPENDENTS} consumers")
    );
    match related.cohesion {
        ReviewStackCohesion::RelationComponent { relation_count } => assert_eq!(
            usize::try_from(relation_count).expect("relation count fits"),
            EXPECTED_FILE_RELATION_COUNT
        ),
        _ => panic!("the related stack is not a relation component"),
    }

    let unrelated = stack_of(&analysis, DOCS_PATH);
    assert_eq!(unrelated.id, UNRELATED_STACK_ID);
    assert_eq!(unrelated.title, UNRELATED_STACK_TITLE);
    assert_eq!(unrelated.cohesion, ReviewStackCohesion::Unrelated);
    assert_eq!(unrelated.file_ids, vec![file_id(&analysis, DOCS_PATH)]);
    assert_eq!(
        analysis.stacks.last().map(|stack| stack.id.as_str()),
        Some(UNRELATED_STACK_ID),
        "the unrelated stack is not last"
    );
}

#[test]
fn escaped_quotes_do_not_create_symbol_relations() {
    let fixture = escaped_string_fixture();
    let analysis = analyze(&fixture);
    let caller = file_node(&analysis, ESCAPED_STRING_CALLER_PATH);
    let definition = file_node(&analysis, ESCAPED_STRING_DEFINITION_PATH);
    let symbol_relations = analysis
        .relations
        .iter()
        .filter(|relation| {
            relation.kind == ReviewRelationKind::SymbolDefUse
                && relation.from_node_id == definition
                && relation.to_node_id == caller
        })
        .count();

    assert!(analysis.files.len() >= 2);
    assert_eq!(symbol_relations, 0);
}

#[test]
fn template_interpolations_create_symbol_relations_without_template_text() {
    let fixture = dynamic_fixture(
        &[
            (TEMPLATE_CALLER_PATH.to_string(), "const message = `plain text`;\n".to_string()),
            (
                TEMPLATE_DEFINITION_PATH.to_string(),
                format!("pub fn {TEMPLATE_SYMBOL}() {{ let value = 0; }}\n"),
            ),
            (
                TEMPLATE_TEXT_DEFINITION_PATH.to_string(),
                format!("pub fn {TEMPLATE_TEXT_SYMBOL}() {{ let value = 0; }}\n"),
            ),
        ],
        &[
            (
                TEMPLATE_CALLER_PATH.to_string(),
                format!(
                    "const message = `ignored {TEMPLATE_TEXT_SYMBOL} ${{{TEMPLATE_SYMBOL}()}}`;\n"
                ),
            ),
            (
                TEMPLATE_DEFINITION_PATH.to_string(),
                format!("pub fn {TEMPLATE_SYMBOL}() {{ let value = 1; }}\n"),
            ),
            (
                TEMPLATE_TEXT_DEFINITION_PATH.to_string(),
                format!("pub fn {TEMPLATE_TEXT_SYMBOL}() {{ let value = 1; }}\n"),
            ),
        ],
    );
    let analysis = analyze(&fixture);
    let caller = file_node(&analysis, TEMPLATE_CALLER_PATH);
    let template_definition = file_node(&analysis, TEMPLATE_DEFINITION_PATH);
    let template_text_definition = file_node(&analysis, TEMPLATE_TEXT_DEFINITION_PATH);
    let symbol_relations = analysis
        .relations
        .iter()
        .filter(|relation| relation.kind == ReviewRelationKind::SymbolDefUse)
        .collect::<Vec<_>>();
    let interpolation_relation_count = symbol_relations
        .iter()
        .filter(|relation| {
            relation.from_node_id == template_definition && relation.to_node_id == caller
        })
        .count();
    let template_text_relation_count = symbol_relations
        .iter()
        .filter(|relation| {
            relation.from_node_id == template_text_definition && relation.to_node_id == caller
        })
        .count();

    assert!(fixture.inventory.files.len() >= 2);
    assert_eq!(analysis.files.len(), fixture.inventory.files.len());
    assert!(!symbol_relations.is_empty());
    assert_eq!(interpolation_relation_count, 1);
    assert_eq!(template_text_relation_count, 0);
}

#[test]
fn nested_template_text_is_excluded_while_parent_expression_continues() {
    let fixture = dynamic_fixture(
        &[
            (
                NESTED_TEMPLATE_CALLER_PATH.to_string(),
                "const message = `plain text`;\n".to_string(),
            ),
            (
                NESTED_TEMPLATE_TEXT_PATH.to_string(),
                format!("pub fn {NESTED_TEMPLATE_TEXT_SYMBOL}() {{ let value = 0; }}\n"),
            ),
            (
                NESTED_TEMPLATE_EXPRESSION_PATH.to_string(),
                format!("pub fn {NESTED_TEMPLATE_EXPRESSION_SYMBOL}() {{ let value = 0; }}\n"),
            ),
        ],
        &[
            (
                NESTED_TEMPLATE_CALLER_PATH.to_string(),
                "const message = `${foo ? `bar` : qux}`;\n".to_string(),
            ),
            (
                NESTED_TEMPLATE_TEXT_PATH.to_string(),
                format!("pub fn {NESTED_TEMPLATE_TEXT_SYMBOL}() {{ let value = 1; }}\n"),
            ),
            (
                NESTED_TEMPLATE_EXPRESSION_PATH.to_string(),
                format!("pub fn {NESTED_TEMPLATE_EXPRESSION_SYMBOL}() {{ let value = 1; }}\n"),
            ),
        ],
    );
    let analysis = analyze(&fixture);
    let caller = file_node(&analysis, NESTED_TEMPLATE_CALLER_PATH);
    let text_definition = file_node(&analysis, NESTED_TEMPLATE_TEXT_PATH);
    let expression_definition = file_node(&analysis, NESTED_TEMPLATE_EXPRESSION_PATH);
    let symbol_relations = analysis
        .relations
        .iter()
        .filter(|relation| relation.kind == ReviewRelationKind::SymbolDefUse)
        .collect::<Vec<_>>();
    let text_relation_count = symbol_relations
        .iter()
        .filter(|relation| {
            relation.from_node_id == text_definition && relation.to_node_id == caller
        })
        .count();
    let expression_relation_count = symbol_relations
        .iter()
        .filter(|relation| {
            relation.from_node_id == expression_definition && relation.to_node_id == caller
        })
        .count();

    assert!(analysis.files.len() >= 3);
    assert_eq!(text_relation_count, 0);
    assert_eq!(expression_relation_count, 1);
}

#[test]
fn stack_splitting_moves_undersized_chunks_to_unrelated() {
    let fixture = oversized_related_fixture();
    let rules = rules_with(
        ReviewOrderRuleTable {
            maximum_stack_files: OVERSIZED_RELATED_COMPONENT_MAXIMUM,
            maximum_symbol_fanout: u32::try_from(OVERSIZED_RELATED_COMPONENT_FILES)
                .expect("related component size fits"),
            ..Default::default()
        },
        Vec::new(),
    );
    let analysis = analyze_with(&fixture, &rules);
    let related_stacks = analysis
        .stacks
        .iter()
        .filter(|stack| stack.cohesion != ReviewStackCohesion::Unrelated)
        .collect::<Vec<_>>();
    let undersized_related_stacks = related_stacks
        .iter()
        .filter(|stack| {
            u32::try_from(stack.file_ids.len())
                .is_ok_and(|size| size < rules.global.minimum_stack_files)
        })
        .count();

    assert!(analysis.files.len() >= OVERSIZED_RELATED_COMPONENT_FILES);
    assert!(related_stacks.len() >= EXPECTED_RELATED_STACK_FLOOR);
    assert_eq!(undersized_related_stacks, 0);
}

#[test]
fn dependency_order_places_the_definition_before_its_consumers() {
    let fixture = fixture();
    let analysis = analyze(&fixture);
    let related = stack_of(&analysis, ENGINE_PATH);
    assert_eq!(
        related.file_ids,
        vec![
            file_id(&analysis, ENGINE_PATH),
            file_id(&analysis, CALLER_ONE_PATH),
            file_id(&analysis, CALLER_TWO_PATH),
            file_id(&analysis, TEST_PATH),
        ]
    );

    let expected = [
        (
            ENGINE_PATH,
            0u32,
            ReviewOrderReason::DefinesSharedSymbol {
                symbol: SHARED_SYMBOL.to_string(),
                dependent_count: SHARED_SYMBOL_DEPENDENTS,
            },
        ),
        (
            CALLER_ONE_PATH,
            1,
            ReviewOrderReason::FollowsDependency {
                relation_kind: ReviewRelationKind::SymbolDefUse,
                node_id: file_node(&analysis, ENGINE_PATH),
            },
        ),
        (
            CALLER_TWO_PATH,
            2,
            ReviewOrderReason::FollowsDependency {
                relation_kind: ReviewRelationKind::SymbolDefUse,
                node_id: file_node(&analysis, ENGINE_PATH),
            },
        ),
        (
            TEST_PATH,
            3,
            ReviewOrderReason::FollowsDependency {
                relation_kind: ReviewRelationKind::TestSubject,
                node_id: file_node(&analysis, ENGINE_PATH),
            },
        ),
        (DOCS_PATH, 0, ReviewOrderReason::NoRelationEvidence),
    ];
    assert_eq!(expected.len(), FIXTURE_FILE_COUNT);
    for (path, rank, reason) in expected {
        let ranking = &file_of(&analysis, path).ranking;
        assert_eq!(ranking.order_rank, rank, "unexpected rank for {path}");
        assert_eq!(ranking.order_reason, reason, "unexpected reason for {path}");
    }

    let tree = analysis
        .file_tree
        .iter()
        .find(|entry| entry.stack_id == related.id)
        .expect("the related stack has a tree");
    assert_eq!(tree.tree.branches.len(), EXPECTED_RELATED_FILE_COUNT - 1);
    let engine_id = file_id(&analysis, ENGINE_PATH);
    for branch in &tree.tree.branches {
        assert_eq!(branch.parent_id, engine_id, "a branch does not root at the definition");
    }
}

#[test]
fn review_order_diverges_from_hunk_order_inside_a_file() {
    let fixture = fixture();
    let analysis = analyze(&fixture);
    let sections = file_of(&analysis, ENGINE_PATH)
        .section_tree
        .as_ref()
        .expect("the engine has a section tree");
    assert_eq!(sections.sections.len(), ENGINE_SECTION_COUNT);
    assert_ne!(sections.sections[0].id, sections.sections[1].id);
    assert!(sections.sections.iter().all(|section| section.id.starts_with("section-")));
    assert_eq!(
        sections.sections.iter().map(|section| section.ranking.order_rank).collect::<Vec<_>>(),
        vec![1, 0],
        "review order does not diverge from hunk order"
    );
    assert_eq!(sections.branches.len(), ENGINE_SECTION_COUNT - 1);
    let branch = sections.branches.first().expect("the engine section tree has a branch");
    assert_eq!(branch.parent_id, sections.sections[1].id);
    assert_eq!(branch.child_id, sections.sections[0].id);
}

#[test]
fn section_identity_survives_head_moves_and_content_anchor_detects_changed_lines() {
    let mut fixture = fixture();
    let first = analyze(&fixture);
    let first_sections =
        &file_of(&first, ENGINE_PATH).section_tree.as_ref().expect("engine sections").sections;
    assert!(first_sections.len() >= ENGINE_SECTION_COUNT);
    fixture
        .inventory
        .files
        .iter_mut()
        .find(|file| file.path == ENGINE_PATH)
        .expect("engine inventory file")
        .id = "file-moved".to_owned();
    fs::write(fixture.directory.path().join(DOCS_PATH), "Later release note.\n")
        .expect("update unrelated file");
    let repository = Repository::open(fixture.directory.path()).expect("open fixture");
    fixture.inventory.scope.head_oid = commit(&repository, "unrelated head move");
    let unchanged = analyze(&fixture);
    let unchanged_sections = &file_of(&unchanged, ENGINE_PATH)
        .section_tree
        .as_ref()
        .expect("unchanged engine sections")
        .sections;
    assert_eq!(unchanged_sections.len(), first_sections.len());
    for (before, after) in first_sections.iter().zip(unchanged_sections) {
        assert_eq!(before.id, after.id);
        assert_eq!(before.content_anchor, after.content_anchor);
    }
    fs::write(
        fixture.directory.path().join(ENGINE_PATH),
        engine_source(
            "pub fn describe_total() -> u32 { 2 }",
            "pub fn compute_total(count: u32) -> u32 { count }",
        ),
    )
    .expect("update reviewed section");
    fixture.inventory.scope.head_oid = commit(&repository, "changed reviewed section");
    let changed = analyze(&fixture);
    let changed_sections = &file_of(&changed, ENGINE_PATH)
        .section_tree
        .as_ref()
        .expect("changed engine sections")
        .sections;
    assert_eq!(changed_sections.len(), first_sections.len());
    assert_eq!(changed_sections[0].id, first_sections[0].id);
    assert_ne!(changed_sections[0].content_anchor, first_sections[0].content_anchor);
    assert_eq!(changed_sections[1].id, first_sections[1].id);
    assert_eq!(changed_sections[1].content_anchor, first_sections[1].content_anchor);
}

#[test]
fn python_indentation_changes_are_runtime_changes() {
    let fixture = dynamic_fixture(
        &[("src/task.py".to_owned(), "if ready:\n    emit()\nfinish()\n".to_owned())],
        &[("src/task.py".to_owned(), "if ready:\n    emit()\n    finish()\n".to_owned())],
    );
    let analysis = analyze(&fixture);
    let file = file_of(&analysis, "src/task.py");
    let sections = &file.section_tree.as_ref().expect("Python section tree").sections;
    assert!(!sections.is_empty());
    assert_eq!(file.change_kind, ReviewChangeKind::Runtime);
    assert_eq!(sections[0].change_kind, ReviewChangeKind::Runtime);
}

#[test]
fn validation_rejects_a_forged_section_content_anchor() {
    let fixture = fixture();
    let mut analysis = analyze(&fixture);
    let sections = analysis
        .files
        .iter_mut()
        .find_map(|file| file.section_tree.as_mut())
        .expect("fixture has a section tree");
    assert!(!sections.sections.is_empty());
    let content_anchor = &mut sections.sections[0].content_anchor;
    assert_eq!(content_anchor.len(), 64);
    assert!(content_anchor.chars().all(|character| character.is_ascii_hexdigit()));
    let replacement = if content_anchor.starts_with('0') { '1' } else { '0' };
    content_anchor.replace_range(..1, &replacement.to_string());
    assert!(
        validate_review_analysis(&repository_path(&fixture), &analysis, &fixture.inventory)
            .is_err()
    );
}

#[test]
fn contract_explanation_excludes_unrelated_sibling_edges() {
    const SOURCE: &str = "src/api.rs";
    let fixture = rust_import_fixture(&[
        (SOURCE, "pub fn old_item() {}\n", "pub fn new_item() {}\n"),
        (
            "src/consumer.rs",
            "pub fn run() {}\n",
            "use crate::api::new_item;\npub fn run() { new_item(); }\n",
        ),
        ("src/unrelated.rs", "pub fn before() {}\n", "pub fn after() {}\n"),
    ]);
    let analysis = analyze(&fixture);
    let source = file_node(&analysis, SOURCE);
    let outgoing = analysis.relations.iter().filter(|relation| relation.from_node_id == source);
    let real_count = outgoing
        .clone()
        .filter(|relation| relation.kind != ReviewRelationKind::SiblingPath)
        .count();
    let sibling_count =
        outgoing.filter(|relation| relation.kind == ReviewRelationKind::SiblingPath).count();
    assert!(real_count >= 1);
    assert!(sibling_count >= 1);
    assert_eq!(file_of(&analysis, SOURCE).ranking.role, ReviewRole::Contract);
    assert_eq!(
        file_of(&analysis, SOURCE).explanation,
        format!("Read api.rs first: {real_count} changed hunks depend on it.")
    );
}

#[test]
fn caller_explanation_excludes_unrelated_sibling_edges() {
    const CALLER: &str = "src/bconsumer.rs";
    let fixture = rust_import_fixture(&[
        (CALLER, "pub fn run() {}\n", "use crate::zapi::new_item;\npub fn run() { new_item(); }\n"),
        ("src/zapi.rs", "pub fn old_item() {}\n", "pub fn new_item() {}\n"),
        ("src/aunrelated.rs", "pub fn before() {}\n", "pub fn after() {}\n"),
    ]);
    let analysis = analyze(&fixture);
    let caller = file_node(&analysis, CALLER);
    let incoming = analysis.relations.iter().filter(|relation| relation.to_node_id == caller);
    let real_count = incoming
        .clone()
        .filter(|relation| relation.kind != ReviewRelationKind::SiblingPath)
        .count();
    let sibling_count =
        incoming.filter(|relation| relation.kind == ReviewRelationKind::SiblingPath).count();
    assert!(real_count >= 1);
    assert!(sibling_count >= 1);
    assert_eq!(file_of(&analysis, CALLER).ranking.role, ReviewRole::Caller);
    let noun = if real_count == 1 { "hunk" } else { "hunks" };
    assert_eq!(
        file_of(&analysis, CALLER).explanation,
        format!("bconsumer.rs follows {real_count} changed {noun} it depends on.")
    );
}

#[test]
fn titles_and_explanations_name_the_relation_that_placed_each_node() {
    let fixture = fixture();
    let analysis = analyze(&fixture);
    let titles = [
        (ENGINE_PATH, vec![None, Some(defines_title())]),
        (CALLER_ONE_PATH, vec![Some(calls_title())]),
        (CALLER_TWO_PATH, vec![Some(calls_title())]),
        (TEST_PATH, vec![None]),
        (DOCS_PATH, vec![None]),
    ];
    assert_eq!(titles.len(), FIXTURE_FILE_COUNT);
    let mut population = 0usize;
    let mut specific = 0usize;
    for (path, expected) in titles {
        let observed = section_titles(&analysis, path);
        assert_eq!(observed.len(), expected.len(), "unexpected section count for {path}");
        for (title, expectation) in observed.iter().zip(expected) {
            population += 1;
            match expectation {
                Some(expectation) => {
                    assert_eq!(*title, expectation, "unexpected section title for {path}");
                    specific += 1;
                }
                None => assert!(
                    title.starts_with('+'),
                    "an unrelated section did not fall back to a line summary"
                ),
            }
        }
    }
    assert_eq!(population, EXPECTED_SECTION_COUNT);
    assert_eq!(specific, SPECIFIC_SECTION_TITLES);

    assert_eq!(
        file_of(&analysis, ENGINE_PATH).explanation,
        format!("Read engine.rs first: {ENGINE_OUTGOING_RELATIONS} changed hunks depend on it.")
    );
    assert_eq!(
        file_of(&analysis, DOCS_PATH).explanation,
        "notes.md has no relation to the rest of the change (2 lines)."
    );
    assert_eq!(
        file_of(&analysis, TEST_PATH).explanation,
        "engine.rs states the expected behavior of the change."
    );
}

#[test]
fn score_breakdowns_are_canonical_and_sum_to_the_score() {
    let fixture = fixture();
    let analysis = analyze(&fixture);
    let mut population = 0usize;
    for file in &analysis.files {
        population += 1;
        assert_eq!(file.ranking.score_breakdown.len(), REVIEW_SIGNAL_COUNT);
        let mut total = 0i64;
        for (component, signal) in file.ranking.score_breakdown.iter().zip(REVIEW_SIGNALS) {
            assert_eq!(component.signal, signal, "score breakdown is not canonical");
            match component.value {
                ReviewSignalValue::Available { raw_value } => {
                    assert!((0..=signal.maximum_raw_value()).contains(&raw_value));
                    assert_eq!(component.contribution, raw_value * component.weight);
                }
                ReviewSignalValue::Unavailable => assert_eq!(component.contribution, 0),
            }
            total += component.contribution;
        }
        assert_eq!(total, file.ranking.score, "score does not match its breakdown");
    }
    assert_eq!(population, FIXTURE_FILE_COUNT);
}

#[test]
fn analysis_is_deterministic_across_runs_and_inventory_order() {
    let fixture = fixture();
    let first = analyze(&fixture);
    let second = analyze(&fixture);
    assert_eq!(first, second, "two runs over one input disagree");
    assert_eq!(first.files.len(), FIXTURE_FILE_COUNT);
    assert_eq!(first.relations.len(), EXPECTED_RELATION_COUNT);

    let mut reversed = fixture.inventory.clone();
    reversed.files.reverse();
    assert_eq!(reversed.files.len(), FIXTURE_FILE_COUNT);
    assert_ne!(reversed.files, fixture.inventory.files);
    let shuffled = analyze_pull_request(&repository_path(&fixture), &reversed)
        .expect("analyze the reordered inventory");
    assert_eq!(first, shuffled, "inventory order changed the analysis");

    validate_review_analysis(&repository_path(&fixture), &first, &fixture.inventory)
        .expect("the analysis validates against its inventory");
}

#[test]
fn a_repository_override_replaces_the_global_table() {
    let fixture = fixture();
    let global_only = rules_with(split_stack_table(), Vec::new());
    let split = analyze_with(&fixture, &global_only);
    assert_eq!(split.stacks.len(), SPLIT_STACK_COUNT);

    let overridden = rules_with(
        split_stack_table(),
        vec![ReviewOrderRuleOverride {
            repository_remote_id: REPOSITORY_ID.to_string(),
            table: ReviewOrderRuleTable::default(),
        }],
    );
    let restored = analyze_with(&fixture, &overridden);
    assert_eq!(restored.stacks.len(), EXPECTED_STACK_COUNT);
    assert_eq!(
        overridden.resolve(REPOSITORY_ID).0.digest(),
        ReviewOrderRuleTable::default().digest(),
        "the override did not replace the global table"
    );

    let other_repository = rules_with(
        split_stack_table(),
        vec![ReviewOrderRuleOverride {
            repository_remote_id: OTHER_REPOSITORY_ID.to_string(),
            table: ReviewOrderRuleTable::default(),
        }],
    );
    let unaffected = analyze_with(&fixture, &other_repository);
    assert_eq!(unaffected.stacks.len(), SPLIT_STACK_COUNT);
    assert_eq!(unaffected.stacks, split.stacks);
    assert_eq!(
        other_repository.resolve(REPOSITORY_ID).0.digest(),
        split_stack_table().digest(),
        "an override for another repository displaced the global table"
    );
}

#[test]
fn the_symbol_fanout_cap_drops_over_shared_symbols() {
    let fixture = fixture();
    let capped = rules_with(
        ReviewOrderRuleTable { maximum_symbol_fanout: SINGLE_FANOUT, ..Default::default() },
        Vec::new(),
    );
    let analysis = analyze_with(&fixture, &capped);
    assert!(!analysis.relations.is_empty(), "the capped analysis produced no relations");
    assert!(analysis.relations.len() < EXPECTED_RELATION_COUNT, "the fanout cap dropped nothing");
    assert!(
        !analysis
            .relations
            .iter()
            .any(|relation| relation.kind == ReviewRelationKind::SymbolDefUse),
        "an over-shared symbol survived the fanout cap"
    );
    assert!(
        analysis.relations.iter().any(|relation| relation.kind == ReviewRelationKind::ModuleImport),
        "the fanout cap removed unrelated relation kinds"
    );
}

#[test]
fn a_rejection_names_the_table_it_came_from() {
    let fixture = fixture();
    let path = repository_path(&fixture);
    let rejected_table =
        ReviewOrderRuleTable { maximum_symbol_fanout: REJECTED_FANOUT, ..Default::default() };

    let invalid_global = rules_with(rejected_table.clone(), Vec::new());
    let (global_table, global_source) = invalid_global.resolve(REPOSITORY_ID);
    match analyze_pull_request_with_rules(&path, &fixture.inventory, global_table, &global_source) {
        Err(Error::ReviewOrderRules { table_source, reason }) => {
            assert_eq!(table_source, ReviewOrderRuleSource::Global);
            assert_eq!(
                reason,
                ReviewOrderRulesRejection::SymbolFanoutOutOfRange { maximum: REJECTED_FANOUT }
            );
        }
        other => panic!("an invalid global table was not rejected as global: {other:?}"),
    }

    let invalid_override = rules_with(
        ReviewOrderRuleTable::default(),
        vec![ReviewOrderRuleOverride {
            repository_remote_id: REPOSITORY_ID.to_string(),
            table: rejected_table,
        }],
    );
    let (override_table, override_source) = invalid_override.resolve(REPOSITORY_ID);
    match analyze_pull_request_with_rules(
        &path,
        &fixture.inventory,
        override_table,
        &override_source,
    ) {
        Err(Error::ReviewOrderRules { table_source, reason }) => {
            assert_eq!(
                table_source,
                ReviewOrderRuleSource::RepositoryOverride {
                    repository_remote_id: REPOSITORY_ID.to_string()
                }
            );
            assert_eq!(
                reason,
                ReviewOrderRulesRejection::SymbolFanoutOutOfRange { maximum: REJECTED_FANOUT }
            );
        }
        other => panic!("an invalid override was not rejected as an override: {other:?}"),
    }
}

#[test]
fn cache_validation_keys_on_the_rule_digest_not_the_rule_version() {
    let fixture = fixture();
    let path = repository_path(&fixture);
    let defaults = ReviewOrderRules::default();
    let analysis = analyze_with(&fixture, &defaults);
    let (defaults_table, defaults_source) = defaults.resolve(REPOSITORY_ID);
    validate_review_analysis_with_rules(
        &path,
        &analysis,
        &fixture.inventory,
        defaults_table,
        &defaults_source,
    )
    .expect("the analysis validates against the rules that produced it");

    let inert_rule = rules_with(
        ReviewOrderRuleTable {
            derivations: vec![ReviewDerivationRule {
                kind: ReviewRelationKind::GeneratedFrom,
                source_glob: UNMATCHED_SOURCE_GLOB.to_string(),
                derived_glob: UNMATCHED_DERIVED_GLOB.to_string(),
            }],
            ..Default::default()
        },
        Vec::new(),
    );
    let rebuilt = analyze_with(&fixture, &inert_rule);
    assert_eq!(rebuilt.order_rule_version, analysis.order_rule_version);
    assert_ne!(
        rebuilt.order_rule_digest, analysis.order_rule_digest,
        "an inert rule change left the digest unchanged"
    );
    assert_eq!(rebuilt.relations.len(), EXPECTED_RELATION_COUNT);
    assert_eq!(rebuilt.stacks, analysis.stacks);
    assert_eq!(rebuilt.relations, analysis.relations);

    let (inert_table, inert_source) = inert_rule.resolve(REPOSITORY_ID);
    match validate_review_analysis_with_rules(
        &path,
        &analysis,
        &fixture.inventory,
        inert_table,
        &inert_source,
    ) {
        Err(Error::Validation { reason }) => assert_eq!(reason, DIGEST_MISMATCH),
        other => panic!("a stale rule digest was accepted: {other:?}"),
    }
}
