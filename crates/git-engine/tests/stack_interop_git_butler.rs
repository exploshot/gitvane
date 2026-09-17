pub mod common;
pub mod stack_interop_support;

use std::path::PathBuf;

use common::bare_remote::{BareRemoteFixture, MAIN_BRANCH, ORIGIN};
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

const TOOL: ForeignStackTool = ForeignStackTool::GitButler;
const TOOL_LABEL: &str = "GitButler";
const STORAGE_DIR: &str = "gitbutler";
const DATABASE_FILE: &str = "but.sqlite";
const WAL_FILE: &str = "but.sqlite-wal";
const REQUIRED_MIGRATION: &str = "20260219130000";
const OLDER_MIGRATION: &str = "20250101000000";
const BRANCH_A: &str = "lane/a";
const BRANCH_B: &str = "lane/b";
const BRANCH_C: &str = "other/c";
const ARCHIVED_BRANCH: &str = "lane/archived";
const REMOTE_ONLY_TRUNK: &str = "remote-trunk";
const FIRST_STACK_ID: &str = "0f6b1c9e-first";
const SECOND_STACK_ID: &str = "7a2d4e11-second";
const SQLITE_WRITE_VERSION_OFFSET: usize = 18;
const SQLITE_WAL_VERSION: u8 = 2;
const UNSUPPORTED_USER_VERSION: i64 = 1;
const UPSTREAM_VIRTUAL_BRANCHES: &str =
    include_str!("fixtures/stack_interop/git_butler/virtual_branches.rs.txt");
const UPSTREAM_MIGRATION: &str = include_str!("fixtures/stack_interop/git_butler/migration.rs.txt");
const UPSTREAM_TABLES_START: &str = "\"CREATE TABLE `vb_state`";
const UPSTREAM_TABLES_END: &str = "\",\n)";
const UPSTREAM_MIGRATION_TABLE_START: &str =
    "\"CREATE TABLE IF NOT EXISTS __diesel_schema_migrations (";
const UPSTREAM_TABLE_NAMES: [&str; 4] =
    ["`vb_state`", "`vb_stacks`", "`vb_stack_heads`", "`vb_branch_targets`"];
const STORAGE_PATH_KEY: &str = "gitbutler.storagePath";
const HEADS_COLUMNS_FOUND: &str = "vb_stack_heads columns";
const STACKS_COLUMNS_FOUND: &str = "vb_stacks columns";
const REVIEW_ID_COLUMN: &str = "`review_id` TEXT,";
const PR_NUMBER_COLUMN: &str = "`pr_number` INTEGER,";
const INSERT_MIGRATION: &str = "INSERT INTO __diesel_schema_migrations (version) VALUES (?1)";
const INSERT_STATE: &str = "INSERT INTO vb_state (id, default_target_remote_name, \
     default_target_branch_name, default_target_sha) VALUES (1, ?1, ?2, ?3)";
const INSERT_STACK: &str =
    "INSERT INTO vb_stacks (id, sort_order, in_workspace) VALUES (?1, ?2, 1)";
const INSERT_HEAD: &str =
    "INSERT INTO vb_stack_heads (stack_id, position, name, head_sha, pr_number, archived) \
     VALUES (?1, ?2, ?3, ?4, ?5, ?6)";
const WAL_PRAGMA: &str = "PRAGMA journal_mode = WAL";
const PR_NUMBER: i64 = 42;
const ARCHIVED_PR_NUMBER: i64 = 41;
const ARCHIVED_FLAG: i64 = 1;
const UNKNOWN_ARCHIVED_FLAG: i64 = 2;
const FOREIGN_KEYS_PRAGMA: &str = "foreign_keys";

type StackHeadRecord = (&'static str, i64, &'static str, Oid, Option<i64>, i64);

struct Lanes {
    a: Oid,
    b: Oid,
    c: Oid,
    archived: Oid,
}

struct Fixture<'a> {
    user_version: i64,
    migration: &'a str,
    trunk: &'a str,
    stack_ids: &'a [&'a str],
    schema_edit: Option<(&'a str, &'a str)>,
    lane_pr_number: Option<i64>,
    archived_flag: i64,
}

fn lanes(fixture: &BareRemoteFixture) -> Lanes {
    let repo = &fixture.local;
    let main = main_tip(repo);
    let archived = branch_commit(repo, ARCHIVED_BRANCH, main);
    let a = branch_commit(repo, BRANCH_A, archived);
    let b = branch_commit(repo, BRANCH_B, a);
    let c = branch_commit(repo, BRANCH_C, main);
    Lanes { a, b, c, archived }
}

fn database_path(fixture: &BareRemoteFixture) -> PathBuf {
    git_dir(fixture).join(STORAGE_DIR).join(DATABASE_FILE)
}

fn supported<'a>() -> Fixture<'a> {
    Fixture {
        user_version: 0,
        migration: REQUIRED_MIGRATION,
        trunk: MAIN_BRANCH,
        stack_ids: &[FIRST_STACK_ID, SECOND_STACK_ID],
        schema_edit: None,
        lane_pr_number: Some(PR_NUMBER),
        archived_flag: ARCHIVED_FLAG,
    }
}

fn upstream_schema_sql() -> String {
    let tables_start = UPSTREAM_VIRTUAL_BRANCHES.find(UPSTREAM_TABLES_START).unwrap() + 1;
    let tables_end = UPSTREAM_VIRTUAL_BRANCHES[tables_start..].find(UPSTREAM_TABLES_END).unwrap();
    let tables = &UPSTREAM_VIRTUAL_BRANCHES[tables_start..tables_start + tables_end];
    for table in UPSTREAM_TABLE_NAMES {
        assert!(tables.contains(&format!("CREATE TABLE {table}(")), "{table}");
    }
    let migration_start = UPSTREAM_MIGRATION.find(UPSTREAM_MIGRATION_TABLE_START).unwrap() + 1;
    let migration_end = UPSTREAM_MIGRATION[migration_start..].find('"').unwrap();
    let migration_table = &UPSTREAM_MIGRATION[migration_start..migration_start + migration_end];
    assert!(migration_table.contains("version VARCHAR(50) PRIMARY KEY NOT NULL"));
    format!("{migration_table};\n{tables}")
}

fn edited_schema_sql(edit: Option<(&str, &str)>) -> String {
    let schema = upstream_schema_sql();
    match edit {
        Some((needle, replacement)) => {
            assert_eq!(schema.matches(needle).count(), 1, "{needle}");
            schema.replace(needle, replacement)
        }
        None => schema,
    }
}

fn write_database(fixture: &BareRemoteFixture, lanes: &Lanes, shape: &Fixture<'_>) {
    std::fs::create_dir_all(git_dir(fixture).join(STORAGE_DIR)).unwrap();
    let path = database_path(fixture);
    let _ = std::fs::remove_file(&path);
    let connection = Connection::open(&path).unwrap();
    let mode: String = connection.query_row(WAL_PRAGMA, [], |row| row.get(0)).unwrap();
    assert_eq!(mode, "wal");
    connection.execute_batch(&edited_schema_sql(shape.schema_edit)).unwrap();
    connection.pragma_update(None, FOREIGN_KEYS_PRAGMA, false).unwrap();
    connection.pragma_update(None, "user_version", shape.user_version).unwrap();
    for migration in [OLDER_MIGRATION, shape.migration] {
        connection.execute(INSERT_MIGRATION, params![migration]).unwrap();
    }
    connection
        .execute(INSERT_STATE, params![ORIGIN, shape.trunk, main_tip(&fixture.local).to_string()])
        .unwrap();
    for (sort_order, stack_id) in shape.stack_ids.iter().enumerate() {
        connection
            .execute(INSERT_STACK, params![stack_id, i64::try_from(sort_order).unwrap()])
            .unwrap();
    }
    let heads: [StackHeadRecord; 4] = [
        (SECOND_STACK_ID, 0, BRANCH_C, lanes.c, None, 0),
        (FIRST_STACK_ID, 2, BRANCH_B, lanes.b, None, 0),
        (
            FIRST_STACK_ID,
            0,
            ARCHIVED_BRANCH,
            lanes.archived,
            Some(ARCHIVED_PR_NUMBER),
            shape.archived_flag,
        ),
        (FIRST_STACK_ID, 1, BRANCH_A, lanes.a, shape.lane_pr_number, 0),
    ];
    for (stack_id, position, name, oid, pr_number, archived) in heads {
        connection
            .execute(
                INSERT_HEAD,
                params![stack_id, position, name, oid.to_string(), pr_number, archived],
            )
            .unwrap();
    }
    connection.close().unwrap();
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(bytes[SQLITE_WRITE_VERSION_OFFSET], SQLITE_WAL_VERSION);
}

#[test]
fn two_parallel_stacks_are_previewed_and_confirmed_without_writes() {
    let fixture = BareRemoteFixture::new("interop-butler-parallel");
    let lanes = lanes(&fixture);
    write_database(&fixture, &lanes, &supported());
    let main = main_tip(&fixture.local);
    let files = file_states(&[database_path(&fixture)]);
    let refs = ref_snapshot(&fixture.local);

    let detection = detect_foreign_stack(repo_path(&fixture), TOOL).unwrap().unwrap();
    assert_eq!(detection.format, "but-sqlite");
    assert_eq!(detection.version, "0");
    assert_eq!(detection.location, "gitbutler/but.sqlite");

    let request = request(&fixture, TOOL);
    let preview = preview_foreign_stack_import(&request, &[], PREVIEWED_AT_UNIX_MS).unwrap();
    assert_eq!(
        preview.unimportable,
        [StackUnimportableItem {
            branch_name: ARCHIVED_BRANCH.to_string(),
            reason: StackUnimportableReason::BranchArchived,
        }]
    );
    assert_eq!(
        preview.binding_hints,
        [StackImportBindingHint {
            branch_name: BRANCH_A.to_string(),
            change_request_number: u64::try_from(PR_NUMBER).unwrap(),
        }]
    );
    assert!(preview.frozen_branches.is_empty());
    assert_eq!(preview.stacks.len(), 2);
    assert_eq!(node_names(&preview.stacks[0]), [BRANCH_A, BRANCH_B]);
    assert_eq!(
        edge_triples(&preview.stacks[0]),
        [
            (BRANCH_A.to_string(), MAIN_BRANCH.to_string(), main.to_string()),
            (BRANCH_B.to_string(), BRANCH_A.to_string(), lanes.a.to_string()),
        ]
    );
    assert_eq!(node_names(&preview.stacks[1]), [BRANCH_C]);
    assert_eq!(
        edge_triples(&preview.stacks[1]),
        [(BRANCH_C.to_string(), MAIN_BRANCH.to_string(), main.to_string())]
    );

    let plan =
        confirm_foreign_stack_import(&request, &[], &preview, &[], IMPORTED_AT_UNIX_MS).unwrap();
    assert_eq!(plan.imported_stacks.len(), 2);
    assert_eq!(plan.record.snapshot, preview.snapshot);

    assert_files_unchanged(&files);
    assert_eq!(ref_snapshot(&fixture.local), refs);
    assert!(!git_dir(&fixture).join(STORAGE_DIR).join(WAL_FILE).exists());
}

#[test]
fn remote_tracking_trunk_is_used_when_no_local_trunk_exists() {
    let fixture = BareRemoteFixture::new("interop-butler-remote-trunk");
    let lanes = lanes(&fixture);
    let main = main_tip(&fixture.local);
    fixture
        .local
        .reference(&format!("refs/remotes/{ORIGIN}/{REMOTE_ONLY_TRUNK}"), main, true, "fixture")
        .unwrap();
    write_database(&fixture, &lanes, &Fixture { trunk: REMOTE_ONLY_TRUNK, ..supported() });

    let preview =
        preview_foreign_stack_import(&request(&fixture, TOOL), &[], PREVIEWED_AT_UNIX_MS).unwrap();
    assert_eq!(preview.stacks.len(), 2);
    assert_eq!(preview.unimportable.len(), 1);
    for stack in &preview.stacks {
        assert_eq!(stack.trunk_branch, REMOTE_ONLY_TRUNK);
    }
}

#[test]
fn unsupported_user_version_and_missing_migration_are_rejected() {
    let fixture = BareRemoteFixture::new("interop-butler-unsupported");
    let lanes = lanes(&fixture);
    let cases = [
        (Fixture { user_version: UNSUPPORTED_USER_VERSION, ..supported() }, "user_version 1"),
        (
            Fixture { migration: "20240101000000", ..supported() },
            "without migration 20260219130000",
        ),
    ];
    assert_eq!(cases.len(), 2);
    for (shape, expected_found) in cases {
        write_database(&fixture, &lanes, &shape);
        let rejection =
            stack_rejection(detect_foreign_stack(repo_path(&fixture), TOOL).unwrap_err());
        assert_eq!(
            rejection,
            StackRejection::ForeignSchemaUnsupported {
                tool: TOOL_LABEL.to_string(),
                found: expected_found.to_string(),
            }
        );
    }
}

#[test]
fn non_empty_wal_reports_busy_and_unknown_stack_heads_are_rejected() {
    let fixture = BareRemoteFixture::new("interop-butler-busy");
    let lanes = lanes(&fixture);
    write_database(&fixture, &lanes, &supported());
    let wal = git_dir(&fixture).join(STORAGE_DIR).join(WAL_FILE);
    std::fs::write(&wal, b"wal frames").unwrap();
    let rejection = stack_rejection(detect_foreign_stack(repo_path(&fixture), TOOL).unwrap_err());
    assert_eq!(rejection, StackRejection::ForeignToolBusy { tool: TOOL_LABEL.to_string() });
    std::fs::remove_file(&wal).unwrap();

    write_database(&fixture, &lanes, &Fixture { stack_ids: &[FIRST_STACK_ID], ..supported() });
    assert_validation(detect_foreign_stack(repo_path(&fixture), TOOL).unwrap_err());
}

#[test]
fn column_drift_from_the_upstream_schema_is_unsupported() {
    let fixture = BareRemoteFixture::new("interop-butler-column-drift");
    let lanes = lanes(&fixture);
    write_database(&fixture, &lanes, &supported());
    assert!(detect_foreign_stack(repo_path(&fixture), TOOL).unwrap().is_some());
    let cases = [
        (
            Some((REVIEW_ID_COLUMN, "`review_id` TEXT,\n\t`future_flag` INTEGER,")),
            HEADS_COLUMNS_FOUND,
        ),
        (Some((PR_NUMBER_COLUMN, "`pr_number` TEXT,")), HEADS_COLUMNS_FOUND),
        (
            Some(("`in_workspace` INTEGER NOT NULL,", "`in_workspace` INTEGER,")),
            STACKS_COLUMNS_FOUND,
        ),
    ];
    assert_eq!(cases.len(), 3);
    for (schema_edit, expected_found) in cases {
        write_database(&fixture, &lanes, &Fixture { schema_edit, ..supported() });
        let rejection =
            stack_rejection(detect_foreign_stack(repo_path(&fixture), TOOL).unwrap_err());
        assert_eq!(
            rejection,
            StackRejection::ForeignSchemaUnsupported {
                tool: TOOL_LABEL.to_string(),
                found: expected_found.to_string(),
            }
        );
    }
}

#[test]
fn relocated_storage_path_is_refused_instead_of_reported_absent() {
    let fixture = BareRemoteFixture::new("interop-butler-storage-path");
    fixture.local.config().unwrap().set_str(STORAGE_PATH_KEY, "elsewhere").unwrap();
    let rejection = stack_rejection(detect_foreign_stack(repo_path(&fixture), TOOL).unwrap_err());
    assert_eq!(
        rejection,
        StackRejection::ForeignSchemaUnsupported {
            tool: TOOL_LABEL.to_string(),
            found: STORAGE_PATH_KEY.to_string(),
        }
    );
}

#[test]
fn non_positive_pull_request_number_and_unknown_archived_flag_are_rejected() {
    let fixture = BareRemoteFixture::new("interop-butler-head-values");
    let lanes = lanes(&fixture);
    let cases = [
        Fixture { lane_pr_number: Some(0), ..supported() },
        Fixture { lane_pr_number: Some(-PR_NUMBER), ..supported() },
        Fixture { archived_flag: UNKNOWN_ARCHIVED_FLAG, ..supported() },
    ];
    assert_eq!(cases.len(), 3);
    for shape in cases {
        write_database(&fixture, &lanes, &shape);
        assert_validation(detect_foreign_stack(repo_path(&fixture), TOOL).unwrap_err());
    }
}
