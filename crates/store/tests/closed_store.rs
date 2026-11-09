use shared_errors::Error;
use store::{get_app_settings, open_app_sql_store};

use crate::sql_support::{repository, scratch};

#[tokio::test]
async fn reads_and_writes_after_close_return_the_closed_variant() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).unwrap();
    store.close().await.unwrap();
    assert!(matches!(get_app_settings(&store), Err(Error::StoreClosed)));
    assert!(matches!(store.upsert_repository(repository()).await, Err(Error::StoreClosed)));
}
