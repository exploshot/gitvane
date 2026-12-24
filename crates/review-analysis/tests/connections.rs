mod support;

use std::collections::BTreeSet;

use shared_types::{
    ReviewAnalysis, ReviewChangeKind, ReviewNodeId, ReviewRelationEvidence, ReviewRelationKind,
};
use support::{analyze_changes, analyze_with_worktree};

fn analyze(sources: &[(&str, &str)]) -> ReviewAnalysis {
    analyze_changes(&[("README.md", "Example\n")], sources)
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

const FIELD_CALL: &str = "return timetable.Previous();";

fn csharp_field_receiver_analysis(declared_type: &str, body: &str) -> ReviewAnalysis {
    let gap = "\n".repeat(16);
    let office_base = format!(
        "class Office {{\n    {declared_type} timetable;\n{gap}    int Depart() {{ {body} }}\n}}\n"
    );
    let office_head = office_base.replace("timetable.Previous()", "timetable.Next()");
    let analysis = analyze_changes(
        &[
            ("ferry/Office.cs", &office_base),
            ("schedule/Timetable.cs", "class Timetable { public int Next() { return 1; } }\n"),
        ],
        &[
            ("ferry/Office.cs", &office_head),
            ("schedule/Timetable.cs", "class Timetable { public int Next() { return 2; } }\n"),
        ],
    );
    assert_eq!(analysis.files.len(), 2);
    for file in &analysis.files {
        assert_eq!(file.section_tree.as_ref().expect("sections").sections.len(), 1);
    }
    analysis
}

#[test]
fn csharp_field_receiver_connects_without_its_type_in_the_hunk() {
    let analysis = csharp_field_receiver_analysis("Timetable", FIELD_CALL);
    assert_eq!(
        connections(&analysis),
        BTreeSet::from(symbol_edges("schedule/Timetable.cs", "ferry/Office.cs", "Next")),
    );
}

#[test]
fn csharp_field_receiver_rejects_the_same_member_on_another_type() {
    assert_eq!(connections(&csharp_field_receiver_analysis("Other", FIELD_CALL)), BTreeSet::new());
}

#[test]
fn csharp_variables_hide_the_field_of_the_same_name() {
    for body in [
        "foreach (Other timetable in others) { return timetable.Previous(); } return 0;",
        "if (other is Other timetable) { return timetable.Previous(); } return 0;",
        "return others.Sum(timetable => timetable.Previous());",
        "if (Find(out Other timetable)) { return timetable.Previous(); } return 0;",
        "try { Run(); } catch (Other timetable) { return timetable.Previous(); } return 0;",
        "return (from Other timetable in others select timetable.Previous()).First();",
    ] {
        let analysis = csharp_field_receiver_analysis("Timetable", body);
        assert_eq!(connections(&analysis), BTreeSet::new(), "{body}");
    }
}

#[test]
fn csharp_case_variable_leaves_the_field_alone_after_the_switch() {
    let body = "switch (other) { case Other timetable: break; } return timetable.Previous();";
    assert_eq!(
        connections(&csharp_field_receiver_analysis("Timetable", body)),
        BTreeSet::from(symbol_edges("schedule/Timetable.cs", "ferry/Office.cs", "Next")),
    );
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

fn import_connections(analysis: &ReviewAnalysis) -> BTreeSet<(&str, &str, &str)> {
    assert!(analysis.files.len() >= 2);
    connections(analysis)
        .into_iter()
        .filter_map(|(from, to, section, kind, evidence)| {
            if kind != ReviewRelationKind::ModuleImport {
                return None;
            }
            assert!(!section);
            Some((from, to, evidence))
        })
        .collect()
}

#[test]
fn script_aliases_share_relative_lookup_and_stop_at_unchanged_targets() {
    let base = [
        ("tsconfig.json", r#"{ "extends": ["./config/first", "./config/last",], }"#),
        (
            "config/first.json",
            r#"{ "compilerOptions": { "baseUrl": "..", "paths": { "@/*": ["wrong/*"] } } }"#,
        ),
        (
            "config/last.json",
            r#"{
                "compilerOptions": { "paths": {
                    "@/*": ["domain/*"],
                    "@/precise/*": ["special/*"],
                    "@/exact": ["exact"],
                    "choice/*": ["stable/*", "changed/*"],
                    "next/*": ["absent/*", "changed/*"],
                }, },
            }"#,
        ),
        ("stable/item.ts", "export const stable_value = 1;\n"),
    ];
    let sources = [
        (
            "frontend/use.ts",
            "import '@/model';\nimport '@/precise/item';\nimport '@/exact';\nimport 'choice/item';\nimport 'next/item';\nimport 'fallback';\nimport './local';\nimport './legacy.js';\nimport './react.jsx';\n",
        ),
        (
            "components/View.vue",
            "<script setup lang=\"ts\">\nimport '@/model';\n</script>\n<template><p>Example</p></template>\n",
        ),
        ("domain/model.mts", "export const model_value = 1;\n"),
        ("special/item.cts", "export const precise_value = 1;\n"),
        ("exact.ts", "export const exact_value = 1;\n"),
        ("domain/exact.ts", "export const broad_value = 1;\n"),
        ("changed/item.ts", "export const changed_value = 1;\n"),
        ("fallback.ts", "export const fallback_value = 1;\n"),
        ("frontend/local/index.ts", "export const local_value = 1;\n"),
        ("frontend/legacy.mts", "export const legacy_value = 1;\n"),
        ("frontend/react.tsx", "export const react_value = 1;\n"),
    ];
    let analysis = analyze_changes(&base, &sources);
    assert_eq!(
        import_connections(&analysis),
        BTreeSet::from([
            ("domain/model.mts", "frontend/use.ts", "@/model"),
            ("domain/model.mts", "components/View.vue", "@/model"),
            ("special/item.cts", "frontend/use.ts", "@/precise/item"),
            ("exact.ts", "frontend/use.ts", "@/exact"),
            ("changed/item.ts", "frontend/use.ts", "next/item"),
            ("fallback.ts", "frontend/use.ts", "fallback"),
            ("frontend/local/index.ts", "frontend/use.ts", "./local"),
            ("frontend/legacy.mts", "frontend/use.ts", "./legacy.js"),
            ("frontend/react.tsx", "frontend/use.ts", "./react.jsx"),
        ])
    );
    assert!(!analysis.summary.contains("Script aliases skipped"));
}

#[test]
fn child_paths_replace_parent_paths_and_keep_the_defining_directory() {
    let analysis = analyze_changes(
        &[
            ("tsconfig.json", r#"{"compilerOptions":{"paths":{"parent/*":["root/*"]}}}"#),
            (
                "package/tsconfig.json",
                r#"{"extends":"../tsconfig","compilerOptions":{"paths":{"@/*":["src/*"]}}}"#,
            ),
        ],
        &[
            ("package/use.ts", "import '@/item';\nimport 'parent/item';\n"),
            ("package/src/item.ts", "export const child_value = 1;\n"),
            ("root/item.ts", "export const parent_value = 1;\n"),
        ],
    );
    assert_eq!(
        import_connections(&analysis),
        BTreeSet::from([("package/src/item.ts", "package/use.ts", "@/item")])
    );
}

#[test]
fn root_references_select_custom_configs_and_stop_after_one_level() {
    let references = (0..16)
        .map(|index| {
            serde_json::json!({"path": if index == 0 {
                "./empty.json"
            } else {
                "./package/config.json"
            }})
        })
        .collect::<Vec<_>>();
    let root = serde_json::json!({"references":references}).to_string();
    let analysis = analyze_changes(
        &[
            ("tsconfig.json", &root),
            ("empty.json", "{}"),
            (
                "package/config.json",
                r#"{"references":[{"path":"./nested/custom.json"}],"compilerOptions":{"paths":{"@/*":["src/*"]}}}"#,
            ),
            (
                "package/nested/custom.json",
                r#"{"compilerOptions":{"paths":{"nested/*":["wrong/*"]}}}"#,
            ),
        ],
        &[
            ("package/nested/use.ts", "import '@/item';\nimport 'nested/item';\n"),
            ("package/src/item.ts", "export const referenced_value = 1;\n"),
            ("package/nested/wrong/item.ts", "export const nested_value = 1;\n"),
        ],
    );
    assert_eq!(
        import_connections(&analysis),
        BTreeSet::from([("package/src/item.ts", "package/nested/use.ts", "@/item")])
    );
    assert!(!analysis.summary.contains("Script aliases skipped"));
}

#[test]
fn invalid_configs_disable_all_aliases_but_preserve_relative_imports() {
    let valid_paths = r#""paths":{"@/*":["src/*"]}"#;
    let invalids = [
        "{".to_owned(),
        "[]".to_owned(),
        "\0".to_owned(),
        format!(r#"{{"extends":"./tsconfig","compilerOptions":{{{valid_paths}}}}}"#),
        format!(r#"{{"extends":"./missing","compilerOptions":{{{valid_paths}}}}}"#),
        r#"{"compilerOptions":{"paths":{"@/*":["src/*"],"unused/*":["../outside/*"]}}}"#.to_owned(),
        r#"{"compilerOptions":{"paths":{"@/*":["src/*"],"unused/*":["/absolute/*"]}}}"#.to_owned(),
        r#"{"compilerOptions":{"paths":{"@/*":["src/*"],"unused/*":["C:/drive/*"]}}}"#.to_owned(),
        r#"{"compilerOptions":{"paths":{"@/*":["src/*"],"unused/*":["src\\bad/*"]}}}"#.to_owned(),
        r#"{"compilerOptions":{"paths":{"@/*":["src/*"],"unused/*":["src/\u0001/*"]}}}"#.to_owned(),
        r#"{"compilerOptions":{"paths":{"@/*":["src/*"],"unused/*":["%2e%2e/out/*"]}}}"#.to_owned(),
        r#"{"compilerOptions":{"paths":{"@/*":["src/*"],"two**":["src/*"]}}}"#.to_owned(),
        format!(r#"{{"compilerOptions":{{{valid_paths}}}}}/*"#),
        format!(r#"{{"compilerOptions":{{{valid_paths}}}}}{}"#, " ".repeat(256 * 1024)),
        format!(r#"{{"compilerOptions":{{{valid_paths}}}}}{}"#, " ".repeat(4 * 1024 * 1024)),
        format!(
            r#"{{"compilerOptions":{{{valid_paths}}},"ignored":{}{}}}"#,
            "[".repeat(129),
            "]".repeat(129)
        ),
    ];
    for config in invalids {
        let analysis = analyze_changes(
            &[("tsconfig.json", &config)],
            &[
                ("use.ts", "import '@/item';\nimport './relative';\n"),
                ("src/item.ts", "export const alias_value = 1;\n"),
                ("relative.ts", "export const relative_value = 1;\n"),
            ],
        );
        assert_eq!(
            import_connections(&analysis),
            BTreeSet::from([("relative.ts", "use.ts", "./relative")])
        );
        assert!(analysis.summary.contains("Script aliases skipped"));
    }
}

#[test]
fn package_extends_resolve_in_the_reviewed_tree_and_skip_absent_packages() {
    for extends in [
        r#""@tsconfig/node20/tsconfig.json""#,
        r#"["package/config","./shared","@vue/tsconfig/base.json"]"#,
    ] {
        let config =
            format!(r#"{{"extends":{extends},"compilerOptions":{{"paths":{{"@/*":["src/*"]}}}}}}"#);
        let analysis = analyze_changes(
            &[
                ("tsconfig.json", &config),
                ("shared.json", r#"{"compilerOptions":{"paths":{"wrong/*":["absent/*"]}}}"#),
            ],
            &[("use.ts", "import '@/item';\n"), ("src/item.ts", "export {};\n")],
        );
        assert_eq!(
            import_connections(&analysis),
            BTreeSet::from([("src/item.ts", "use.ts", "@/item")])
        );
        assert!(!analysis.summary.contains("Script aliases skipped"));
    }

    let sources = [
        ("app/use.ts", "import '@/item';\nimport './relative';\n"),
        ("app/src/item.ts", "export {};\n"),
        ("app/relative.ts", "export {};\n"),
    ];
    for (parent, package, text) in [
        (
            "@scope/config/base",
            "node_modules/@scope/config/base.json",
            r#"{"compilerOptions":{"paths":{"@/*":["../../../app/src/*"]}}}"#,
        ),
        (
            "config",
            "app/node_modules/config/tsconfig.json",
            r#"{"compilerOptions":{"paths":{"@/*":["../../src/*"]}}}"#,
        ),
        (
            "config",
            "node_modules/config/custom.json",
            r#"{"compilerOptions":{"paths":{"@/*":["../../app/src/*"]}}}"#,
        ),
    ] {
        let config = format!(r#"{{"extends":"{parent}"}}"#);
        let analysis = analyze_changes(
            &[
                ("app/tsconfig.json", &config),
                (package, text),
                ("node_modules/config/package.json", r#"{"tsconfig":"./custom.json"}"#),
            ],
            &sources,
        );
        assert_eq!(
            import_connections(&analysis),
            BTreeSet::from([
                ("app/src/item.ts", "app/use.ts", "@/item"),
                ("app/relative.ts", "app/use.ts", "./relative"),
            ])
        );
        assert!(!analysis.summary.contains("Script aliases skipped"));
    }
    for parent in ["missing", "@scope/missing/base.json", "config/../../outside", "/outside"] {
        let config = format!(
            r#"{{"extends":"{parent}","compilerOptions":{{"paths":{{"@/*":["src/*"]}}}}}}"#
        );
        let analysis = analyze_with_worktree(
            &[("app/tsconfig.json", &config)],
            &sources,
            &[(
                "app/node_modules/missing/tsconfig.json",
                r#"{"compilerOptions":{"paths":{"@/*":["../../src/*"]}}}"#,
            )],
        );
        assert_eq!(
            import_connections(&analysis),
            if parent == "missing" || parent == "@scope/missing/base.json" {
                BTreeSet::from([
                    ("app/src/item.ts", "app/use.ts", "@/item"),
                    ("app/relative.ts", "app/use.ts", "./relative"),
                ])
            } else {
                BTreeSet::from([("app/relative.ts", "app/use.ts", "./relative")])
            }
        );
        assert_eq!(
            analysis.summary.contains("Script aliases skipped"),
            parent != "missing" && parent != "@scope/missing/base.json"
        );
    }
    for package in [
        r#"{"extends":"config"}"#,
        r#"{"extends":"./tsconfig"}"#,
        r#"{"extends":"../../../../outside"}"#,
        r#"{"compilerOptions": {"#,
    ] {
        let analysis = analyze_changes(
            &[
                ("app/tsconfig.json", r#"{"extends":["./shared","config"]}"#),
                ("app/shared.json", r#"{"compilerOptions":{"paths":{"@/*":["src/*"]}}}"#),
                ("node_modules/config/tsconfig.json", package),
            ],
            &sources,
        );
        assert_eq!(
            import_connections(&analysis),
            BTreeSet::from([("app/relative.ts", "app/use.ts", "./relative"),])
        );
        assert!(analysis.summary.contains("Script aliases skipped"));
    }
}

#[test]
fn folders_without_configs_resolve_through_the_root_config() {
    let sources = (0..140)
        .map(|index| (format!("folder{index}/use.ts"), "import '@/item';\n"))
        .chain([("src/item.ts".to_owned(), "export {};\n")])
        .collect::<Vec<_>>();
    let sources = sources.iter().map(|(path, text)| (path.as_str(), *text)).collect::<Vec<_>>();
    let analysis = analyze_changes(
        &[("tsconfig.json", r#"{"compilerOptions":{"paths":{"@/*":["src/*"]}}}"#)],
        &sources,
    );
    let importers =
        sources.iter().filter(|(_, text)| text.starts_with("import")).collect::<Vec<_>>();
    assert!(importers.len() > 130);
    assert_eq!(
        import_connections(&analysis),
        importers.iter().map(|(path, _)| ("src/item.ts", *path, "@/item")).collect()
    );
    assert!(!analysis.summary.contains("Script aliases skipped"));
}

#[test]
fn failed_extends_chains_are_resolved_once_across_distinct_specifiers_and_folders() {
    let mut configs =
        vec![("aaa/tsconfig.json".to_owned(), r#"{"extends":"../chain0"}"#.to_owned())];
    for index in 0..15 {
        configs.push((
            format!("chain{index}.json"),
            if index == 14 {
                r#"{"compilerOptions":{"paths":{"@/*":["../escape/*"]}}}"#.to_owned()
            } else {
                format!(r#"{{"extends":"./chain{}"}}"#, index + 1)
            },
        ));
    }
    configs.push(("bbb/tsconfig.json".to_owned(), r#"{"extends":"../chain0"}"#.to_owned()));
    configs.push((
        "zzz/tsconfig.json".to_owned(),
        r#"{"compilerOptions":{"paths":{"@/*":["src/*"]}}}"#.to_owned(),
    ));
    let imports = (0..4200).map(|index| format!("import 'missing{index}';\n")).collect::<String>();
    let base =
        configs.iter().map(|(path, text)| (path.as_str(), text.as_str())).collect::<Vec<_>>();
    let analysis = analyze_changes(
        &base,
        &[
            ("aaa/use.ts", &imports),
            ("bbb/use.ts", &imports),
            ("zzz/use.ts", "import '@/item';\n"),
            ("zzz/src/item.ts", "export {};\n"),
        ],
    );
    assert_eq!(
        import_connections(&analysis),
        BTreeSet::from([("zzz/src/item.ts", "zzz/use.ts", "@/item")])
    );
    assert!(analysis.summary.contains("Script aliases skipped"));
    assert!(!analysis.summary.contains("Script import lookup limit"));
    assert!(!analysis.summary.contains("Review syntax limit reached"));
}

#[test]
fn exhausted_alias_budget_preserves_relative_and_cached_import_connections() {
    let imports =
        (0..3000).map(|index| format!("import 'missing{index:04}';\n")).collect::<String>();
    let analysis = analyze_changes(
        &[("tsconfig.json", r#"{"compilerOptions":{"baseUrl":"."}}"#)],
        &[
            ("aaa.ts", "import 'target';\n"),
            ("bbb/use.ts", &imports),
            ("zzz.ts", "import './relative';\nimport 'target';\nimport 'uncached';\n"),
            ("target.ts", "export {};\n"),
            ("relative.ts", "export {};\n"),
        ],
    );
    assert_eq!(
        import_connections(&analysis),
        BTreeSet::from([
            ("target.ts", "aaa.ts", "target"),
            ("relative.ts", "zzz.ts", "./relative"),
            ("target.ts", "zzz.ts", "target"),
        ])
    );
    assert!(analysis.summary.contains("Script import lookup limit"));
}

#[test]
fn repeated_imports_in_one_folder_do_not_spend_the_alias_budget_again() {
    let sources = (0..200)
        .map(|index| (format!("use{index:04}.ts"), "import 'absent';\n".to_owned()))
        .chain([
            ("zz-use.ts".to_owned(), "import 'target';\n".to_owned()),
            ("target.ts".to_owned(), "export {};\n".to_owned()),
        ])
        .collect::<Vec<_>>();
    let sources =
        sources.iter().map(|(path, text)| (path.as_str(), text.as_str())).collect::<Vec<_>>();
    let targets = (0..16).map(|index| format!("absent{index}")).collect::<Vec<_>>();
    let config = serde_json::json!({"compilerOptions":{"baseUrl":".","paths":{"absent":targets}}})
        .to_string();
    let analysis = analyze_changes(&[("tsconfig.json", &config)], &sources);
    assert_eq!(
        import_connections(&analysis),
        BTreeSet::from([("target.ts", "zz-use.ts", "target")])
    );
    assert!(!analysis.summary.contains("Script import lookup limit"));
}

#[test]
fn non_path_specifiers_and_root_directory_imports_do_not_report_skipped_configs() {
    for base in [Vec::new(), vec![("tsconfig.json", r#"{"compilerOptions":{"baseUrl":"."}}"#)]] {
        let analysis = analyze_changes(
            &base,
            &[
                (
                    "use.ts",
                    "import 'node:fs';\nimport 'bun:test';\nimport 'virtual:module';\nimport '%2e';\nimport '.';\n",
                ),
                ("index.ts", "export {};\n"),
            ],
        );
        assert_eq!(import_connections(&analysis), BTreeSet::from([("index.ts", "use.ts", ".")]));
        assert!(!analysis.summary.contains("Script aliases skipped"));
    }
}

#[test]
fn jsconfig_is_used_only_when_the_folder_has_no_tsconfig() {
    for (tsconfig, expected) in [
        (None, "js/item.js"),
        (Some(r#"{"compilerOptions":{"paths":{"@/*":["ts/*"]}}}"#), "ts/item.js"),
    ] {
        let mut configs =
            vec![("jsconfig.json", r#"{"compilerOptions":{"paths":{"@/*":["js/*"]}}}"#)];
        if let Some(tsconfig) = tsconfig {
            configs.push(("tsconfig.json", tsconfig));
        }
        let analysis = analyze_changes(
            &configs,
            &[
                ("use.js", "import '@/item';\n"),
                ("js/item.js", "export {};\n"),
                ("ts/item.js", "export {};\n"),
            ],
        );
        assert_eq!(import_connections(&analysis), BTreeSet::from([(expected, "use.js", "@/item")]));
        assert!(!analysis.summary.contains("Script aliases skipped"));
    }
}

#[test]
fn unqualified_csharp_members_connect_sections_inside_their_defining_file() {
    for (definition, usage, symbol) in [
        (
            "public const int Maximum = 3;",
            "int Read(int n) { if (n > Maximum) return n; return 0; }",
            "Maximum",
        ),
        ("public static void Execute() {}", "void Call() { Execute(); }", "Execute"),
    ] {
        let gap = "\n".repeat(16);
        let base = format!("class Limits {{\n{gap}{gap}void Previous() {{}}\n}}\n");
        let head = format!("class Limits {{\n{definition}\n{gap}{gap}{usage}\n}}\n");
        let analysis = analyze_changes(&[("Limits.cs", &base)], &[("Limits.cs", &head)]);
        assert_eq!(analysis.files.len(), 1);
        assert_eq!(analysis.files[0].section_tree.as_ref().expect("sections").sections.len(), 2);
        assert_eq!(
            connections(&analysis),
            BTreeSet::from([(
                "Limits.cs",
                "Limits.cs",
                true,
                ReviewRelationKind::SymbolDefUse,
                symbol
            )])
        );
    }
}
