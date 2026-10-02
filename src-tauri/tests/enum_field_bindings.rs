#[test]
fn enum_fields_match_the_serde_wire_names() {
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("bindings.ts");
    ngg::specta_builder().export(ngg::specta_typescript_config(), &output).unwrap();
    let bindings = std::fs::read_to_string(output).unwrap();
    let declarations: Vec<_> =
        bindings.lines().filter(|line| line.starts_with("export type ")).collect();
    assert!(declarations.len() > 10);
    let families = [
        ("HistoryEdit", vec!["commitOid"]),
        (
            "DestructiveOperation",
            vec!["branchName", "targetOid", "commitOid", "mainlineParentIndex", "worktreePath"],
        ),
        ("ConsequenceBlocker", vec!["worktreePath", "branchName", "commitOid"]),
        ("AnchorResolution", vec!["lineShift"]),
        ("TrackerConnectOutcome", vec!["metadataError", "cleanupError"]),
    ];
    for (name, fields) in families {
        let matched: Vec<_> = declarations
            .iter()
            .filter(|line| line.starts_with(&format!("export type {name} =")))
            .collect();
        assert_eq!(matched.len(), 1, "{name}");
        let declaration = matched[0];
        for field in fields {
            assert!(declaration.contains(&format!("{field}:")), "{name}.{field}");
        }
        for field in [
            "commit_oid",
            "branch_name",
            "target_oid",
            "mainline_parent_index",
            "worktree_path",
            "line_shift",
        ] {
            assert!(!declaration.contains(field), "{name}.{field}");
        }
    }
}
