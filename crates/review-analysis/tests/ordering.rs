use std::collections::{BTreeMap, BTreeSet};
use std::fs;

use git_engine::{ReviewDiffFileEvidence, exact_tree_to_tree_review_evidence};
use git2::Repository;
use review_analysis::{
    ReviewAnalysisCallbacks, ReviewHotspotInput, ReviewOrderRuleInput,
    analyze_pull_request_with_rules_and_hotspots, validate_review_analysis,
    validate_review_analysis_with_rules,
};
use shared_errors::{Error, ReviewOrderRuleSource};
use shared_types::{
    REVIEW_ORDER_RULE_TABLE_VERSION, ReviewAnalysis, ReviewAnalysisInventory, ReviewAnalysisScope,
    ReviewDerivationRule, ReviewFile, ReviewFileLineCoverage, ReviewInventoryCompleteness,
    ReviewInventoryFile, ReviewNodeId, ReviewOrderReason, ReviewOrderRuleOverride,
    ReviewOrderRuleTable, ReviewOrderRules, ReviewRelationEvidence, ReviewRelationKind,
    ReviewStack, ReviewStackCohesion, UNRELATED_STACK_ID, UNRELATED_STACK_TITLE,
    provider::ProviderKind,
};
use tempfile::TempDir;
use test_support::{commit_worktree as commit, write_files};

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
const LOCAL_SHARED_DIRECTORY: &str = "crates/a";
const FIXTURE_FILE_COUNT: usize = 5;
const EXPECTED_RELATION_COUNT: usize = 7;
const EXPECTED_FILE_RELATION_COUNT: usize = 5;
const EXPECTED_SECTION_RELATION_COUNT: usize = 2;
const EXPECTED_STACK_COUNT: usize = 2;
const EXPECTED_RELATED_FILE_COUNT: usize = 4;
const ENGINE_SECTION_COUNT: usize = 2;
const ENGINE_PADDING_LINES: usize = 16;
const SHARED_SYMBOL: &str = "compute_total";
const SHARED_SYMBOL_DEPENDENTS: u32 = 2;
const REPOSITORY_ID: &str = "repository-1";
const OTHER_REPOSITORY_ID: &str = "repository-2";
const SPLIT_STACK_MAXIMUM: u32 = 2;
const SPLIT_STACK_COUNT: usize = 3;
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
const TEMPLATE_CALLER_PATH: &str = "src/template_caller.ts";
const TEMPLATE_DEFINITION_PATH: &str = "src/template_dependency.rs";
const TEMPLATE_TEXT_DEFINITION_PATH: &str = "src/template_text.rs";
const TEMPLATE_SYMBOL: &str = "template_dependency";
const TEMPLATE_TEXT_SYMBOL: &str = "template_decoy";
const SCRIPT_IMPORT_FIXTURE_FILE_COUNT: usize = 3;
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

fn dynamic_fixture(base: &[(String, String)], head: &[(String, String)]) -> Fixture {
    let (directory, repository) = test_support::repository();
    write_files(directory.path(), base);
    let base_oid = commit(&repository, "base");
    write_files(directory.path(), head);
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

fn fixture() -> Fixture {
    let (directory, repository) = test_support::repository();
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
    let (directory, repository) = test_support::repository();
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
    review_analysis::analyze_pull_request_with_rules_and_hotspots(
        &repository_path(fixture),
        &fixture.inventory,
        review_analysis::ReviewOrderRuleInput {
            table: &shared_types::ReviewOrderRuleTable::default(),
            source: &shared_errors::ReviewOrderRuleSource::Global,
        },
        &review_analysis::ReviewHotspotInput::Available(std::collections::BTreeMap::new()),
        git_engine::exact_tree_to_tree_review_evidence(
            &repository_path(fixture),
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
    .expect("analyze fixture pull request")
}

fn path_affinity_fixture() -> Fixture {
    let (directory, repository) = test_support::repository();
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
    let (directory, repository) = test_support::repository();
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

fn analyze_with(fixture: &Fixture, rules: &ReviewOrderRules) -> ReviewAnalysis {
    let (table, source) = rules.resolve(REPOSITORY_ID);
    review_analysis::analyze_pull_request_with_rules_and_hotspots(
        &repository_path(fixture),
        &fixture.inventory,
        review_analysis::ReviewOrderRuleInput { table, source: &source },
        &review_analysis::ReviewHotspotInput::Available(std::collections::BTreeMap::new()),
        git_engine::exact_tree_to_tree_review_evidence(
            &repository_path(fixture),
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

fn stack_of<'a>(analysis: &'a ReviewAnalysis, path: &str) -> &'a ReviewStack {
    let id = file_id(analysis, path);
    analysis
        .stacks
        .iter()
        .find(|stack| stack.file_ids.contains(&id))
        .unwrap_or_else(|| panic!("fixture analysis places {path} in a stack"))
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

fn rust_import_fixture(files: &[(&str, &str, &str)]) -> Fixture {
    let (directory, repository) = test_support::repository();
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
    let result = review_analysis::analyze_pull_request_with_rules_and_hotspots(
        &repository_path(&fixture),
        &fixture.inventory,
        review_analysis::ReviewOrderRuleInput {
            table: &shared_types::ReviewOrderRuleTable::default(),
            source: &shared_errors::ReviewOrderRuleSource::Global,
        },
        &review_analysis::ReviewHotspotInput::Available(std::collections::BTreeMap::new()),
        git_engine::exact_tree_to_tree_review_evidence(
            &repository_path(&fixture),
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
    .map(|(analysis, _)| analysis);

    assert!(matches!(
        result,
        Err(Error::Validation { reason }) if reason == EXPECTED_REASON
    ));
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
    let shuffled = review_analysis::analyze_pull_request_with_rules_and_hotspots(
        &repository_path(&fixture),
        &reversed,
        review_analysis::ReviewOrderRuleInput {
            table: &shared_types::ReviewOrderRuleTable::default(),
            source: &shared_errors::ReviewOrderRuleSource::Global,
        },
        &review_analysis::ReviewHotspotInput::Available(std::collections::BTreeMap::new()),
        git_engine::exact_tree_to_tree_review_evidence(
            &repository_path(&fixture),
            &reversed.scope.base_oid,
            &reversed.scope.head_oid,
        )
        .expect("local review evidence"),
        review_analysis::ReviewAnalysisCallbacks {
            progress: &mut |_, _, _, _| Ok(()),
            begin: &mut |_| Ok(String::new()),
            publish: &mut |_| Ok(()),
        },
    )
    .map(|(analysis, _)| analysis)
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

#[test]
fn syntax_byte_budget_is_path_ordered_and_includes_required_base_parses() {
    const BUDGET_FILE_COUNT: usize = 65;
    const CONSUMER: &str = "src/zz_consumer.rs";
    let file_limit = git_engine::structural_parse::MAX_STRUCTURAL_BLOB_BYTES;
    assert_eq!(review_analysis::MAX_REVIEW_SYNTAX_BYTES, file_limit * (BUDGET_FILE_COUNT - 1));
    for remove_blank in [false, true] {
        let mut base = Vec::new();
        let mut head = Vec::new();
        for index in 0..BUDGET_FILE_COUNT {
            let path = format!("src/entry_{index:02}.rs");
            let first = format!("pub fn next_{index:02}() {{ entry_{index:02}(); }}\n");
            let blank = remove_blank && index == 0;
            let gap = "\n".repeat(8);
            let padding = " ".repeat(
                file_limit - first.len() - gap.len() - "/*\n*/\n".len() - usize::from(blank),
            );
            let current = format!("{first}{gap}/*{padding}\n*/\n");
            let previous = format!(
                "{}{}{gap}/*{padding}\n*/\n",
                if blank { "\n" } else { "" },
                first.replace("next_", "prev_")
            );
            assert_eq!(previous.len(), file_limit);
            assert_eq!(current.len(), file_limit - usize::from(blank));
            base.push((path.clone(), previous));
            head.push((path, current));
        }
        base.push((CONSUMER.to_owned(), "pub fn caller() {}\n".to_owned()));
        head.push((
            CONSUMER.to_owned(),
            "pub fn caller() { entry_00(); entry_63(); entry_64(); }\n".to_owned(),
        ));
        let fixture = dynamic_fixture(&base, &head);
        let analysis = analyze(&fixture);
        assert_eq!(analysis.files.len(), fixture.inventory.files.len());
        assert!(file_of(&analysis, "src/entry_64.rs").explanation.contains("plain word scan"));
        assert!(analysis.summary.contains("connections come from a plain word scan"));
        assert!(analysis.files.len() > BUDGET_FILE_COUNT);
        let consumer = file_node(&analysis, CONSUMER);
        let actual = analysis
            .relations
            .iter()
            .filter(|relation| {
                relation.kind == ReviewRelationKind::SymbolDefUse && relation.to_node_id == consumer
            })
            .map(|relation| relation.from_node_id.clone())
            .collect::<BTreeSet<_>>();
        let mut expected = BTreeSet::from([file_node(&analysis, "src/entry_64.rs")]);
        if remove_blank {
            expected.insert(file_node(&analysis, "src/entry_63.rs"));
        }
        assert_eq!(actual, expected);
        let mut reversed = fixture.inventory.clone();
        reversed.files.reverse();
        let reordered = Fixture { directory: fixture.directory, inventory: reversed };
        assert_eq!(analysis, analyze(&reordered));
    }
}

#[test]
fn limited_syntax_keeps_definitions_and_names_word_scanned_files() {
    const GENERATED: &str = "api/client.ts";
    let generated = format!(
        "{}export function fetchOrders() {{}}\n",
        "const value = source_value;\n".repeat(10_000)
    );
    let fixture = dynamic_fixture(
        &[("README.md".to_owned(), "base\n".to_owned())],
        &[
            (GENERATED.to_owned(), generated),
            ("orders.ts".to_owned(), "fetchOrders();\n".to_owned()),
            ("config.rs".to_owned(), "fn default() {}\n".to_owned()),
            ("settings.json".to_owned(), "{\"default\": \"dark\"}\n".to_owned()),
        ],
    );
    let analysis = analyze(&fixture);
    assert!(analysis.summary.contains(GENERATED));
    assert!(analysis.summary.contains("connections come from a plain word scan"));
    let symbols = analysis
        .relations
        .iter()
        .filter(|relation| {
            relation.kind == ReviewRelationKind::SymbolDefUse
                && matches!(relation.from_node_id, ReviewNodeId::File { .. })
        })
        .map(|relation| (relation.from_node_id.clone(), relation.to_node_id.clone()))
        .collect::<BTreeSet<_>>();
    assert_eq!(
        symbols,
        BTreeSet::from([(file_node(&analysis, GENERATED), file_node(&analysis, "orders.ts"))])
    );
}
