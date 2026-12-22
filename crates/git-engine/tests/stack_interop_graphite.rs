use crate::common;
use crate::stack_interop_support;

use std::path::PathBuf;

use common::bare_remote::{BareRemoteFixture, MAIN_BRANCH};
use git_engine::FOREIGN_STACK_JSON_MAX_BYTES;
use git_engine::{
    confirm_foreign_stack_import, detect_foreign_stack, preview_foreign_stack_import,
};
use git2::Oid;
use rusqlite::{Connection, params};
use shared_errors::StackRejection;
use shared_types::{ForeignStackTool, StackUnimportableItem, StackUnimportableReason};
use stack_interop_support::{
    IMPORTED_AT_UNIX_MS, PREVIEWED_AT_UNIX_MS, assert_files_unchanged, assert_validation,
    branch_commit, edge_triples, file_states, git_dir, install_graphite_ref_capture, main_tip,
    node_names, ref_snapshot, repo_path, request, stack_rejection,
};

const TOOL: ForeignStackTool = ForeignStackTool::Graphite;
const TOOL_LABEL: &str = "Graphite";
const DATABASE_FILE: &str = ".graphite_metadata.db";
const JOURNAL_FILE: &str = ".graphite_metadata.db-journal";
const WAL_FILE: &str = ".graphite_metadata.db-wal";
const CONFIG_FILE: &str = ".graphite_repo_config";
const CONFIRMED_MIGRATIONS: [&str; 3] = [
    "20260211_initial_schema",
    "20260212_add_validation_columns",
    "20260220_add_parent_head_revision",
];
const BRANCH_A: &str = "tree/a";
const BRANCH_B: &str = "tree/b";
const BRANCH_C: &str = "tree/c";
const BRANCH_D: &str = "second/d";
const ORPHAN_BRANCH: &str = "orphan/e";
const GHOST_PARENT: &str = "ghost/parent";
const LOST_CHILD: &str = "lost/child";
const LOST_PARENT: &str = "lost/parent";
const TRUNK_RESULT: &str = "TRUNK";
const VALID_RESULT: &str = "VALID";
const SUBMITTED_VERSION_NUMBER: u64 = 4;
const SCHEMA_SQL: &str = "
    CREATE TABLE kysely_migration (name VARCHAR(255) NOT NULL PRIMARY KEY, timestamp VARCHAR(255) NOT NULL);
    CREATE TABLE kysely_migration_lock (id VARCHAR(255) NOT NULL PRIMARY KEY, is_locked INTEGER NOT NULL DEFAULT 0);
    CREATE TABLE branch_metadata (
        branch_name TEXT PRIMARY KEY NOT NULL,
        parent_branch_name TEXT,
        parent_branch_revision TEXT,
        last_submitted_version TEXT,
        state TEXT,
        children TEXT,
        branch_revision TEXT,
        validation_result TEXT,
        parent_head_revision TEXT
    );
";
const INSERT_MIGRATION: &str = "INSERT INTO kysely_migration (name, timestamp) VALUES (?1, ?2)";
const INSERT_LOCK: &str = "INSERT INTO kysely_migration_lock (id, is_locked) VALUES (?1, ?2)";
const INSERT_BRANCH: &str = "INSERT INTO branch_metadata \
     (branch_name, parent_branch_name, parent_branch_revision, children, branch_revision, \
     state, validation_result, last_submitted_version) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)";
const MIGRATION_TIMESTAMP: &str = "2026-02-20T00:00:00.000Z";
const LOCK_ID: &str = "migration_lock";
const UNLOCKED: i64 = 0;
const LOCKED: i64 = 1;
const EXPECTED_BRANCH_ROWS: usize = 8;
const CAPTURED_PARENT: &str = "CI_add_report_generation";
const CAPTURED_CHILD: &str = "dependencies_try_overrides";
const CAPTURED_FIRST_ROOT: &str = "ABC-102-services-missing-from-report";
const CAPTURED_THIRD_ROOT: &str = "ABC-101-nested-report-hierarchy";
const CAPTURED_FOURTH_ROOT: &str = "fix-ci-with-package-feed";
const CAPTURED_REF_COUNT: usize = 6;
const CAPTURED_STACK_COUNT: usize = 4;
const FAN_OUT_STACK: usize = 0;
const SECOND_ROOT_STACK: usize = 1;
const GRAPHITE_REF_PREFIX: &str = "refs/branch-metadata/";
const GRAPHITE_REF_LOG: &str = "Graphite test metadata";
const OVERSIZED_BLOB_EXTRA_BYTES: usize = 1;
const GRAPH_REJECTION_CASES: usize = 2;
const INVALID_NAME_CASES: usize = 2;
const SINGLE_METADATA_REF: usize = 1;
const CYCLE_METADATA_REFS: usize = 2;
const INVALID_BRANCH_NAME: &str = "invalid..branch";

struct Tree {
    a: Oid,
    b: Oid,
    c: Oid,
    d: Oid,
}

struct BranchRow<'a> {
    name: &'a str,
    parent: Option<&'a str>,
    revision: Option<Oid>,
    children: &'a [&'a str],
    tip: Option<Oid>,
    state: Option<&'a str>,
    validation_result: Option<&'a str>,
    submitted_version: Option<String>,
}

fn tree(fixture: &BareRemoteFixture) -> Tree {
    let repo = &fixture.local;
    let main = main_tip(repo);
    let a = branch_commit(repo, BRANCH_A, main);
    let b = branch_commit(repo, BRANCH_B, a);
    let c = branch_commit(repo, BRANCH_C, a);
    let d = branch_commit(repo, BRANCH_D, main);
    branch_commit(repo, ORPHAN_BRANCH, main);
    Tree { a, b, c, d }
}

fn database_path(fixture: &BareRemoteFixture) -> PathBuf {
    git_dir(fixture).join(DATABASE_FILE)
}

fn tree_rows(fixture: &BareRemoteFixture, tree: &Tree) -> Vec<BranchRow<'static>> {
    let main = main_tip(&fixture.local);
    vec![
        BranchRow {
            name: MAIN_BRANCH,
            parent: None,
            revision: None,
            children: &[BRANCH_A, BRANCH_D],
            tip: Some(main),
            state: None,
            validation_result: Some(TRUNK_RESULT),
            submitted_version: None,
        },
        BranchRow {
            name: BRANCH_A,
            parent: Some(MAIN_BRANCH),
            revision: Some(main),
            children: &[BRANCH_B, BRANCH_C],
            tip: Some(tree.a),
            state: None,
            validation_result: Some(VALID_RESULT),
            submitted_version: None,
        },
        BranchRow {
            name: BRANCH_B,
            parent: Some(BRANCH_A),
            revision: Some(tree.a),
            children: &[],
            tip: Some(tree.b),
            state: None,
            validation_result: Some(VALID_RESULT),
            submitted_version: None,
        },
        BranchRow {
            name: BRANCH_C,
            parent: Some(BRANCH_A),
            revision: None,
            children: &[],
            tip: Some(tree.c),
            state: None,
            validation_result: Some(VALID_RESULT),
            submitted_version: None,
        },
        BranchRow {
            name: BRANCH_D,
            parent: Some(MAIN_BRANCH),
            revision: Some(main),
            children: &[],
            tip: Some(tree.d),
            state: None,
            validation_result: Some(VALID_RESULT),
            submitted_version: None,
        },
        BranchRow {
            name: ORPHAN_BRANCH,
            parent: Some(GHOST_PARENT),
            revision: Some(main),
            children: &[GHOST_PARENT],
            tip: None,
            state: None,
            validation_result: None,
            submitted_version: None,
        },
        BranchRow {
            name: GHOST_PARENT,
            parent: Some(ORPHAN_BRANCH),
            revision: None,
            children: &[ORPHAN_BRANCH],
            tip: None,
            state: None,
            validation_result: None,
            submitted_version: None,
        },
        BranchRow {
            name: LOST_CHILD,
            parent: Some(LOST_PARENT),
            revision: Some(main),
            children: &[],
            tip: None,
            state: None,
            validation_result: None,
            submitted_version: None,
        },
    ]
}

fn write_database(
    fixture: &BareRemoteFixture,
    migrations: &[&str],
    lock: i64,
    rows: &[BranchRow<'_>],
) {
    let path = database_path(fixture);
    let _ = std::fs::remove_file(&path);
    let connection = Connection::open(&path).unwrap();
    connection.execute_batch(SCHEMA_SQL).unwrap();
    for migration in migrations {
        connection.execute(INSERT_MIGRATION, params![migration, MIGRATION_TIMESTAMP]).unwrap();
    }
    connection.execute(INSERT_LOCK, params![LOCK_ID, lock]).unwrap();
    for row in rows {
        let children = serde_json::to_string(row.children).unwrap();
        connection
            .execute(
                INSERT_BRANCH,
                params![
                    row.name,
                    row.parent,
                    row.revision.map(|oid| oid.to_string()),
                    children,
                    row.tip.map(|oid| oid.to_string()),
                    row.state,
                    row.validation_result,
                    row.submitted_version
                ],
            )
            .unwrap();
    }
    connection.close().unwrap();
    std::fs::write(
        git_dir(fixture).join(CONFIG_FILE),
        br#"{"trunk":"main","lastFetchedFeatureFlagsInMs":1}"#,
    )
    .unwrap();
}

fn submitted_version(head: Oid, base: Oid, base_name: &str) -> serde_json::Value {
    serde_json::json!({
        "headSha": head.to_string(),
        "baseSha": base.to_string(),
        "baseName": base_name,
        "versionNumber": SUBMITTED_VERSION_NUMBER
    })
}

fn write_tree(fixture: &BareRemoteFixture) -> Tree {
    let tree = tree(fixture);
    let rows = tree_rows(fixture, &tree);
    assert_eq!(rows.len(), EXPECTED_BRANCH_ROWS);
    write_database(fixture, &CONFIRMED_MIGRATIONS, UNLOCKED, &rows);
    tree
}

#[test]
fn tree_with_two_roots_is_previewed_and_confirmed_without_writes_and_requires_recorded_forks() {
    let fixture = BareRemoteFixture::new("interop-graphite-tree");
    let tree = write_tree(&fixture);
    let main = main_tip(&fixture.local);
    let files = file_states(&[database_path(&fixture), git_dir(&fixture).join(CONFIG_FILE)]);
    let refs = ref_snapshot(&fixture.local);

    let detection = detect_foreign_stack(repo_path(&fixture), TOOL).unwrap().unwrap();
    assert_eq!(detection.format, "graphite-sqlite");
    assert_eq!(detection.version, CONFIRMED_MIGRATIONS[2]);

    let request = request(&fixture, TOOL);
    let preview = preview_foreign_stack_import(&request, &[], PREVIEWED_AT_UNIX_MS).unwrap();
    assert_eq!(preview.stacks.len(), 2);
    let expected_unimportable: Vec<StackUnimportableItem> = [
        (GHOST_PARENT, ORPHAN_BRANCH, StackUnimportableReason::ShapeUnsupported),
        (LOST_CHILD, LOST_PARENT, StackUnimportableReason::ParentMissing),
        (ORPHAN_BRANCH, GHOST_PARENT, StackUnimportableReason::ShapeUnsupported),
        (BRANCH_C, BRANCH_A, StackUnimportableReason::ForkMissing),
    ]
    .into_iter()
    .map(|(branch_name, parent_branch, reason)| StackUnimportableItem {
        branch_name: branch_name.to_string(),
        parent_branch: Some(parent_branch.to_string()),
        reason,
    })
    .collect();
    assert_eq!(expected_unimportable.len(), 4);
    assert_eq!(preview.unimportable, expected_unimportable);
    assert!(preview.binding_hints.is_empty());
    assert!(preview.frozen_branches.is_empty());

    let fan_out = &preview.stacks[FAN_OUT_STACK];
    assert_eq!(node_names(fan_out), [BRANCH_A, BRANCH_B]);
    assert!(!fan_out.nodes.iter().any(|node| node.branch_name == BRANCH_C));
    assert!(!fan_out.nodes.iter().any(|node| node.tip_oid == tree.c.to_string()));
    assert_eq!(
        edge_triples(fan_out),
        [
            (BRANCH_A.to_string(), MAIN_BRANCH.to_string(), main.to_string()),
            (BRANCH_B.to_string(), BRANCH_A.to_string(), tree.a.to_string()),
        ]
    );
    let second = &preview.stacks[SECOND_ROOT_STACK];
    assert_eq!(node_names(second), [BRANCH_D]);
    assert_eq!(second.nodes[0].tip_oid, tree.d.to_string());
    assert_ne!(fan_out.id, second.id);

    let plan =
        confirm_foreign_stack_import(&request, &[], &preview, &[], IMPORTED_AT_UNIX_MS).unwrap();
    assert_eq!(plan.imported_stacks.len(), 2);
    assert_eq!(plan.record.snapshot, preview.snapshot);

    assert_files_unchanged(&files);
    assert_eq!(ref_snapshot(&fixture.local), refs);
    for sidecar in [JOURNAL_FILE, WAL_FILE] {
        assert!(!git_dir(&fixture).join(sidecar).exists());
    }
}

#[test]
fn non_empty_journal_wal_or_held_migration_lock_reports_busy() {
    let fixture = BareRemoteFixture::new("interop-graphite-busy");
    let tree = tree(&fixture);
    let rows = tree_rows(&fixture, &tree);
    let busy = StackRejection::ForeignToolBusy { tool: TOOL_LABEL.to_string() };

    write_database(&fixture, &CONFIRMED_MIGRATIONS, UNLOCKED, &rows);
    let journal = git_dir(&fixture).join(JOURNAL_FILE);
    std::fs::write(&journal, []).unwrap();
    assert!(detect_foreign_stack(repo_path(&fixture), TOOL).unwrap().is_some());
    std::fs::write(&journal, b"hot journal").unwrap();
    let rejection = stack_rejection(detect_foreign_stack(repo_path(&fixture), TOOL).unwrap_err());
    assert_eq!(rejection, busy);
    std::fs::remove_file(&journal).unwrap();

    let wal = git_dir(&fixture).join(WAL_FILE);
    std::fs::write(&wal, b"wal frames").unwrap();
    let rejection = stack_rejection(detect_foreign_stack(repo_path(&fixture), TOOL).unwrap_err());
    assert_eq!(rejection, busy);
    std::fs::remove_file(&wal).unwrap();

    write_database(&fixture, &CONFIRMED_MIGRATIONS, LOCKED, &rows);
    let rejection = stack_rejection(detect_foreign_stack(repo_path(&fixture), TOOL).unwrap_err());
    assert_eq!(rejection, busy);
}

#[test]
fn children_disagreeing_with_parents_and_malformed_files_are_rejected() {
    let fixture = BareRemoteFixture::new("interop-graphite-malformed");
    let tree = tree(&fixture);
    let mut rows = tree_rows(&fixture, &tree);
    rows[1].children = &[BRANCH_B];
    write_database(&fixture, &CONFIRMED_MIGRATIONS, UNLOCKED, &rows);
    assert_validation(detect_foreign_stack(repo_path(&fixture), TOOL).unwrap_err());

    let rows = tree_rows(&fixture, &tree);
    write_database(&fixture, &CONFIRMED_MIGRATIONS, UNLOCKED, &rows);
    std::fs::write(git_dir(&fixture).join(CONFIG_FILE), br#"{"trunk":"main","unknown":true}"#)
        .unwrap();
    assert_validation(detect_foreign_stack(repo_path(&fixture), TOOL).unwrap_err());

    std::fs::write(database_path(&fixture), b"not a database at all").unwrap();
    assert_validation(detect_foreign_stack(repo_path(&fixture), TOOL).unwrap_err());
}

#[test]
fn real_graphite_ref_corpus_imports_parent_chain_in_recorded_order() {
    let fixture = BareRemoteFixture::new("interop-graphite-real-refs");
    let metadata_paths = install_graphite_ref_capture(&fixture);
    assert_eq!(metadata_paths.len(), CAPTURED_REF_COUNT + 1);
    let files = file_states(&metadata_paths);
    let refs = ref_snapshot(&fixture.local);
    let detection = detect_foreign_stack(repo_path(&fixture), TOOL).unwrap().unwrap();
    assert_eq!(detection.location, "refs/branch-metadata/");
    assert_eq!(detection.format, "graphite-branch-metadata-json");
    let request = request(&fixture, TOOL);
    let preview = preview_foreign_stack_import(&request, &[], PREVIEWED_AT_UNIX_MS).unwrap();
    assert_eq!(preview.stacks.len(), CAPTURED_STACK_COUNT);
    assert!(preview.unimportable.is_empty());
    assert!(preview.stacks.iter().all(|stack| stack.trunk_branch == MAIN_BRANCH));
    assert_eq!(node_names(&preview.stacks[0]), [CAPTURED_FIRST_ROOT]);
    assert_eq!(node_names(&preview.stacks[1]), [CAPTURED_PARENT, CAPTURED_CHILD]);
    assert_eq!(node_names(&preview.stacks[2]), [CAPTURED_THIRD_ROOT]);
    assert_eq!(node_names(&preview.stacks[3]), [CAPTURED_FOURTH_ROOT]);
    let parent = fixture.local.refname_to_id(&format!("refs/heads/{CAPTURED_PARENT}")).unwrap();
    assert_eq!(
        edge_triples(&preview.stacks[1]),
        [
            (
                CAPTURED_PARENT.to_string(),
                MAIN_BRANCH.to_string(),
                main_tip(&fixture.local).to_string()
            ),
            (CAPTURED_CHILD.to_string(), CAPTURED_PARENT.to_string(), parent.to_string()),
        ]
    );
    let plan =
        confirm_foreign_stack_import(&request, &[], &preview, &[], IMPORTED_AT_UNIX_MS).unwrap();
    assert_eq!(plan.imported_stacks.len(), CAPTURED_STACK_COUNT);
    assert_files_unchanged(&files);
    assert_eq!(ref_snapshot(&fixture.local), refs);
}

fn write_ref_metadata(fixture: &BareRemoteFixture, name: &str, metadata: serde_json::Value) {
    let bytes = serde_json::to_vec(&metadata).unwrap();
    let oid = fixture.local.blob(&bytes).unwrap();
    fixture
        .local
        .reference(&format!("{GRAPHITE_REF_PREFIX}{name}"), oid, true, GRAPHITE_REF_LOG)
        .unwrap();
}

fn write_ref_config(fixture: &BareRemoteFixture) {
    std::fs::write(git_dir(fixture).join(CONFIG_FILE), br#"{"trunk":"main"}"#).unwrap();
}

fn assert_metadata_ref_count(fixture: &BareRemoteFixture, expected: usize) {
    let actual = fixture
        .local
        .references()
        .unwrap()
        .map(|reference| reference.unwrap())
        .filter(|reference| {
            reference.name().is_ok_and(|name| name.starts_with(GRAPHITE_REF_PREFIX))
        })
        .count();
    assert_eq!(actual, expected);
}

#[test]
fn oversized_graphite_ref_is_rejected_from_odb_header() {
    let fixture = BareRemoteFixture::new("interop-graphite-oversized-ref");
    let size = usize::try_from(FOREIGN_STACK_JSON_MAX_BYTES).unwrap() + OVERSIZED_BLOB_EXTRA_BYTES;
    let oid = fixture.local.blob(&vec![b' '; size]).unwrap();
    fixture
        .local
        .reference(&format!("{GRAPHITE_REF_PREFIX}{BRANCH_A}"), oid, true, GRAPHITE_REF_LOG)
        .unwrap();
    assert_metadata_ref_count(&fixture, SINGLE_METADATA_REF);
    assert_eq!(fixture.local.odb().unwrap().read_header(oid).unwrap().0, size);
    let error = detect_foreign_stack(repo_path(&fixture), TOOL).unwrap_err();
    match error {
        shared_errors::Error::Validation { reason } => {
            assert!(reason.contains("exceeds its size bound"));
        }
        other => panic!("expected oversized metadata rejection: {other:?}"),
    }
}

#[test]
fn graphite_ref_parent_cycles_and_dangling_parents_are_rejected() {
    let cases = [("cycle", BRANCH_B, Some(BRANCH_A)), ("dangling", GHOST_PARENT, None)];
    assert_eq!(cases.len(), GRAPH_REJECTION_CASES);
    for (label, parent, second_parent) in cases {
        let fixture = BareRemoteFixture::new(&format!("interop-graphite-ref-{label}"));
        write_ref_config(&fixture);
        write_ref_metadata(
            &fixture,
            BRANCH_A,
            serde_json::json!({"parentBranchName": parent, "children": second_parent.map(|_| vec![BRANCH_B])}),
        );
        if let Some(second_parent) = second_parent {
            write_ref_metadata(
                &fixture,
                BRANCH_B,
                serde_json::json!({"parentBranchName": second_parent, "children": [BRANCH_A]}),
            );
        }
        let expected_refs =
            if label == "cycle" { CYCLE_METADATA_REFS } else { SINGLE_METADATA_REF };
        assert_metadata_ref_count(&fixture, expected_refs);
        let rejection =
            stack_rejection(detect_foreign_stack(repo_path(&fixture), TOOL).unwrap_err());
        match label {
            "cycle" => assert!(matches!(rejection, StackRejection::CycleDetected { .. })),
            "dangling" => assert_eq!(
                rejection,
                StackRejection::DanglingParent {
                    branch_name: BRANCH_A.to_string(),
                    parent_branch: GHOST_PARENT.to_string(),
                }
            ),
            other => panic!("unexpected graph case: {other}"),
        }
    }
}

#[test]
fn graphite_ref_parent_and_child_names_are_validated_during_parsing() {
    let cases = [
        ("parent", serde_json::json!({"parentBranchName": INVALID_BRANCH_NAME})),
        ("child", serde_json::json!({"children": [INVALID_BRANCH_NAME]})),
    ];
    assert_eq!(cases.len(), INVALID_NAME_CASES);
    for (label, metadata) in cases {
        let fixture = BareRemoteFixture::new(&format!("interop-graphite-invalid-{label}"));
        write_ref_metadata(&fixture, BRANCH_A, metadata);
        assert_metadata_ref_count(&fixture, SINGLE_METADATA_REF);
        let error = detect_foreign_stack(repo_path(&fixture), TOOL).unwrap_err();
        match error {
            shared_errors::Error::Validation { reason } => {
                assert!(reason.contains("invalid local branch name"));
            }
            other => panic!("expected invalid branch name rejection: {other:?}"),
        }
    }
}

#[test]
fn ngg_926_reoffer_preserves_rejected_existing_branches_without_membership_choices() {
    let fixture = BareRemoteFixture::new("interop-graphite-reoffer-rejected");
    write_tree(&fixture);
    let request = request(&fixture, TOOL);
    let first = preview_foreign_stack_import(&request, &[], PREVIEWED_AT_UNIX_MS).unwrap();
    assert_eq!(first.stacks.len(), 2);
    let existing = confirm_foreign_stack_import(&request, &[], &first, &[], IMPORTED_AT_UNIX_MS)
        .unwrap()
        .imported_stacks;
    assert_eq!(node_names(&existing[FAN_OUT_STACK]), [BRANCH_A, BRANCH_B]);
    let connection = Connection::open(database_path(&fixture)).unwrap();
    let updated = connection
        .execute(
            "UPDATE branch_metadata SET parent_branch_revision = NULL WHERE branch_name = ?1",
            params![BRANCH_B],
        )
        .unwrap();
    assert_eq!(updated, 1);
    drop(connection);

    let preview = preview_foreign_stack_import(&request, &existing, PREVIEWED_AT_UNIX_MS).unwrap();
    assert_eq!(preview.stacks.len(), 2);
    assert_eq!(preview.unimportable.len(), first.unimportable.len() + updated);
    assert!(preview.unimportable.iter().any(|item| item.branch_name == BRANCH_B));
    assert!(preview.membership_choices.is_empty());
    let plan =
        confirm_foreign_stack_import(&request, &existing, &preview, &[], IMPORTED_AT_UNIX_MS)
            .unwrap();
    assert_eq!(plan.imported_stacks.len(), existing.len());
    assert_eq!(node_names(&plan.imported_stacks[FAN_OUT_STACK]), [BRANCH_A, BRANCH_B]);
}
