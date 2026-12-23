use std::collections::{BTreeMap, BTreeSet};

use review_analysis::{
    ReviewAnalysisCallbacks, ReviewHotspotInput, ReviewOrderRuleInput,
    analyze_pull_request_with_rules_and_hotspots,
};
use shared_errors::ReviewOrderRuleSource;
use shared_types::{
    ReviewAnalysis, ReviewAnalysisInventory, ReviewAnalysisScope, ReviewChangeKind,
    ReviewFileLineCoverage, ReviewInventoryCompleteness, ReviewInventoryFile, ReviewNodeId,
    ReviewOrderRuleTable, ReviewRelationEvidence, ReviewRelationKind, provider::ProviderKind,
};
use test_support::{commit_worktree, write_files};

fn analyze(sources: &[(&str, &str)]) -> ReviewAnalysis {
    analyze_changes(&[("README.md", "Example\n")], sources)
}

fn analyze_changes(base: &[(&str, &str)], sources: &[(&str, &str)]) -> ReviewAnalysis {
    let (directory, repository) = test_support::repository();
    write_files(directory.path(), base);
    let base_oid = commit_worktree(&repository, "base");
    write_files(directory.path(), sources);
    let head_oid = commit_worktree(&repository, "head");
    let inventory = ReviewAnalysisInventory {
        scope: ReviewAnalysisScope {
            provider_kind: ProviderKind::GitHub,
            provider_account_id: "account-1".to_owned(),
            provider_repository_id: "repository-1".to_owned(),
            pull_request_id: "pull-request-1".to_owned(),
            base_oid,
            head_oid,
        },
        completeness: ReviewInventoryCompleteness::Complete,
        files: sources
            .iter()
            .enumerate()
            .map(|(index, (path, _))| ReviewInventoryFile {
                id: format!("file-{index}"),
                path: (*path).to_owned(),
                previous_path: None,
                line_coverage: ReviewFileLineCoverage::Complete,
            })
            .collect(),
    };
    let repository_path = directory.path().to_str().expect("fixture path");
    let evidence = git_engine::exact_tree_to_tree_review_evidence(
        repository_path,
        &inventory.scope.base_oid,
        &inventory.scope.head_oid,
    )
    .expect("fixture evidence");
    let (analysis, _) = analyze_pull_request_with_rules_and_hotspots(
        repository_path,
        &inventory,
        ReviewOrderRuleInput {
            table: &ReviewOrderRuleTable::default(),
            source: &ReviewOrderRuleSource::Global,
        },
        &ReviewHotspotInput::Available(BTreeMap::new()),
        evidence,
        ReviewAnalysisCallbacks {
            progress: &mut |_, _, _, _| Ok(()),
            begin: &mut |_| Ok("generation".to_owned()),
            publish: &mut |_| Ok(()),
        },
    )
    .expect("fixture analysis");
    assert_eq!(analysis.files.len(), sources.len());
    analysis
}

type Connection<'a> = (&'a str, &'a str, bool, ReviewRelationKind, &'a str);

fn connections(analysis: &ReviewAnalysis) -> BTreeSet<Connection<'_>> {
    let endpoint = |node: &ReviewNodeId| {
        let (file_id, section) = match node {
            ReviewNodeId::File { file_id } => (file_id, false),
            ReviewNodeId::Section { file_id, .. } => (file_id, true),
        };
        let file = analysis.files.iter().find(|file| &file.id == file_id).expect("edge file");
        (file.path.as_str(), section)
    };
    let actual = analysis
        .relations
        .iter()
        .map(|relation| {
            let (from, from_section) = endpoint(&relation.from_node_id);
            let (to, to_section) = endpoint(&relation.to_node_id);
            assert_eq!(from_section, to_section);
            let evidence = match &relation.evidence {
                ReviewRelationEvidence::SharedSymbol { symbol } => symbol.as_str(),
                ReviewRelationEvidence::ImportSpecifier { specifier } => specifier.as_str(),
                ReviewRelationEvidence::PathAffinity { shared_prefix } => shared_prefix.as_str(),
                ReviewRelationEvidence::DerivationRule { .. } => panic!("unexpected derivation"),
            };
            (from, to, from_section, relation.kind, evidence)
        })
        .collect::<BTreeSet<_>>();
    assert_eq!(actual.len(), analysis.relations.len());
    actual
}

fn symbol_edges<'a>(from: &'a str, to: &'a str, symbol: &'a str) -> [Connection<'a>; 2] {
    [false, true].map(|section| (from, to, section, ReviewRelationKind::SymbolDefUse, symbol))
}

#[test]
fn csharp_connections_have_exact_definitions_owners_and_test_subjects() {
    let sources = [
        ("Shop/Order.cs", "public partial class Order {}\n"),
        ("Parts/Order.Part.cs", "public partial class Order {}\n"),
        ("Shop.Tests/Order.ts", "export const script_value = 1;\n"),
        ("Shop.Tests/Order.Tests.cs", "class DottedChecks {}\n"),
        ("Shop.Tests/OrderTests.cs", "class PluralChecks {}\n"),
        ("Shop.Tests/OrderTest.cs", "class SingularChecks {}\n"),
        ("Use/Consumer.cs", "class Consumer { Order item; }\n"),
        ("Contest/Contest.cs", "class Contest {}\n"),
        ("Latest/Latest.cs", "class Latest {}\n"),
        ("Con/Con.cs", "class FirstPrefix {}\n"),
        ("Late/Late.cs", "class SecondPrefix {}\n"),
        ("Only/Only.ts", "export const only_value = 1;\n"),
        ("OnlyChecks/OnlyTests.cs", "class ScriptChecks {}\n"),
        ("Empty/Test.cs", "class EmptySuffix {}\n"),
        ("EmptyDot/.Tests.cs", "class EmptyDottedSuffix {}\n"),
        ("State/Status.cs", "public enum Status { Open, Closed }\n"),
        ("Qualified/StateReader.cs", "class StateReader { object state = Status.Open; }\n"),
        ("Bare/BareReader.cs", "class BareReader { object state = Open; }\n"),
        ("First/Alpha.cs", "class Alpha { public int Value { get; } }\n"),
        ("Second/Beta.cs", "class Beta { public int Value { get; } }\n"),
        ("Unknown/ValueReader.cs", "class ValueReader { object number = other.Value; }\n"),
        ("Imports/Using.cs", "using Order;\n"),
        ("Left/Label.cs", "class Label {}\n"),
        ("Right/Label.cs", "class Label {}\n"),
        ("LabelUse/LabelReader.cs", "class LabelReader { Label item; }\n"),
        ("Method/Runner.cs", "class Runner { public static void Execute() {} }\n"),
        (
            "Foreign/ForeignCaller.cs",
            "class ForeignCaller { void Invoke() { foreign.Execute(); } }\n",
        ),
        ("Known/KnownCaller.cs", "class KnownCaller { void Call() { Runner.Execute(); } }\n"),
        ("Constants/Limits.cs", "class Limits { public const int Maximum = 3; }\n"),
        ("LimitUse/LimitReader.cs", "class LimitReader { int count = Limits.Maximum; }\n"),
        ("BareLimit/BareLimitReader.cs", "class BareLimitReader { int count = Maximum; }\n"),
    ];
    let analysis = analyze(&sources);
    assert!(analysis.files.len() > 20);
    for file in &analysis.files {
        assert_eq!(
            file.section_tree.as_ref().expect("sections").sections.len(),
            1,
            "{}",
            file.path
        );
        let expected_test = matches!(
            file.path.as_str(),
            "Shop.Tests/Order.Tests.cs"
                | "Shop.Tests/OrderTests.cs"
                | "Shop.Tests/OrderTest.cs"
                | "OnlyChecks/OnlyTests.cs"
        );
        assert_eq!(file.change_kind == ReviewChangeKind::Test, expected_test, "{}", file.path);
    }
    let mut expected = BTreeSet::from([(
        "Shop.Tests/Order.Tests.cs",
        "Shop.Tests/Order.ts",
        false,
        ReviewRelationKind::SiblingPath,
        "Shop.Tests",
    )]);
    for path in ["Shop.Tests/Order.Tests.cs", "Shop.Tests/OrderTests.cs", "Shop.Tests/OrderTest.cs"]
    {
        expected.insert(("Shop/Order.cs", path, false, ReviewRelationKind::TestSubject, ""));
    }
    for (from, to, symbol) in [
        ("Shop/Order.cs", "Use/Consumer.cs", "Order"),
        ("State/Status.cs", "Qualified/StateReader.cs", "Open"),
        ("Method/Runner.cs", "Known/KnownCaller.cs", "Execute"),
        ("Constants/Limits.cs", "LimitUse/LimitReader.cs", "Limits"),
    ] {
        expected.extend(symbol_edges(from, to, symbol));
    }
    assert_eq!(connections(&analysis), expected);
}

#[test]
fn general_names_require_import_or_test_evidence_between_files() {
    let sources = [
        ("first/alpha.ts", "export function common() {}\n"),
        ("second/beta.ts", "export function common() {}\n"),
        ("linked/caller.ts", "import { common } from '../first/alpha';\ncommon();\n"),
        ("unlinked/caller.ts", "common();\n"),
        ("code/subject.cs", "class Subject { public int Common { get; } }\n"),
        (
            "checks/subject.Tests.cs",
            "class SubjectChecks {\n public int Common { get; }\n void Probe() { var observed = other.Common; }\n}\n",
        ),
        ("third/Other.cs", "class Other { public int Common { get; } }\n"),
    ];
    let analysis = analyze(&sources);
    assert!(analysis.files.len() > 5);
    let mut expected = BTreeSet::from([
        (
            "first/alpha.ts",
            "linked/caller.ts",
            false,
            ReviewRelationKind::ModuleImport,
            "../first/alpha",
        ),
        ("code/subject.cs", "checks/subject.Tests.cs", false, ReviewRelationKind::TestSubject, ""),
    ]);
    expected.extend(symbol_edges("first/alpha.ts", "linked/caller.ts", "common"));
    expected.extend(symbol_edges("code/subject.cs", "checks/subject.Tests.cs", "Common"));
    assert_eq!(connections(&analysis), expected);
}

#[test]
fn general_names_still_connect_sections_inside_one_file() {
    let gap = "\n".repeat(16);
    let base = format!("fn common() {{ legacy(); }}\n{gap}fn caller() {{ legacy(); }}\n");
    let head = format!("fn common() {{ current(); }}\n{gap}fn caller() {{ common(); }}\n");
    let analysis = analyze_changes(
        &[("first/main.rs", &base), ("second/other.rs", "fn previous() {}\n")],
        &[("first/main.rs", &head), ("second/other.rs", "fn common() {}\n")],
    );
    assert_eq!(analysis.files.len(), 2);
    let file = analysis.files.iter().find(|file| file.path == "first/main.rs").expect("main file");
    assert_eq!(file.section_tree.as_ref().expect("main sections").sections.len(), 2);
    assert_eq!(
        connections(&analysis),
        BTreeSet::from([(
            "first/main.rs",
            "first/main.rs",
            true,
            ReviewRelationKind::SymbolDefUse,
            "common"
        ),])
    );
}
