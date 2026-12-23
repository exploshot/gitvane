#![allow(dead_code)]

#[path = "../src/script_paths.rs"]
mod script_paths;
#[path = "../src/tokens.rs"]
mod tokens;

use git_engine::RevisionBlobSource;
use script_paths::ScriptPaths;
use test_support::{commit_worktree, write_files};

fn resolve(
    files: &[(String, String)],
    importer: &str,
    specifier: &str,
) -> (Option<String>, Vec<String>) {
    let (directory, repository) = test_support::repository();
    let borrowed =
        files.iter().map(|(path, text)| (path.as_str(), text.as_str())).collect::<Vec<_>>();
    write_files(directory.path(), &borrowed);
    let revision = commit_worktree(&repository, "config fixture");
    let source = RevisionBlobSource::open(directory.path().to_str().expect("fixture path"))
        .expect("revision source");
    let reader = source.revision(&revision).expect("revision reader");
    assert!(reader.path_entry_exists("tsconfig.json").expect("fixture config is present"));
    let mut notices = Vec::new();
    let result = ScriptPaths::default()
        .resolve(&reader, importer, specifier, &mut notices)
        .expect("bounded resolution");
    (result, notices)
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
fn config_read_budget_is_shared_across_importers_and_reports_exhaustion() {
    let (directory, repository) = test_support::repository();
    write_files(
        directory.path(),
        &[
            ("tsconfig.json", r#"{"compilerOptions":{"paths":{"@/*":["src/*"]}}}"#),
            ("src/item.ts", "export {};"),
        ],
    );
    let revision = commit_worktree(&repository, "read budget");
    let source =
        RevisionBlobSource::open(directory.path().to_str().expect("fixture path")).expect("source");
    let reader = source.revision(&revision).expect("reader");
    let mut paths = ScriptPaths::default();
    let mut resolved = 0;
    for index in 0..256 {
        let mut notices = Vec::new();
        let path = paths
            .resolve(&reader, &format!("folder{index}/use.ts"), "@/item", &mut notices)
            .expect("resolve");
        if index < 255 {
            assert_eq!(path.as_deref(), Some("src/item.ts"));
            assert!(notices.is_empty());
            resolved += 1;
        } else {
            assert_eq!(path, None);
            assert_eq!(notices.len(), 1);
        }
    }
    assert_eq!(resolved, 255);
}

#[test]
fn config_and_target_reads_use_the_reviewed_revision() {
    let (directory, repository) = test_support::repository();
    write_files(
        directory.path(),
        &[
            ("tsconfig.json", r#"{"compilerOptions":{"paths":{"@/*":["committed/*","later/*"]}}}"#),
            ("committed/item.ts", "export {};"),
            ("later/item.ts", "export {};"),
        ],
    );
    let revision = commit_worktree(&repository, "reviewed configuration");
    write_files(
        directory.path(),
        &[
            ("tsconfig.json", r#"{"compilerOptions":{"paths":{"@/*":["working/*"]}}}"#),
            ("working/item.ts", "export {};"),
        ],
    );
    let source =
        RevisionBlobSource::open(directory.path().to_str().expect("fixture path")).expect("source");
    let reader = source.revision(&revision).expect("reader");
    let mut notices = Vec::new();
    let path =
        ScriptPaths::default().resolve(&reader, "use.ts", "@/item", &mut notices).expect("resolve");
    assert_eq!(path.as_deref(), Some("committed/item.ts"));
    assert!(notices.is_empty());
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
fn repeated_import_work_is_bounded_and_reported() {
    let (directory, repository) = test_support::repository();
    write_files(directory.path(), &[("item.ts", "export {};")]);
    let revision = commit_worktree(&repository, "lookup budget");
    let source =
        RevisionBlobSource::open(directory.path().to_str().expect("fixture path")).expect("source");
    let reader = source.revision(&revision).expect("reader");
    let mut paths = ScriptPaths::default();
    let mut resolved = 0;
    for index in 0..=65_536 {
        let mut notices = Vec::new();
        let path = paths.resolve(&reader, "use.ts", "./item.ts", &mut notices).expect("resolve");
        if index < 65_536 {
            assert_eq!(path.as_deref(), Some("item.ts"));
            assert!(notices.is_empty());
            resolved += 1;
        } else {
            assert_eq!(path, None);
            assert_eq!(notices.len(), 1);
        }
    }
    assert_eq!(resolved, 65_536);
}
