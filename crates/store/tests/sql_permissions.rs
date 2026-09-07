#![cfg(unix)]

mod sql_support;

use std::path::Path;

use store::{
    open_app_sql_store, sidecar_path, sql_database_path, PRIVATE_DIRECTORY_MODE, PRIVATE_FILE_MODE,
    SHM_SIDECAR_SUFFIX, WAL_SIDECAR_SUFFIX,
};

use crate::sql_support::{repository, scratch};

const APP_DATA_CHILD: &str = "gitvane";
const MODE_MASK: u32 = 0o777;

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
