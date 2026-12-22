#![cfg(unix)]
#[path = "support/record_seed.rs"]
mod record_seed;
use record_seed::SeedStore;

use std::path::Path;

use store::{PRIVATE_DIRECTORY_MODE, PRIVATE_FILE_MODE, durable_engine_path, open_app_sql_store};

use crate::sql_support::{repository, scratch};

const APP_DATA_CHILD: &str = "gitvane";
const MODE_MASK: u32 = 0o777;
const PRE_EXISTING_DIRECTORY_MODE: u32 = 0o755;
const WORLD_WRITABLE_DIRECTORY_MODE: u32 = 0o777;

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
    sql_store.seed_repository(repository()).await.expect("repository written");

    let database = durable_engine_path(&app_data_dir);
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
        assert!(durable_engine_path(&app_data_dir).is_file());
        drop(sql_store);
    }
}

#[tokio::test]
async fn an_app_data_directory_owned_by_another_user_is_refused() {
    use rustix::fs::fchown;
    use rustix::process::{Uid, geteuid};

    assert!(geteuid().is_root(), "requires a root test runner");
    let scratch_directory = scratch();
    let app_data_dir = scratch_directory.path().join(APP_DATA_CHILD);
    std::fs::create_dir(&app_data_dir).expect("app data directory");
    let directory = std::fs::File::open(&app_data_dir).expect("app data handle");
    fchown(&directory, Some(Uid::from_raw(1)), None).expect("foreign ownership");

    assert!(open_app_sql_store(&app_data_dir).is_err());
    assert!(!durable_engine_path(&app_data_dir).exists());
}
