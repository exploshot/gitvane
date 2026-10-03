use crate::common;
use crate::stack_interop_support;

use std::path::{Path, PathBuf};

use common::bare_remote::{BareRemoteFixture, MAIN_BRANCH, ORIGIN, TRACKING_REF};
use git_engine::{
    confirm_foreign_stack_import, detect_foreign_stack, preview_foreign_stack_import,
};
use git2::Oid;
use rusqlite::{Connection, OpenFlags, params};
use sha2::{Digest, Sha256};
use shared_errors::StackRejection;
use shared_types::{
    ForeignStackTool, StackImportBindingHint, StackUnimportableItem, StackUnimportableReason,
};
use stack_interop_support::{
    IMPORTED_AT_UNIX_MS, PREVIEWED_AT_UNIX_MS, assert_files_unchanged, assert_validation,
    branch_commit, edge_triples, file_states, git_dir, install_capture, main_tip, node_names,
    ref_snapshot, repo_path, request, stack_rejection,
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
const REAL_SCHEMA_SQL: &str = include_str!("fixtures/stack_interop/git_butler/schema.sql");
const CAPTURED_STATE_SQL: &str =
    include_str!("fixtures/stack_interop/git_butler/captured_state.sql");
const FROZEN_STATE_SQL: &str = include_str!("fixtures/stack_interop/git_butler/frozen_state.sql");
const CAPTURED_GITCONFIG: &str =
    include_str!("fixtures/stack_interop/git_butler/gitbutler.gitconfig.txt");
const CAPTURED_VIRTUAL_BRANCHES_TOML: &str =
    include_str!("fixtures/stack_interop/git_butler/virtual_branches.toml");
const TOML_HASH_QUERY: &str = "SELECT toml_last_seen_sha256 FROM vb_state";
const CAPTURED_BRANCH_A: &str = "lane-a";
const CAPTURED_BRANCH_B: &str = "lane-b";
const CAPTURED_BRANCH_C2: &str = "lane-c2";
const PARALLEL_DATABASE: &[u8] =
    include_bytes!("fixtures/stack_interop/git_butler/parallel.but.sqlite");
const PARALLEL_WAL: &[u8] =
    include_bytes!("fixtures/stack_interop/git_butler/parallel.but.sqlite-wal");
const PARALLEL_SHM: &[u8] =
    include_bytes!("fixtures/stack_interop/git_butler/parallel.but.sqlite-shm");
const PARALLEL_OPERATIONS: &[u8] =
    include_bytes!("fixtures/stack_interop/git_butler/parallel.operations-log.toml");
const PARALLEL_REFRESH: &[u8] =
    include_bytes!("fixtures/stack_interop/git_butler/parallel.REFRESH");
const PARALLEL_WRITE_LOCK: &[u8] =
    include_bytes!("fixtures/stack_interop/git_butler/parallel.gitbutler.write-lock");
const PARALLEL_GITCONFIG: &str =
    include_str!("fixtures/stack_interop/git_butler/parallel.gitconfig.txt");
const PARALLEL_TOML: &str =
    include_str!("fixtures/stack_interop/git_butler/parallel_virtual_branches.toml");
const PARALLEL_REFS: &str = include_str!("fixtures/stack_interop/git_butler/captured_refs.txt");
const EXPECTED_PARALLEL_REFS: usize = 13;
const EXPECTED_PARALLEL_HEADS: usize = 4;
const EXPECTED_PARALLEL_CONFIG_KEYS: usize = 5;
const PARALLEL_BRANCHES: [(&str, &str); 2] =
    [("capture-beta", "capture-beta-top"), ("capture-alpha", "capture-alpha-top")];
const TARGET_REF_CONFIG_KEY: &str = "gitbutler.project.targetref";
const STORAGE_PATH_KEY: &str = "gitbutler.storagePath";
const NIGHTLY_STORAGE_PATH_KEY: &str = "gitbutler.nightly.storagePath";
const DEV_STORAGE_PATH_KEY: &str = "gitbutler.dev.storagePath";
const RELOCATED_STORAGE_DIR: &str = "gitbutler-custom";
const RELOCATED_LOCATION: &str = "gitbutler-custom/but.sqlite";
#[cfg(unix)]
const DIRECTORY_SWAP_READ_ATTEMPTS: usize = 10_000;
#[cfg(unix)]
const DIRECTORY_SWAP_PARTICIPANTS: usize = 2;
#[cfg(unix)]
const INVALID_SWAP_DATABASE: &[u8] = b"not sqlite";
const HEADS_COLUMNS_FOUND: &str = "vb_stack_heads columns";
const STACKS_COLUMNS_FOUND: &str = "vb_stacks columns";
const REVIEW_ID_COLUMN: &str = "`review_id` TEXT,";
const PR_NUMBER_COLUMN: &str = "`pr_number` INTEGER,";
const INSERT_MIGRATION: &str = "INSERT INTO __diesel_schema_migrations (version) VALUES (?1)";
const INSERT_STATE: &str = "INSERT INTO vb_state (id, default_target_remote_name, \
     default_target_branch_name, default_target_sha) VALUES (1, ?1, ?2, ?3)";
const INSERT_STACK: &str =
    "INSERT INTO vb_stacks (id, sort_order, in_workspace) VALUES (?1, ?2, ?3)";
const INSERT_HEAD: &str = "INSERT INTO vb_stack_heads (stack_id, position, name, head_sha, pr_number, archived) \
     VALUES (?1, ?2, ?3, ?4, ?5, ?6)";
const WAL_PRAGMA: &str = "PRAGMA journal_mode = WAL";
const PR_NUMBER: i64 = 42;
const ARCHIVED_PR_NUMBER: i64 = 41;
const ARCHIVED_FLAG: i64 = 1;
const UNKNOWN_ARCHIVED_FLAG: i64 = 2;
const FOREIGN_KEYS_PRAGMA: &str = "foreign_keys";
const IN_WORKSPACE: i64 = 1;
const NOT_IN_WORKSPACE: i64 = 0;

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
    frozen_stack_ids: &'a [&'a str],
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
        frozen_stack_ids: &[],
        schema_edit: None,
        lane_pr_number: Some(PR_NUMBER),
        archived_flag: ARCHIVED_FLAG,
    }
}

fn edited_schema_sql(edit: Option<(&str, &str)>) -> String {
    let schema = REAL_SCHEMA_SQL.to_string();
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
        let in_workspace =
            if shape.frozen_stack_ids.contains(stack_id) { NOT_IN_WORKSPACE } else { IN_WORKSPACE };
        connection
            .execute(
                INSERT_STACK,
                params![stack_id, i64::try_from(sort_order).unwrap(), in_workspace],
            )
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

fn write_real_corpus_database(fixture: &BareRemoteFixture, dump: &str) {
    std::fs::create_dir_all(git_dir(fixture).join(STORAGE_DIR)).unwrap();
    let path = database_path(fixture);
    let _ = std::fs::remove_file(&path);
    let connection = Connection::open(&path).unwrap();
    connection.execute_batch(dump).unwrap();
    connection.close().unwrap();
}

fn write_parallel_capture(fixture: &BareRemoteFixture) {
    let directory = git_dir(fixture).join(STORAGE_DIR);
    std::fs::create_dir_all(&directory).unwrap();
    for (name, bytes) in [
        (DATABASE_FILE, PARALLEL_DATABASE),
        ("but.sqlite-wal", PARALLEL_WAL),
        ("but.sqlite-shm", PARALLEL_SHM),
        ("operations-log.toml", PARALLEL_OPERATIONS),
        ("REFRESH", PARALLEL_REFRESH),
        ("gitbutler.write-lock", PARALLEL_WRITE_LOCK),
        ("virtual_branches.toml", PARALLEL_TOML.as_bytes()),
    ] {
        std::fs::write(directory.join(name), bytes).unwrap();
    }
}

fn captured_target_ref() -> &'static str {
    CAPTURED_GITCONFIG
        .lines()
        .find_map(|line| line.strip_prefix(TARGET_REF_CONFIG_KEY)?.strip_prefix(' '))
        .expect("captured gitbutler.gitconfig.txt fixture missing targetref")
}

fn captured_toml_sha256(fixture: &BareRemoteFixture) -> String {
    let connection =
        Connection::open_with_flags(database_path(fixture), OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    connection.query_row(TOML_HASH_QUERY, [], |row| row.get(0)).unwrap()
}

fn captured_branches(fixture: &BareRemoteFixture) -> (Oid, Oid, Oid) {
    let target_ref = captured_target_ref();
    assert_eq!(target_ref, TRACKING_REF);
    fixture.local.config().unwrap().set_str(TARGET_REF_CONFIG_KEY, target_ref).unwrap();
    let main = main_tip(&fixture.local);
    let a = branch_commit(&fixture.local, CAPTURED_BRANCH_A, main);
    let b = branch_commit(&fixture.local, CAPTURED_BRANCH_B, a);
    let c2 = branch_commit(&fixture.local, CAPTURED_BRANCH_C2, b);
    (a, b, c2)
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
            parent_branch: Some(MAIN_BRANCH.to_string()),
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
fn relocated_storage_paths_are_previewed_and_confirmed_without_writes() {
    let keys = [STORAGE_PATH_KEY, NIGHTLY_STORAGE_PATH_KEY, DEV_STORAGE_PATH_KEY];
    let mut checked = 0;
    for (index, key) in keys.into_iter().enumerate() {
        let fixture = BareRemoteFixture::new(&format!("interop-butler-storage-path-{index}"));
        let lanes = lanes(&fixture);
        write_database(&fixture, &lanes, &supported());
        let relocated_dir = git_dir(&fixture).join(RELOCATED_STORAGE_DIR);
        std::fs::create_dir_all(&relocated_dir).unwrap();
        let relocated = relocated_dir.join(DATABASE_FILE);
        std::fs::rename(database_path(&fixture), &relocated).unwrap();
        let configured = if key == NIGHTLY_STORAGE_PATH_KEY {
            relocated_dir.to_str().unwrap()
        } else {
            RELOCATED_STORAGE_DIR
        };
        fixture.local.config().unwrap().set_str(key, configured).unwrap();
        let files = file_states(&[relocated]);
        let refs = ref_snapshot(&fixture.local);
        assert!(!refs.is_empty());
        let detection = detect_foreign_stack(repo_path(&fixture), TOOL).unwrap().unwrap();
        assert_eq!(detection.location, RELOCATED_LOCATION);
        let request = request(&fixture, TOOL);
        let preview = preview_foreign_stack_import(&request, &[], PREVIEWED_AT_UNIX_MS).unwrap();
        assert!(!preview.stacks.is_empty());
        assert_eq!(preview.stacks.len(), supported().stack_ids.len());
        assert_eq!(preview.snapshot.location, RELOCATED_LOCATION);
        let plan = confirm_foreign_stack_import(&request, &[], &preview, &[], IMPORTED_AT_UNIX_MS)
            .unwrap();
        assert_eq!(plan.imported_stacks.len(), preview.stacks.len());
        assert_eq!(plan.record.snapshot.location, RELOCATED_LOCATION);
        assert_files_unchanged(&files);
        assert_eq!(ref_snapshot(&fixture.local), refs);
        checked += 1;
    }
    assert_eq!(checked, 3);
}

#[test]
fn storage_path_traversal_and_outside_absolute_paths_are_rejected() {
    let fixture = BareRemoteFixture::new("interop-butler-storage-path-traversal");
    let outside = fixture.root().join("outside");
    let cases = ["../outside".to_string(), outside.to_str().unwrap().to_string()];
    let mut checked = 0;
    for value in cases {
        fixture.local.config().unwrap().set_str(STORAGE_PATH_KEY, &value).unwrap();
        assert_validation(detect_foreign_stack(repo_path(&fixture), TOOL).unwrap_err());
        checked += 1;
    }
    assert_eq!(checked, 2);
}

#[cfg(unix)]
#[test]
fn storage_path_symlink_outside_repository_is_rejected() {
    let fixture = BareRemoteFixture::new("interop-butler-storage-path-symlink");
    let outside = fixture.root().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, git_dir(&fixture).join(RELOCATED_STORAGE_DIR)).unwrap();
    fixture.local.config().unwrap().set_str(STORAGE_PATH_KEY, RELOCATED_STORAGE_DIR).unwrap();
    assert_validation(detect_foreign_stack(repo_path(&fixture), TOOL).unwrap_err());
}

#[cfg(unix)]
#[test]
fn swapped_storage_parent_never_imports_external_database() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Barrier};

    let fixture = BareRemoteFixture::new("interop-butler-swapped-parent");
    let lanes = lanes(&fixture);
    write_database(&fixture, &lanes, &supported());
    let storage = git_dir(&fixture).join(RELOCATED_STORAGE_DIR);
    std::fs::rename(git_dir(&fixture).join(STORAGE_DIR), &storage).unwrap();
    fixture.local.config().unwrap().set_str(STORAGE_PATH_KEY, RELOCATED_STORAGE_DIR).unwrap();
    let outside = fixture.root().join("outside-storage");
    let staged = fixture.root().join("staged-storage");
    std::fs::rename(&storage, &outside).unwrap();
    std::fs::create_dir(&storage).unwrap();
    std::fs::write(storage.join(DATABASE_FILE), INVALID_SWAP_DATABASE).unwrap();
    assert_validation(detect_foreign_stack(repo_path(&fixture), TOOL).unwrap_err());

    let stop = Arc::new(AtomicBool::new(false));
    let barrier = Arc::new(Barrier::new(DIRECTORY_SWAP_PARTICIPANTS));
    let worker_stop = Arc::clone(&stop);
    let worker_barrier = Arc::clone(&barrier);
    let worker = std::thread::spawn(move || -> usize {
        worker_barrier.wait();
        let mut swaps = 0_usize;
        while !worker_stop.load(Ordering::Relaxed) {
            std::fs::rename(&storage, &staged).unwrap();
            std::os::unix::fs::symlink(&outside, &storage).unwrap();
            std::fs::remove_file(&storage).unwrap();
            std::fs::rename(&staged, &storage).unwrap();
            swaps += 1;
        }
        swaps
    });

    barrier.wait();
    let mut imported_targets = 0_usize;
    for _ in 0..DIRECTORY_SWAP_READ_ATTEMPTS {
        if matches!(detect_foreign_stack(repo_path(&fixture), TOOL), Ok(Some(_))) {
            imported_targets += 1;
        }
    }
    stop.store(true, Ordering::Relaxed);
    let swaps = worker.join().unwrap();
    assert!(swaps > 0);
    assert_eq!(imported_targets, 0);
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

#[test]
fn frozen_stack_marks_all_its_branches_frozen_without_dropping_heads() {
    let fixture = BareRemoteFixture::new("interop-butler-frozen-synthetic");
    let lanes = lanes(&fixture);
    write_database(
        &fixture,
        &lanes,
        &Fixture { frozen_stack_ids: &[FIRST_STACK_ID], ..supported() },
    );

    let preview =
        preview_foreign_stack_import(&request(&fixture, TOOL), &[], PREVIEWED_AT_UNIX_MS).unwrap();
    assert_eq!(preview.stacks.len(), 2);
    let mut frozen = preview.frozen_branches.clone();
    frozen.sort();
    assert_eq!(frozen, [BRANCH_A.to_string(), BRANCH_B.to_string()]);
    assert_eq!(preview.stacks[0].frozen_branches.len(), frozen.len());
    assert!(preview.stacks[1].frozen_branches.is_empty());
    assert_eq!(node_names(&preview.stacks[0]), [BRANCH_A, BRANCH_B]);
    assert_eq!(node_names(&preview.stacks[1]), [BRANCH_C]);
    assert!(preview.unimportable.iter().all(|item| item.branch_name != BRANCH_A));
}

#[test]
fn real_gitbutler_capture_imports_the_applied_stack_in_recorded_order() {
    let fixture = BareRemoteFixture::new("interop-butler-real-applied");
    let (a, b, _c2) = captured_branches(&fixture);
    write_real_corpus_database(&fixture, CAPTURED_STATE_SQL);
    let expected_toml_sha256 =
        format!("{:x}", Sha256::digest(CAPTURED_VIRTUAL_BRANCHES_TOML.as_bytes()));
    assert_eq!(captured_toml_sha256(&fixture), expected_toml_sha256);
    let main = main_tip(&fixture.local);

    let paths = repository_files(git_dir(&fixture));
    assert!(paths.contains(&database_path(&fixture)));
    assert!(paths.contains(&git_dir(&fixture).join("config")));
    let files = file_states(&paths);
    let refs = ref_snapshot(&fixture.local);
    assert!(!refs.is_empty());

    let detection = detect_foreign_stack(repo_path(&fixture), TOOL).unwrap().unwrap();
    assert_eq!(detection.format, "but-sqlite");
    assert_eq!(detection.location, "gitbutler/but.sqlite");

    let preview =
        preview_foreign_stack_import(&request(&fixture, TOOL), &[], PREVIEWED_AT_UNIX_MS).unwrap();
    assert!(preview.frozen_branches.is_empty());
    assert!(preview.unimportable.is_empty());
    assert!(preview.binding_hints.is_empty());
    assert_eq!(preview.stacks.len(), 1);
    assert_eq!(
        node_names(&preview.stacks[0]),
        [CAPTURED_BRANCH_A, CAPTURED_BRANCH_B, CAPTURED_BRANCH_C2]
    );
    assert_eq!(
        edge_triples(&preview.stacks[0]),
        [
            (CAPTURED_BRANCH_A.to_string(), MAIN_BRANCH.to_string(), main.to_string()),
            (CAPTURED_BRANCH_B.to_string(), CAPTURED_BRANCH_A.to_string(), a.to_string()),
            (CAPTURED_BRANCH_C2.to_string(), CAPTURED_BRANCH_B.to_string(), b.to_string()),
        ]
    );
    let request = request(&fixture, TOOL);
    let plan =
        confirm_foreign_stack_import(&request, &[], &preview, &[], IMPORTED_AT_UNIX_MS).unwrap();
    assert_eq!(plan.imported_stacks.len(), preview.stacks.len());
    for (imported, expected) in plan.imported_stacks.iter().zip(&preview.stacks) {
        assert_eq!(node_names(imported), node_names(expected));
        assert_eq!(edge_triples(imported), edge_triples(expected));
    }
    assert_eq!(plan.record.snapshot, preview.snapshot);
    assert_files_unchanged(&files);
    assert_eq!(repository_files(git_dir(&fixture)), paths);
    assert_eq!(ref_snapshot(&fixture.local), refs);
}

#[test]
fn real_gitbutler_capture_of_an_unapplied_stack_marks_its_branches_frozen() {
    let fixture = BareRemoteFixture::new("interop-butler-real-frozen");
    captured_branches(&fixture);
    write_real_corpus_database(&fixture, FROZEN_STATE_SQL);

    let paths = repository_files(git_dir(&fixture));
    assert!(paths.contains(&database_path(&fixture)));
    assert!(paths.contains(&git_dir(&fixture).join("config")));
    let files = file_states(&paths);
    let refs = ref_snapshot(&fixture.local);
    assert!(!refs.is_empty());

    let detection = detect_foreign_stack(repo_path(&fixture), TOOL).unwrap().unwrap();
    assert_eq!(detection.format, "but-sqlite");
    assert_eq!(detection.location, "gitbutler/but.sqlite");

    let preview =
        preview_foreign_stack_import(&request(&fixture, TOOL), &[], PREVIEWED_AT_UNIX_MS).unwrap();
    assert!(preview.unimportable.is_empty());
    assert!(preview.binding_hints.is_empty());
    assert_eq!(preview.stacks.len(), 1);
    assert_eq!(
        node_names(&preview.stacks[0]),
        [CAPTURED_BRANCH_A, CAPTURED_BRANCH_B, CAPTURED_BRANCH_C2]
    );
    let mut frozen = preview.frozen_branches.clone();
    frozen.sort();
    assert_eq!(
        frozen,
        [
            CAPTURED_BRANCH_A.to_string(),
            CAPTURED_BRANCH_B.to_string(),
            CAPTURED_BRANCH_C2.to_string(),
        ]
    );
    let request = request(&fixture, TOOL);
    let plan =
        confirm_foreign_stack_import(&request, &[], &preview, &[], IMPORTED_AT_UNIX_MS).unwrap();
    assert_eq!(plan.imported_stacks.len(), preview.stacks.len());
    for (imported, expected) in plan.imported_stacks.iter().zip(&preview.stacks) {
        assert_eq!(node_names(imported), node_names(expected));
        assert_eq!(edge_triples(imported), edge_triples(expected));
    }
    assert_eq!(plan.record.snapshot, preview.snapshot);
    assert_files_unchanged(&files);
    assert_eq!(repository_files(git_dir(&fixture)), paths);
    assert_eq!(ref_snapshot(&fixture.local), refs);
}

#[test]
fn captured_target_change_between_preview_and_confirm_is_rejected() {
    let fixture = BareRemoteFixture::new("interop-butler-real-target-change");
    captured_branches(&fixture);
    write_real_corpus_database(&fixture, CAPTURED_STATE_SQL);
    let changed_target = "refs/remotes/origin/changed-target";
    fixture
        .local
        .reference(changed_target, main_tip(&fixture.local), true, "fixture target change")
        .unwrap();
    let request = request(&fixture, TOOL);
    let preview = preview_foreign_stack_import(&request, &[], PREVIEWED_AT_UNIX_MS).unwrap();
    assert_eq!(preview.stacks.len(), 1);
    assert_eq!(preview.stacks[0].nodes.len(), 3);
    fixture.local.config().unwrap().set_str(TARGET_REF_CONFIG_KEY, changed_target).unwrap();
    let paths = repository_files(git_dir(&fixture));
    let files = file_states(&paths);
    let refs = ref_snapshot(&fixture.local);
    assert!(!refs.is_empty());

    let error = confirm_foreign_stack_import(&request, &[], &preview, &[], IMPORTED_AT_UNIX_MS)
        .unwrap_err();
    assert_eq!(
        stack_rejection(error),
        StackRejection::ForeignStateChanged { tool: TOOL_LABEL.to_string() }
    );
    assert_files_unchanged(&files);
    assert_eq!(repository_files(git_dir(&fixture)), paths);
    assert_eq!(ref_snapshot(&fixture.local), refs);
}

#[test]
fn real_parallel_stacks_are_confirmed_without_changing_foreign_state() {
    let fixture = BareRemoteFixture::new("interop-butler-real-parallel");
    let objects = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/stack_interop/git_butler/parallel_objects");
    install_capture(&fixture, &objects, PARALLEL_REFS, EXPECTED_PARALLEL_REFS);
    let main = main_tip(&fixture.local);
    let config_entries: Vec<(&str, &str)> =
        PARALLEL_GITCONFIG.lines().map(|line| line.split_once(' ').unwrap()).collect();
    assert_eq!(config_entries.len(), EXPECTED_PARALLEL_CONFIG_KEYS);
    let mut config = fixture.local.config().unwrap();
    for (key, value) in config_entries {
        config.set_str(key, value).unwrap();
    }
    let target_ref = PARALLEL_GITCONFIG
        .lines()
        .find_map(|line| line.strip_prefix(TARGET_REF_CONFIG_KEY)?.strip_prefix(' '))
        .unwrap();
    assert_eq!(fixture.local.refname_to_id(target_ref).unwrap(), main);
    let mut expected_edges = Vec::new();
    for (base, top) in PARALLEL_BRANCHES {
        let base_oid = fixture.local.refname_to_id(&format!("refs/heads/{base}")).unwrap();
        assert!(fixture.local.refname_to_id(&format!("refs/heads/{top}")).is_ok());
        let mut edges = vec![
            (base.to_string(), MAIN_BRANCH.to_string(), main.to_string()),
            (top.to_string(), base.to_string(), base_oid.to_string()),
        ];
        edges.sort();
        expected_edges.push(edges);
    }
    write_parallel_capture(&fixture);
    let connection =
        Connection::open_with_flags(database_path(&fixture), OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    let mut statement = connection.prepare("SELECT name, head_sha FROM vb_stack_heads").unwrap();
    let heads: Vec<(String, String)> = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(|row| row.unwrap())
        .collect();
    assert_eq!(heads.len(), EXPECTED_PARALLEL_HEADS);
    let mut stale_heads = 0;
    for (name, recorded) in &heads {
        let current = fixture.local.refname_to_id(&format!("refs/heads/{name}")).unwrap();
        if recorded != &current.to_string() {
            stale_heads += 1;
        }
    }
    assert_eq!(stale_heads, EXPECTED_PARALLEL_HEADS);
    drop(statement);
    drop(connection);
    let toml_path = git_dir(&fixture).join(STORAGE_DIR).join("virtual_branches.toml");
    assert_eq!(
        captured_toml_sha256(&fixture),
        format!("{:x}", Sha256::digest(PARALLEL_TOML.as_bytes()))
    );
    let paths = repository_files(git_dir(&fixture));
    assert!(paths.contains(&database_path(&fixture)));
    assert!(paths.contains(&git_dir(&fixture).join("config")));
    assert!(paths.contains(&toml_path));
    let files = file_states(&paths);
    let refs = ref_snapshot(&fixture.local);
    assert!(!refs.is_empty());

    let detection = detect_foreign_stack(repo_path(&fixture), TOOL).unwrap().unwrap();
    assert_eq!(detection.format, "but-sqlite");
    assert_eq!(detection.location, "gitbutler/but.sqlite");
    let request = request(&fixture, TOOL);
    let preview = preview_foreign_stack_import(&request, &[], PREVIEWED_AT_UNIX_MS).unwrap();
    assert_eq!(preview.stacks.len(), PARALLEL_BRANCHES.len());
    assert_eq!(preview.stacks.iter().map(|stack| stack.nodes.len()).sum::<usize>(), 4);
    assert!(preview.unimportable.is_empty());
    assert!(preview.binding_hints.is_empty());
    assert!(preview.frozen_branches.is_empty());
    let plan =
        confirm_foreign_stack_import(&request, &[], &preview, &[], IMPORTED_AT_UNIX_MS).unwrap();
    assert_eq!(plan.imported_stacks.len(), preview.stacks.len());
    for (index, (base, top)) in PARALLEL_BRANCHES.iter().enumerate() {
        assert_eq!(node_names(&preview.stacks[index]), [*base, *top]);
        assert_eq!(edge_triples(&preview.stacks[index]), expected_edges[index]);
        assert_eq!(node_names(&plan.imported_stacks[index]), [*base, *top]);
        assert_eq!(edge_triples(&plan.imported_stacks[index]), expected_edges[index]);
    }
    assert_eq!(plan.record.snapshot, preview.snapshot);
    assert_files_unchanged(&files);
    assert_eq!(repository_files(git_dir(&fixture)), paths);
    assert_eq!(ref_snapshot(&fixture.local), refs);
}
