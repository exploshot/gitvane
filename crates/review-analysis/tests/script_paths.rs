mod support;

use shared_types::{ReviewNodeId, ReviewRelationKind};
use support::analyze_changes;

fn resolve(
    files: &[(String, String)],
    importer: &str,
    specifier: &str,
) -> (Option<String>, Vec<String>) {
    let (configs, mut sources): (Vec<_>, Vec<_>) = files
        .iter()
        .map(|(path, text)| (path.as_str(), text.as_str()))
        .partition(|(path, _)| path.ends_with(".json"));
    let import = format!("import '{specifier}';\n");
    sources.push((importer, &import));
    sources.push(("population.ts", "export {};\n"));
    let analysis = analyze_changes(&configs, &sources);
    assert!(analysis.files.len() >= 2);
    let relations = analysis
        .relations
        .iter()
        .filter(|relation| relation.kind == ReviewRelationKind::ModuleImport)
        .collect::<Vec<_>>();
    assert!(relations.len() <= 1);
    let path = relations.first().map(|relation| {
        let ReviewNodeId::File { file_id } = &relation.from_node_id else {
            panic!("file import");
        };
        analysis.files.iter().find(|file| &file.id == file_id).expect("import target").path.clone()
    });
    let notices = if analysis.summary.contains("Script aliases skipped") {
        vec![analysis.summary]
    } else {
        Vec::new()
    };
    (path, notices)
}

#[test]
fn config_pattern_and_target_limits_accept_the_boundary_and_reject_the_next_entry() {
    for (count, accepted) in [(512, true), (513, false)] {
        let patterns = (0..count)
            .map(|index| (format!("@/{index}"), vec!["src/item"]))
            .collect::<std::collections::BTreeMap<_, _>>();
        let config = serde_json::json!({"compilerOptions": {"paths": patterns}}).to_string();
        let (path, notices) = resolve(
            &[
                ("tsconfig.json".to_owned(), config),
                ("src/item.ts".to_owned(), "export {};".to_owned()),
            ],
            "use.ts",
            "@/0",
        );
        assert_eq!(path.as_deref(), if accepted { Some("src/item.ts") } else { None });
        assert_eq!(notices.is_empty(), accepted);
    }
    for (count, accepted) in [(16, true), (17, false)] {
        let mut targets = (0..count - 1).map(|index| format!("missing{index}")).collect::<Vec<_>>();
        targets.push("src/item".to_owned());
        let config =
            serde_json::json!({"compilerOptions": {"paths": {"@/item": targets}}}).to_string();
        let (path, notices) = resolve(
            &[
                ("tsconfig.json".to_owned(), config),
                ("src/item.ts".to_owned(), "export {};".to_owned()),
            ],
            "use.ts",
            "@/item",
        );
        assert_eq!(path.as_deref(), if accepted { Some("src/item.ts") } else { None });
        assert_eq!(notices.is_empty(), accepted);
    }
}

#[test]
fn extends_chain_is_bounded_and_each_config_is_visited_once() {
    for (count, accepted) in [(16, true), (17, false)] {
        let mut files = vec![("src/item.ts".to_owned(), "export {};".to_owned())];
        for index in 0..count {
            let path =
                if index == 0 { "tsconfig.json".to_owned() } else { format!("config{index}.json") };
            let config = if index + 1 == count {
                r#"{"compilerOptions":{"paths":{"@/*":["src/*"]}}}"#.to_owned()
            } else {
                serde_json::json!({"extends": format!("./config{}", index + 1)}).to_string()
            };
            files.push((path, config));
        }
        let (path, notices) = resolve(&files, "use.ts", "@/item");
        assert_eq!(path.as_deref(), if accepted { Some("src/item.ts") } else { None });
        assert_eq!(notices.is_empty(), accepted);
    }
    let (path, notices) = resolve(
        &[
            ("tsconfig.json".to_owned(), r#"{"extends":["./left","./right"]}"#.to_owned()),
            ("left.json".to_owned(), r#"{"extends":"./shared"}"#.to_owned()),
            ("right.json".to_owned(), r#"{"extends":"./shared"}"#.to_owned()),
            (
                "shared.json".to_owned(),
                r#"{"compilerOptions":{"paths":{"@/*":["src/*"]}}}"#.to_owned(),
            ),
            ("src/item.ts".to_owned(), "export {};".to_owned()),
        ],
        "use.ts",
        "@/item",
    );
    assert_eq!(path.as_deref(), Some("src/item.ts"));
    assert!(notices.is_empty());
}

#[test]
fn reference_entries_are_bounded_and_paths_cannot_escape() {
    for (count, accepted) in [(16, true), (17, false)] {
        let references = (0..count).map(|index| serde_json::json!({"path": if index == 0 { "./package/config.json".to_owned() } else { format!("other{index}") }})).collect::<Vec<_>>();
        let (path, notices) = resolve(
            &[
                (
                    "tsconfig.json".to_owned(),
                    serde_json::json!({"references": references}).to_string(),
                ),
                (
                    "package/config.json".to_owned(),
                    r#"{"compilerOptions":{"paths":{"@/*":["src/*"]}}}"#.to_owned(),
                ),
                ("package/src/item.ts".to_owned(), "export {};".to_owned()),
            ],
            "package/use.ts",
            "@/item",
        );
        assert_eq!(path.as_deref(), if accepted { Some("package/src/item.ts") } else { None });
        assert_eq!(notices.is_empty(), accepted);
    }
    for reference in ["../escape", "/absolute", "C:/drive", "bad\\path", "%2e%2e/escape"] {
        let (path, notices) = resolve(
            &[(
                "tsconfig.json".to_owned(),
                serde_json::json!({"references": [{"path": reference}]}).to_string(),
            )],
            "package/use.ts",
            "@/item",
        );
        assert_eq!(path, None);
        assert_eq!(notices.len(), 1);
    }
}

#[test]
fn config_byte_limit_accepts_exactly_256_kib_and_rejects_one_more_byte() {
    let config = r#"{"compilerOptions":{"paths":{"@/*":["src/*"]}},"ignored":"https://example.test/escaped\"/*text*/"}"#;
    for (bytes, accepted) in [(256 * 1024, true), (256 * 1024 + 1, false)] {
        let config = format!("{config}{}", " ".repeat(bytes - config.len()));
        let (path, notices) = resolve(
            &[
                ("tsconfig.json".to_owned(), config),
                ("src/item.ts".to_owned(), "export {};".to_owned()),
            ],
            "use.ts",
            "@/item",
        );
        assert_eq!(path.as_deref(), if accepted { Some("src/item.ts") } else { None });
        assert_eq!(notices.is_empty(), accepted);
    }
}

#[test]
fn inherited_paths_use_the_defining_folder_until_base_url_overrides_it() {
    for (options, expected) in [("{}", "config/src/item.ts"), (r#"{"baseUrl":"."}"#, "src/item.ts")]
    {
        let (path, notices) = resolve(
            &[
                (
                    "tsconfig.json".to_owned(),
                    format!(r#"{{"extends":"./config/shared","compilerOptions":{options}}}"#),
                ),
                (
                    "config/shared.json".to_owned(),
                    r#"{"compilerOptions":{"paths":{"@/*":["src/*"]}}}"#.to_owned(),
                ),
                ("src/item.ts".to_owned(), "export {};".to_owned()),
                ("config/src/item.ts".to_owned(), "export {};".to_owned()),
            ],
            "use.ts",
            "@/item",
        );
        assert_eq!(path.as_deref(), Some(expected));
        assert!(notices.is_empty());
    }
}

#[test]
fn multi_file_extends_cycles_disable_aliases() {
    let (path, notices) = resolve(
        &[
            ("tsconfig.json".to_owned(), r#"{"extends":"./config/first"}"#.to_owned()),
            ("config/first.json".to_owned(), r#"{"extends":"./second"}"#.to_owned()),
            ("config/second.json".to_owned(), r#"{"extends":"../tsconfig"}"#.to_owned()),
        ],
        "use.ts",
        "@/item",
    );
    assert_eq!(path, None);
    assert_eq!(notices.len(), 1);
}

#[test]
fn repository_path_depth_is_bounded_before_config_reads() {
    for (depth, accepted) in [(128, true), (129, false)] {
        let target = format!("{}item", "part/".repeat(depth - 1));
        let config =
            serde_json::json!({"compilerOptions":{"paths":{"@/item":[target]}}}).to_string();
        let (path, notices) = resolve(&[("tsconfig.json".to_owned(), config)], "use.ts", "@/item");
        assert_eq!(path, None);
        assert_eq!(notices.is_empty(), accepted);
    }
}

#[test]
fn configs_and_targets_come_from_the_reviewed_revision() {
    let analysis = support::analyze_with_worktree(
        &[("tsconfig.json", r#"{"compilerOptions":{"paths":{"@/*":["committed/*","later/*"]}}}"#)],
        &[
            ("use.ts", "import '@/item';\n"),
            ("committed/item.ts", "export {};\n"),
            ("later/item.ts", "export {};\n"),
        ],
        &[
            ("tsconfig.json", r#"{"compilerOptions":{"paths":{"@/*":["working/*"]}}}"#),
            ("working/item.ts", "export {};\n"),
        ],
    );
    assert_eq!(analysis.files.len(), 3);
    let imports = analysis
        .relations
        .iter()
        .filter(|relation| relation.kind == ReviewRelationKind::ModuleImport)
        .collect::<Vec<_>>();
    assert_eq!(imports.len(), 1);
    let ReviewNodeId::File { file_id } = &imports[0].from_node_id else {
        panic!("import file");
    };
    assert_eq!(
        analysis.files.iter().find(|file| &file.id == file_id).expect("import target").path,
        "committed/item.ts"
    );
}

#[test]
fn config_read_limit_is_shared_and_exhaustion_remains_visible() {
    let sources = (0..130)
        .map(|index| (format!("folder{index:03}/use.ts"), "import '@/item';\n"))
        .chain([("src/item.ts".to_owned(), "export {};\n")])
        .collect::<Vec<_>>();
    let sources = sources.iter().map(|(path, text)| (path.as_str(), *text)).collect::<Vec<_>>();
    let analysis = analyze_changes(
        &[("tsconfig.json", r#"{"compilerOptions":{"paths":{"@/*":["src/*"]}}}"#)],
        &sources,
    );
    assert_eq!(analysis.files.len(), 131);
    assert_eq!(
        analysis
            .relations
            .iter()
            .filter(|relation| relation.kind == ReviewRelationKind::ModuleImport)
            .count(),
        127
    );
    assert!(analysis.summary.contains("Script aliases skipped"));
}
