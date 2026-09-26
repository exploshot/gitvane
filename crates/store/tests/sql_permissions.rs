#![cfg(unix)]

mod sql_support;

use std::path::Path;

use shared_errors::Error;
use store::{
    open_app_sql_store, sidecar_path, sql_database_path, PRIVATE_DIRECTORY_MODE, PRIVATE_FILE_MODE,
    SHM_SIDECAR_SUFFIX, WAL_SIDECAR_SUFFIX,
};

use crate::sql_support::{repository, scratch};

const APP_DATA_CHILD: &str = "gitvane";
const EXPORT_CHILD: &str = "exports";
const BACKUP_FILE_NAME: &str = "state.sqlite3.bak";
const MODE_MASK: u32 = 0o777;
const PRE_EXISTING_DIRECTORY_MODE: u32 = 0o755;
const PRE_EXISTING_BACKUP_MODE: u32 = 0o640;
const WORLD_WRITABLE_DIRECTORY_MODE: u32 = 0o777;
const PRE_EXISTING_BACKUP_BYTES: &[u8] = b"existing backup";

fn mode_of(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    let metadata = std::fs::metadata(path).expect("metadata");
    metadata.permissions().mode() & MODE_MASK
}

#[tokio::test]
async fn the_database_directory_and_file_stay_private() {
    let scratch_directory = scratch();
    let app_data_dir = scratch_directory.path().join(APP_DATA_CHILD);
    let sql_store = open_app_sql_store(&app_data_dir).expect("sql store");
    sql_store.upsert_repository(repository()).await.expect("repository written");

    let database = sql_database_path(&app_data_dir);
    assert!(database.is_file());
    assert_eq!(mode_of(&app_data_dir), PRIVATE_DIRECTORY_MODE);
    assert_eq!(mode_of(&database), PRIVATE_FILE_MODE);
}

#[tokio::test]
async fn owned_existing_app_data_directories_become_private_before_sql_opens() {
    use std::os::unix::fs::PermissionsExt;

    let modes = [PRE_EXISTING_DIRECTORY_MODE, WORLD_WRITABLE_DIRECTORY_MODE];
    assert_eq!(modes.len(), 2);
    for (index, mode) in modes.into_iter().enumerate() {
        let scratch_directory = scratch();
        let app_data_dir = scratch_directory.path().join(format!("{APP_DATA_CHILD}-{index}"));
        std::fs::create_dir(&app_data_dir).expect("app data directory");
        std::fs::set_permissions(&app_data_dir, std::fs::Permissions::from_mode(mode))
            .expect("app data mode");
        assert_eq!(mode_of(&app_data_dir), mode);

        let sql_store = open_app_sql_store(&app_data_dir).expect("sql store");
        assert_eq!(mode_of(&app_data_dir), PRIVATE_DIRECTORY_MODE);
        assert!(sql_database_path(&app_data_dir).is_file());
        drop(sql_store);
    }
}

#[tokio::test]
async fn an_app_data_directory_owned_by_another_user_is_refused() {
    use rustix::fs::fchown;
    use rustix::process::{geteuid, Uid};

    assert!(geteuid().is_root(), "requires a root test runner");
    let scratch_directory = scratch();
    let app_data_dir = scratch_directory.path().join(APP_DATA_CHILD);
    std::fs::create_dir(&app_data_dir).expect("app data directory");
    let directory = std::fs::File::open(&app_data_dir).expect("app data handle");
    fchown(&directory, Some(Uid::from_raw(1)), None).expect("foreign ownership");

    assert!(open_app_sql_store(&app_data_dir).is_err());
    assert!(!sql_database_path(&app_data_dir).exists());
}

#[tokio::test]
async fn the_write_ahead_sidecars_stay_private() {
    let scratch_directory = scratch();
    let app_data_dir = scratch_directory.path().join(APP_DATA_CHILD);
    let sql_store = open_app_sql_store(&app_data_dir).expect("sql store");
    sql_store.upsert_repository(repository()).await.expect("repository written");

    let database = sql_database_path(&app_data_dir);
    let sidecars =
        [sidecar_path(&database, WAL_SIDECAR_SUFFIX), sidecar_path(&database, SHM_SIDECAR_SUFFIX)];
    let present: Vec<&std::path::PathBuf> = sidecars.iter().filter(|path| path.is_file()).collect();
    assert!(!present.is_empty(), "write ahead logging produced no sidecars");
    for path in present {
        assert_eq!(mode_of(path), PRIVATE_FILE_MODE);
    }
}

#[tokio::test]
async fn a_backup_leaves_a_pre_existing_destination_directory_alone() {
    use std::os::unix::fs::PermissionsExt;

    let scratch_directory = scratch();
    let export_dir = scratch_directory.path().join(EXPORT_CHILD);
    std::fs::create_dir(&export_dir).expect("export directory");
    std::fs::set_permissions(
        &export_dir,
        std::fs::Permissions::from_mode(PRE_EXISTING_DIRECTORY_MODE),
    )
    .expect("export directory mode");
    assert_eq!(mode_of(&export_dir), PRE_EXISTING_DIRECTORY_MODE);

    let app_data_dir = scratch_directory.path().join(APP_DATA_CHILD);
    let sql_store = open_app_sql_store(&app_data_dir).expect("sql store");
    sql_store.upsert_repository(repository()).await.expect("repository written");

    let backup_path = export_dir.join(BACKUP_FILE_NAME);
    sql_store.backup_to(backup_path.clone()).await.expect("backup taken");

    assert!(backup_path.is_file());
    assert_eq!(mode_of(&export_dir), PRE_EXISTING_DIRECTORY_MODE);
    assert_eq!(mode_of(&backup_path), PRIVATE_FILE_MODE);
}

#[tokio::test]
async fn a_backup_refuses_a_pre_existing_file_without_mutating_it_or_its_parent() {
    use std::os::unix::fs::PermissionsExt;

    let scratch_directory = scratch();
    let export_dir = scratch_directory.path().join(EXPORT_CHILD);
    std::fs::create_dir(&export_dir).expect("export directory");
    std::fs::set_permissions(
        &export_dir,
        std::fs::Permissions::from_mode(PRE_EXISTING_DIRECTORY_MODE),
    )
    .expect("export directory mode");
    let backup_path = export_dir.join(BACKUP_FILE_NAME);
    std::fs::write(&backup_path, PRE_EXISTING_BACKUP_BYTES).expect("existing backup");
    std::fs::set_permissions(
        &backup_path,
        std::fs::Permissions::from_mode(PRE_EXISTING_BACKUP_MODE),
    )
    .expect("existing backup mode");

    let app_data_dir = scratch_directory.path().join(APP_DATA_CHILD);
    let sql_store = open_app_sql_store(&app_data_dir).expect("sql store");
    sql_store.upsert_repository(repository()).await.expect("repository written");

    assert!(matches!(sql_store.backup_to(backup_path.clone()).await, Err(Error::Store { .. })));
    assert_eq!(mode_of(&export_dir), PRE_EXISTING_DIRECTORY_MODE);
    assert_eq!(mode_of(&backup_path), PRE_EXISTING_BACKUP_MODE);
    assert_eq!(
        std::fs::read(backup_path).expect("existing backup read"),
        PRE_EXISTING_BACKUP_BYTES
    );
}
