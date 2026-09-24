pub mod common;
pub mod stack_interop_support;

use std::path::{Path, PathBuf};

use common::bare_remote::{BareRemoteFixture, MAIN_BRANCH};
use git2::Oid;
use git_engine::{
    confirm_foreign_stack_import, detect_foreign_stack, preview_foreign_stack_import,
};
use rusqlite::{params, Connection};
use shared_errors::StackRejection;
use shared_types::{
    ForeignStackTool, StackImportBindingHint, StackUnimportableItem, StackUnimportableReason,
};
use stack_interop_support::{
    assert_files_unchanged, assert_validation, branch_commit, edge_triples, file_states, git_dir,
    main_tip, node_names, ref_snapshot, repo_path, request, stack_rejection, IMPORTED_AT_UNIX_MS,
    PREVIEWED_AT_UNIX_MS,
};

const TOOL: ForeignStackTool = ForeignStackTool::Graphite;
const TOOL_LABEL: &str = "Graphite";
const DATABASE_FILE: &str = ".graphite_metadata.db";
const JOURNAL_FILE: &str = ".graphite_metadata.db-journal";
const WAL_FILE: &str = ".graphite_metadata.db-wal";
const CONFIG_FILE: &str = ".graphite_repo_config";
const PULL_REQUEST_INFO_FILE: &str = ".graphite_pr_info";
const CONFIRMED_MIGRATIONS: [&str; 3] = [
    "20260211_initial_schema",
    "20260212_add_validation_columns",
    "20260220_add_parent_head_revision",
];
const NEWER_MIGRATION: &str = "20260301_add_future_column";
const BRANCH_A: &str = "tree/a";
const BRANCH_B: &str = "tree/b";
const BRANCH_C: &str = "tree/c";
const BRANCH_D: &str = "second/d";
const ORPHAN_BRANCH: &str = "orphan/e";
const GHOST_PARENT: &str = "ghost/parent";
const LOST_CHILD: &str = "lost/child";
const LOST_PARENT: &str = "lost/parent";
const FROZEN_STATE: &str = "frozen";
const UNKNOWN_STATE: &str = "merged";
const TRUNK_RESULT: &str = "TRUNK";
const VALID_RESULT: &str = "VALID";
const UNKNOWN_RESULT: &str = "INVALID";
const STATE_FOUND: &str = "branch_metadata.state";
const VALIDATION_RESULT_FOUND: &str = "branch_metadata.validation_result";
const SUBMITTED_VERSION_FOUND: &str = "branch_metadata.last_submitted_version";
const PULL_REQUEST_INFO_FOUND: &str = ".graphite_pr_info";
const PULL_REQUEST_NUMBER: u64 = 11;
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
const CAPTURED_REPO_CONFIG: &str = include_str!("fixtures/stack_interop/graphite/repo_config.json");
const CAPTURED_PULL_REQUEST_INFO: &str =
    include_str!("fixtures/stack_interop/graphite/pr_info.json");
const CAPTURED_FEATURE_BRANCH: &str = "feature/one";
const CAPTURED_PULL_REQUEST_NUMBER: u64 = 9001;
const CAPTURED_TREE_SQL: &str = include_str!("fixtures/stack_interop/graphite/captured_tree.sql");
const CAPTURED_TREE_CONFIG: &str =
    include_str!("fixtures/stack_interop/graphite/captured_tree_config.json");
const CAPTURED_TREE_PR_INFO: &str =
    include_str!("fixtures/stack_interop/graphite/captured_tree_pr_info.json");
const CAPTURED_PARENT: &str = "capture-parent";
const CAPTURED_LEFT: &str = "capture-left";
const CAPTURED_RIGHT: &str = "capture-right";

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

fn pull_request_info(branch_name: &str, number: u64, head: Oid, base: Oid) -> serde_json::Value {
    serde_json::json!({
        "prNumber": number,
        "title": "fixture title",
        "body": "fixture body",
        "state": "OPEN",
        "reviewDecision": "REVIEW_REQUIRED",
        "isDraft": false,
        "headRefName": branch_name,
        "baseRefName": MAIN_BRANCH,
        "cliTrunk": MAIN_BRANCH,
        "isBaseRefGraphiteBase": false,
        "authorGithubHandle": "fixture-author",
        "url": "https://example.test/pull/11",
        "versions": [{
            "baseName": "former/base",
            "baseSha": base.to_string(),
            "headSha": head.to_string(),
            "createdAt": "2026-09-16T00:00:00.000Z",
            "isGraphiteGenerated": true,
            "authorGithubHandle": "fixture-author"
        }]
    })
}

fn write_pull_request_info(fixture: &BareRemoteFixture, infos: Vec<serde_json::Value>) {
    let document = serde_json::json!({ "prInfos": infos, "mergeabilityStatuses": [] });
    std::fs::write(
        git_dir(fixture).join(PULL_REQUEST_INFO_FILE),
        serde_json::to_vec(&document).unwrap(),
    )
    .unwrap();
}

fn schema_found(fixture: &BareRemoteFixture) -> String {
    match stack_rejection(detect_foreign_stack(repo_path(fixture), TOOL).unwrap_err()) {
        StackRejection::ForeignSchemaUnsupported { tool, found } => {
            assert_eq!(tool, TOOL_LABEL);
            found
        }
        other => panic!("expected an unsupported schema: {other:?}"),
    }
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
        (GHOST_PARENT, StackUnimportableReason::ShapeUnsupported),
        (LOST_CHILD, StackUnimportableReason::ParentMissing),
        (ORPHAN_BRANCH, StackUnimportableReason::ShapeUnsupported),
        (BRANCH_C, StackUnimportableReason::ForkMissing),
    ]
    .into_iter()
    .map(|(branch_name, reason)| StackUnimportableItem {
        branch_name: branch_name.to_string(),
        reason,
    })
    .collect();
    assert_eq!(expected_unimportable.len(), 4);
    assert_eq!(preview.unimportable, expected_unimportable);
    assert!(preview.binding_hints.is_empty());
    assert!(preview.frozen_branches.is_empty());

    let fan_out = &preview.stacks[1];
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
    let second = &preview.stacks[0];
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
fn newer_migration_is_reported_unsupported_while_gh_stack_still_imports() {
    let fixture = BareRemoteFixture::new("interop-graphite-newer");
    let tree = tree(&fixture);
    let rows = tree_rows(&fixture, &tree);
    let mut migrations = CONFIRMED_MIGRATIONS.to_vec();
    migrations.push(NEWER_MIGRATION);
    write_database(&fixture, &migrations, UNLOCKED, &rows);

    let rejection = stack_rejection(detect_foreign_stack(repo_path(&fixture), TOOL).unwrap_err());
    assert_eq!(
        rejection,
        StackRejection::ForeignSchemaUnsupported {
            tool: TOOL_LABEL.to_string(),
            found: NEWER_MIGRATION.to_string(),
        }
    );

    write_database(&fixture, &CONFIRMED_MIGRATIONS[..2], UNLOCKED, &rows);
    let rejection = stack_rejection(detect_foreign_stack(repo_path(&fixture), TOOL).unwrap_err());
    assert_eq!(
        rejection,
        StackRejection::ForeignSchemaUnsupported {
            tool: TOOL_LABEL.to_string(),
            found: CONFIRMED_MIGRATIONS[1].to_string(),
        }
    );

    let gh_stack = serde_json::json!({
        "schemaVersion": 1,
        "repository": "octo/fixture",
        "stacks": [{ "trunk": { "branch": MAIN_BRANCH }, "branches": [{ "branch": BRANCH_D }] }]
    });
    std::fs::write(git_dir(&fixture).join("gh-stack"), serde_json::to_vec(&gh_stack).unwrap())
        .unwrap();
    let preview = preview_foreign_stack_import(
        &request(&fixture, ForeignStackTool::GhStack),
        &[],
        PREVIEWED_AT_UNIX_MS,
    )
    .unwrap();
    assert_eq!(preview.stacks.len(), 1);
    assert_eq!(node_names(&preview.stacks[0]), [BRANCH_D]);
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
fn frozen_state_submitted_version_and_pull_request_info_reach_the_preview() {
    let fixture = BareRemoteFixture::new("interop-graphite-frozen-hints");
    let tree = tree(&fixture);
    let mut rows = tree_rows(&fixture, &tree);
    assert_eq!(rows[2].name, BRANCH_B);
    rows[2].state = Some(FROZEN_STATE);
    rows[2].submitted_version = Some(submitted_version(tree.b, tree.a, BRANCH_A).to_string());
    write_database(&fixture, &CONFIRMED_MIGRATIONS, UNLOCKED, &rows);
    write_pull_request_info(
        &fixture,
        vec![
            pull_request_info(BRANCH_B, PULL_REQUEST_NUMBER, tree.b, tree.a),
            pull_request_info(BRANCH_B, PULL_REQUEST_NUMBER, tree.b, tree.a),
            pull_request_info("former/base", PULL_REQUEST_NUMBER + 1, tree.a, tree.a),
        ],
    );
    let files = file_states(&[
        database_path(&fixture),
        git_dir(&fixture).join(CONFIG_FILE),
        git_dir(&fixture).join(PULL_REQUEST_INFO_FILE),
    ]);
    let refs = ref_snapshot(&fixture.local);
    let request = request(&fixture, TOOL);

    let preview = preview_foreign_stack_import(&request, &[], PREVIEWED_AT_UNIX_MS).unwrap();
    assert_eq!(preview.frozen_branches, [BRANCH_B]);
    assert_eq!(preview.stacks[1].frozen_branches, [BRANCH_B]);
    assert_eq!(
        preview.binding_hints,
        [StackImportBindingHint {
            branch_name: BRANCH_B.to_string(),
            change_request_number: PULL_REQUEST_NUMBER,
        }]
    );
    assert_eq!(node_names(&preview.stacks[1]), [BRANCH_A, BRANCH_B]);

    let plan =
        confirm_foreign_stack_import(&request, &[], &preview, &[], IMPORTED_AT_UNIX_MS).unwrap();
    assert_eq!(plan.imported_stacks.len(), 2);
    assert_eq!(plan.imported_stacks[1].frozen_branches, [BRANCH_B]);

    std::fs::remove_file(git_dir(&fixture).join(PULL_REQUEST_INFO_FILE)).unwrap();
    let rejection = stack_rejection(
        confirm_foreign_stack_import(&request, &[], &preview, &[], IMPORTED_AT_UNIX_MS)
            .unwrap_err(),
    );
    assert_eq!(rejection, StackRejection::ForeignStateChanged { tool: TOOL_LABEL.to_string() });
    assert_files_unchanged(&files[..2]);
    assert_eq!(ref_snapshot(&fixture.local), refs);
}

#[test]
fn unknown_state_validation_result_submitted_version_and_pull_request_keys_are_unsupported() {
    let fixture = BareRemoteFixture::new("interop-graphite-unknown-values");
    let tree = tree(&fixture);
    let info_path = git_dir(&fixture).join(PULL_REQUEST_INFO_FILE);
    let mut checked = 0_usize;

    let mut rows = tree_rows(&fixture, &tree);
    rows[2].state = Some(UNKNOWN_STATE);
    write_database(&fixture, &CONFIRMED_MIGRATIONS, UNLOCKED, &rows);
    assert_eq!(schema_found(&fixture), STATE_FOUND);
    checked += 1;

    let mut rows = tree_rows(&fixture, &tree);
    rows[2].validation_result = Some(UNKNOWN_RESULT);
    write_database(&fixture, &CONFIRMED_MIGRATIONS, UNLOCKED, &rows);
    assert_eq!(schema_found(&fixture), VALIDATION_RESULT_FOUND);
    checked += 1;

    let mut rows = tree_rows(&fixture, &tree);
    let mut version = submitted_version(tree.b, tree.a, BRANCH_A);
    version["future"] = serde_json::json!(true);
    rows[2].submitted_version = Some(version.to_string());
    write_database(&fixture, &CONFIRMED_MIGRATIONS, UNLOCKED, &rows);
    assert_eq!(schema_found(&fixture), SUBMITTED_VERSION_FOUND);
    checked += 1;

    let rows = tree_rows(&fixture, &tree);
    write_database(&fixture, &CONFIRMED_MIGRATIONS, UNLOCKED, &rows);
    let mut info = pull_request_info(BRANCH_B, PULL_REQUEST_NUMBER, tree.b, tree.a);
    info["future"] = serde_json::json!(true);
    write_pull_request_info(&fixture, vec![info]);
    assert_eq!(schema_found(&fixture), PULL_REQUEST_INFO_FOUND);
    std::fs::remove_file(&info_path).unwrap();
    checked += 1;

    assert_eq!(checked, 4);
    assert!(detect_foreign_stack(repo_path(&fixture), TOOL).unwrap().is_some());
}

#[test]
fn missing_config_foreign_trunk_mark_and_invalid_numbers_are_validation_errors() {
    let fixture = BareRemoteFixture::new("interop-graphite-validation");
    let tree = tree(&fixture);
    let config_path = git_dir(&fixture).join(CONFIG_FILE);

    let rows = tree_rows(&fixture, &tree);
    write_database(&fixture, &CONFIRMED_MIGRATIONS, UNLOCKED, &rows);
    std::fs::remove_file(&config_path).unwrap();
    assert_validation(detect_foreign_stack(repo_path(&fixture), TOOL).unwrap_err());

    let mut rows = tree_rows(&fixture, &tree);
    rows[2].validation_result = Some(TRUNK_RESULT);
    write_database(&fixture, &CONFIRMED_MIGRATIONS, UNLOCKED, &rows);
    assert_validation(detect_foreign_stack(repo_path(&fixture), TOOL).unwrap_err());

    let mut rows = tree_rows(&fixture, &tree);
    let mut version = submitted_version(tree.b, tree.a, BRANCH_A);
    version["headSha"] = serde_json::json!("not-an-oid");
    rows[2].submitted_version = Some(version.to_string());
    write_database(&fixture, &CONFIRMED_MIGRATIONS, UNLOCKED, &rows);
    assert_validation(detect_foreign_stack(repo_path(&fixture), TOOL).unwrap_err());

    let rows = tree_rows(&fixture, &tree);
    write_database(&fixture, &CONFIRMED_MIGRATIONS, UNLOCKED, &rows);
    write_pull_request_info(&fixture, vec![pull_request_info(BRANCH_B, 0, tree.b, tree.a)]);
    assert_validation(detect_foreign_stack(repo_path(&fixture), TOOL).unwrap_err());
}

#[test]
fn captured_repo_config_trunks_array_and_pull_request_versions_are_accepted() {
    let fixture = BareRemoteFixture::new("interop-graphite-captured");
    let main = main_tip(&fixture.local);
    let feature_one = branch_commit(&fixture.local, CAPTURED_FEATURE_BRANCH, main);
    let rows = vec![
        BranchRow {
            name: MAIN_BRANCH,
            parent: None,
            revision: None,
            children: &[CAPTURED_FEATURE_BRANCH],
            tip: Some(main),
            state: None,
            validation_result: Some(TRUNK_RESULT),
            submitted_version: None,
        },
        BranchRow {
            name: CAPTURED_FEATURE_BRANCH,
            parent: Some(MAIN_BRANCH),
            revision: Some(main),
            children: &[],
            tip: Some(feature_one),
            state: None,
            validation_result: Some(VALID_RESULT),
            submitted_version: None,
        },
    ];
    write_database(&fixture, &CONFIRMED_MIGRATIONS, UNLOCKED, &rows);
    std::fs::write(git_dir(&fixture).join(CONFIG_FILE), CAPTURED_REPO_CONFIG).unwrap();
    std::fs::write(git_dir(&fixture).join(PULL_REQUEST_INFO_FILE), CAPTURED_PULL_REQUEST_INFO)
        .unwrap();
    let files = file_states(&[
        database_path(&fixture),
        git_dir(&fixture).join(CONFIG_FILE),
        git_dir(&fixture).join(PULL_REQUEST_INFO_FILE),
    ]);
    let refs = ref_snapshot(&fixture.local);

    let detection = detect_foreign_stack(repo_path(&fixture), TOOL).unwrap().unwrap();
    assert_eq!(detection.format, "graphite-sqlite");
    assert_eq!(detection.version, CONFIRMED_MIGRATIONS[2]);

    let request = request(&fixture, TOOL);
    let preview = preview_foreign_stack_import(&request, &[], PREVIEWED_AT_UNIX_MS).unwrap();
    assert_eq!(preview.stacks.len(), 1);
    assert!(preview.unimportable.is_empty());
    assert!(preview.frozen_branches.is_empty());
    assert_eq!(node_names(&preview.stacks[0]), [CAPTURED_FEATURE_BRANCH]);
    assert_eq!(
        preview.binding_hints,
        [StackImportBindingHint {
            branch_name: CAPTURED_FEATURE_BRANCH.to_string(),
            change_request_number: CAPTURED_PULL_REQUEST_NUMBER,
        }]
    );

    let plan =
        confirm_foreign_stack_import(&request, &[], &preview, &[], IMPORTED_AT_UNIX_MS).unwrap();
    assert_eq!(plan.imported_stacks.len(), 1);

    assert_files_unchanged(&files);
    assert_eq!(ref_snapshot(&fixture.local), refs);
}

fn repository_files(directory: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(directory).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            files.extend(repository_files(&entry.path()));
        } else {
            files.push(entry.path());
        }
    }
    files.sort();
    files
}

#[test]
fn real_graphite_tree_corpus_is_confirmed_without_writes() {
    let fixture = BareRemoteFixture::new("interop-graphite-real-tree");
    let main = main_tip(&fixture.local);
    let parent = branch_commit(&fixture.local, CAPTURED_PARENT, main);
    let left = branch_commit(&fixture.local, CAPTURED_LEFT, parent);
    let right = branch_commit(&fixture.local, CAPTURED_RIGHT, parent);
    let sql = CAPTURED_TREE_SQL
        .replace("{{MAIN_OID}}", &main.to_string())
        .replace("{{PARENT_OID}}", &parent.to_string())
        .replace("{{LEFT_OID}}", &left.to_string())
        .replace("{{RIGHT_OID}}", &right.to_string());
    assert!(!sql.contains("{{"));
    let connection = Connection::open(database_path(&fixture)).unwrap();
    connection.execute_batch(&sql).unwrap();
    let row_count: usize =
        connection.query_row("SELECT COUNT(*) FROM branch_metadata", [], |row| row.get(0)).unwrap();
    assert_eq!(row_count, 4);
    connection.close().unwrap();
    std::fs::write(git_dir(&fixture).join(CONFIG_FILE), CAPTURED_TREE_CONFIG).unwrap();
    std::fs::write(git_dir(&fixture).join(PULL_REQUEST_INFO_FILE), CAPTURED_TREE_PR_INFO).unwrap();
    let paths = repository_files(git_dir(&fixture));
    assert!(paths.contains(&database_path(&fixture)));
    assert!(paths.contains(&git_dir(&fixture).join(CONFIG_FILE)));
    assert!(paths.contains(&git_dir(&fixture).join(PULL_REQUEST_INFO_FILE)));
    let files = file_states(&paths);
    let refs = ref_snapshot(&fixture.local);
    assert!(!refs.is_empty());
    let detection = detect_foreign_stack(repo_path(&fixture), TOOL).unwrap().unwrap();
    assert_eq!(detection.format, "graphite-sqlite");
    assert_eq!(detection.version, CONFIRMED_MIGRATIONS[2]);
    let request = request(&fixture, TOOL);
    let preview = preview_foreign_stack_import(&request, &[], PREVIEWED_AT_UNIX_MS).unwrap();
    assert_eq!(preview.stacks.len(), 1);
    assert_eq!(preview.stacks[0].nodes.len(), row_count - 1);
    let mut branches = node_names(&preview.stacks[0]);
    branches.sort();
    assert_eq!(branches, [CAPTURED_LEFT, CAPTURED_PARENT, CAPTURED_RIGHT]);
    let expected_edges = vec![
        (CAPTURED_LEFT.to_string(), CAPTURED_PARENT.to_string(), parent.to_string()),
        (CAPTURED_PARENT.to_string(), MAIN_BRANCH.to_string(), main.to_string()),
        (CAPTURED_RIGHT.to_string(), CAPTURED_PARENT.to_string(), parent.to_string()),
    ];
    assert_eq!(edge_triples(&preview.stacks[0]), expected_edges);
    assert!(preview.unimportable.is_empty());
    assert!(preview.binding_hints.is_empty());
    assert!(preview.frozen_branches.is_empty());
    let plan =
        confirm_foreign_stack_import(&request, &[], &preview, &[], IMPORTED_AT_UNIX_MS).unwrap();
    assert_eq!(plan.imported_stacks.len(), preview.stacks.len());
    assert_eq!(node_names(&plan.imported_stacks[0]), node_names(&preview.stacks[0]));
    assert_eq!(edge_triples(&plan.imported_stacks[0]), expected_edges);
    assert_eq!(plan.record.snapshot, preview.snapshot);
    assert_files_unchanged(&files);
    assert_eq!(repository_files(git_dir(&fixture)), paths);
    assert_eq!(ref_snapshot(&fixture.local), refs);
    assert!(!git_dir(&fixture).join(JOURNAL_FILE).exists());
    assert!(!git_dir(&fixture).join(WAL_FILE).exists());
}
