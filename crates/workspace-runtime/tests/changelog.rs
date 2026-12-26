use workspace_runtime::changelog::{ChangelogCommit, group_commits};

#[test]
fn conventional_and_mixed_commits_group_by_type_and_scope_with_breaking_tickets() {
    let commits = vec![
        ChangelogCommit {
            oid: "first".to_owned(),
            message:
                "feat(ui)!: release view\n\nBREAKING CHANGE: old layout removed\nRefs PROJ-1702"
                    .to_owned(),
            is_merge: false,
        },
        ChangelogCommit {
            oid: "second".to_owned(),
            message: "fix(ui): render issue links (PROJ-1702, ABC-42)".to_owned(),
            is_merge: false,
        },
        ChangelogCommit {
            oid: "third".to_owned(),
            message: "maintenance without convention".to_owned(),
            is_merge: false,
        },
        ChangelogCommit {
            oid: "merge".to_owned(),
            message: "Merge branch feature".to_owned(),
            is_merge: true,
        },
    ];
    let population = commits.len();
    assert!(population > 0);
    let report = group_commits("v1", "v2", commits);

    assert_eq!(
        report.groups.iter().map(|group| group.commits.len()).sum::<usize>(),
        population - 1
    );
    assert_eq!(report.groups.len(), 3);
    assert_eq!(report.breaking_changes.len(), 1);
    assert_eq!(report.breaking_changes[0].breaking_note.as_deref(), Some("old layout removed"));
    let fixes = report.groups.iter().find(|group| group.kind == "fix").unwrap();
    assert_eq!(fixes.scope.as_deref(), Some("ui"));
    assert_eq!(fixes.commits[0].ticket_keys, ["PROJ-1702", "ABC-42"]);
    assert!(report.markdown.contains("## Breaking changes"));
    assert!(!report.markdown.contains("## merge"));
    assert!(report.markdown.contains("## other"));
}

#[test]
fn exported_markdown_escapes_untrusted_commit_links() {
    let commits = vec![ChangelogCommit {
        oid: "one".to_owned(),
        message: "feat(ui): [release](https://example.invalid)".to_owned(),
        is_merge: false,
    }];
    assert!(!commits.is_empty());
    let report = group_commits("v1", "v2", commits);
    assert_eq!(report.groups.len(), 1);
    assert!(report.markdown.contains("\\[release\\]\\(https://example.invalid\\)"));
}

#[test]
fn exported_markdown_escapes_terminal_controls_in_commit_text() {
    let commits = vec![ChangelogCommit {
        oid: "one".to_owned(),
        message: "feat(ui)!: deploy \u{1b}[31mred\u{1b}[0m\n\nBREAKING CHANGE: old\rview"
            .to_owned(),
        is_merge: false,
    }];
    assert!(!commits.is_empty());
    let report = group_commits("v1", "v2", commits);
    assert_eq!(report.groups.len(), 1);
    assert!(report.markdown.contains("deploy \\u{1b}\\[31mred\\u{1b}\\[0m"));
    assert!(report.markdown.contains("old\\rview"));
    assert!(!report.markdown.contains('\u{1b}'));
    assert!(!report.markdown.contains('\r'));
}

#[test]
fn merges_are_left_out_unless_alone_and_pull_request_numbers_stay() {
    let commit = |message: &str, is_merge: bool| ChangelogCommit {
        oid: message.to_owned(),
        message: message.to_owned(),
        is_merge,
    };
    let mixed = group_commits(
        "v1",
        "v2",
        vec![commit("fix: tidy (#123)", false), commit("Merge branch side", true)],
    );
    assert!(mixed.markdown.contains("- tidy (#123)\n"));
    assert!(!mixed.markdown.contains("Merge branch side"));
    let merged = group_commits("v1", "v2", vec![commit("Merge branch side", true)]);
    assert_eq!(merged.groups.len(), 1);
}

#[test]
fn merges_that_break_or_alone_name_a_pull_request_are_kept() {
    let commit = |message: &str, is_merge: bool| ChangelogCommit {
        oid: message.to_owned(),
        message: message.to_owned(),
        is_merge,
    };
    let report = group_commits(
        "v1",
        "v2",
        vec![
            commit("fix: tidy", false),
            commit("Merge pull request #12 from a/b\n\nNew view\n\nBREAKING CHANGE: x", true),
            commit("Merge branch 'c'\n\nFaster list\n\nSee merge request g/p!7", true),
            commit("Merge branch 'd'\n\nBREAKING-CHANGE: y", true),
        ],
    );
    assert!(report.markdown.contains("- New view (#12)\n"));
    assert!(report.markdown.contains("- Faster list (!7)\n"));
    assert_eq!(report.breaking_changes.len(), 2);
}
