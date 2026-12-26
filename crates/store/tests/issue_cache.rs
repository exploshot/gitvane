use crate::sql_support::{
    open_store, open_store_with_cache_handle, open_store_with_issue_cache, scratch,
};
use shared_types::provider::{ProviderIssuePage, ProviderIssueState};
use store::issue_cache::{CacheKey, invalidate, load, mark, marks, retain_accounts, save};

fn forge(account: &str, remote_id: &str, cursor: Option<&str>) -> CacheKey {
    CacheKey::Forge {
        account: account.into(),
        remote_id: remote_id.into(),
        state: ProviderIssueState::Open,
        cursor: cursor.map(str::to_owned),
    }
}

fn page(next: Option<&str>) -> ProviderIssuePage {
    ProviderIssuePage {
        items: Vec::new(),
        records: Vec::new(),
        next_cursor: next.map(str::to_owned),
    }
}

#[tokio::test]
async fn forge_pages_and_marks_survive_reopen_and_stay_scoped_to_the_account_and_repository() {
    let directory = scratch();
    let db = open_store_with_issue_cache(directory.path());
    let first = forge("a", "project", None);
    let child = forge("a", "project", Some("next"));
    let closed = CacheKey::Forge {
        account: "a".into(),
        remote_id: "project".into(),
        state: ProviderIssueState::Closed,
        cursor: None,
    };
    save(&db, &first, &page(Some("next"))).await.unwrap();
    save(&db, &child, &page(None)).await.unwrap();
    mark(&db, &first.scope(), "#1".into(), Some(42)).await.unwrap();
    db.close().await.unwrap();
    drop(db);
    let db = open_store_with_issue_cache(directory.path());
    let first_page = load::<ProviderIssuePage>(&db, &first).await.unwrap().unwrap();
    assert_eq!(first_page.next_cursor.as_deref(), Some("next"));
    assert_eq!(marks(&db, &closed.scope()).await.unwrap()["#1"], 42);
    assert!(load::<ProviderIssuePage>(&db, &closed).await.unwrap().is_none());
    for other in [forge("b", "project", None), forge("a", "other", None)] {
        assert!(load::<ProviderIssuePage>(&db, &other).await.unwrap().is_none());
        assert!(marks(&db, &other.scope()).await.unwrap().is_empty());
    }
    save(&db, &first, &first_page).await.unwrap();
    assert!(load::<ProviderIssuePage>(&db, &child).await.unwrap().is_some());
    save(&db, &first, &page(Some("different"))).await.unwrap();
    assert!(load::<ProviderIssuePage>(&db, &child).await.unwrap().is_none());
    save(&db, &closed, &page(None)).await.unwrap();
    invalidate(&db, &first).await.unwrap();
    assert!(load::<ProviderIssuePage>(&db, &first).await.unwrap().is_none());
    assert!(load::<ProviderIssuePage>(&db, &closed).await.unwrap().is_some());
    mark(&db, &first.scope(), "#1".into(), None).await.unwrap();
    assert!(marks(&db, &first.scope()).await.unwrap().is_empty());
}

fn cached_rows(cache: &store::StoreHandle) -> u64 {
    use redb::{ReadableDatabase, ReadableTableMetadata, TableDefinition};
    let table: TableDefinition<&[u8], &[u8]> = TableDefinition::new("issue_cache_v1");
    let read = cache.begin_read().unwrap();
    match read.open_table(table) {
        Ok(table) => table.len().unwrap(),
        Err(redb::TableError::TableDoesNotExist(_)) => 0,
        Err(error) => panic!("{error}"),
    }
}

fn page_digest(format: u8) -> Vec<u8> {
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    digest.update(1_u32.to_le_bytes());
    for part in [&[format][..], &[0], &[]] {
        digest.update((part.len() as u64).to_le_bytes());
        digest.update(part);
    }
    digest.finalize().to_vec()
}

fn keep_as_before_the_upgrade(cache: &store::StoreHandle, account: &str, remote_id: &str) {
    use redb::{ReadableDatabase, ReadableTable, TableDefinition};
    use sha2::{Digest, Sha256};
    const ISSUE_KIND: u8 = 5;
    let values: TableDefinition<&[u8], &[u8]> = TableDefinition::new("issue_cache_v1");
    let index: TableDefinition<&[u8], u64> = TableDefinition::new("cache_entry_bytes_v1");
    let totals: TableDefinition<&[u8], u64> = TableDefinition::new("cache_total_bytes_v1");
    let read = cache.begin_read().unwrap();
    let (current, value) = {
        let table = read.open_table(values).unwrap();
        let (key, value) = table.iter().unwrap().next().expect("a stored page").unwrap();
        (key.value().to_vec(), value.value().to_vec())
    };
    let key = [&current[..32], page_digest(1).as_slice()].concat();
    let owner = Sha256::digest(["forge", account, remote_id].join("\0").as_bytes()).to_vec();
    let index_key = [owner.as_slice(), &[ISSUE_KIND], key.as_slice()].concat();
    let bytes = (key.len() * 2 + value.len() + 33 + 8) as u64;
    let write = cache.begin_write().unwrap();
    {
        let mut table = write.open_table(values).unwrap();
        table.insert(key.as_slice(), value.as_slice()).unwrap();
        let mut index = write.open_table(index).unwrap();
        index.insert(index_key.as_slice(), bytes).unwrap();
        let mut totals = write.open_table(totals).unwrap();
        let all = totals.get([].as_slice()).unwrap().map(|total| total.value()).unwrap();
        totals.insert([].as_slice(), all + bytes).unwrap();
        totals.insert(owner.as_slice(), bytes).unwrap();
    }
    write.commit().unwrap();
}

#[tokio::test]
async fn a_page_from_before_the_upgrade_is_saved_again_and_evicted() {
    let directory = scratch();
    let (db, cache) = open_store_with_cache_handle(directory.path());
    let key = forge("a", "project", None);
    save(&db, &key, &page(None)).await.unwrap();
    keep_as_before_the_upgrade(&cache, "a", "project");
    assert_eq!(cached_rows(&cache), 2);
    save(&db, &key, &page(None)).await.unwrap();

    retain_accounts(&db, Vec::new()).await.unwrap();

    assert_eq!(cached_rows(&cache), 0);
}

#[cfg(unix)]
fn jira_connection() -> shared_types::TrackerConnection {
    shared_types::TrackerConnection {
        connection_id: "work".into(),
        base_url: "https://fixture.atlassian.net/".into(),
        label: "Work".into(),
        source: shared_types::TrackerSource::Jira,
    }
}

#[cfg(unix)]
fn tracker_key(db: &store::SqlStore, repository: &std::path::Path) -> CacheKey {
    CacheKey::Tracker {
        connection: jira_connection(),
        repository: repository.to_str().unwrap().to_owned(),
        prefix: "APP".into(),
        assigned: false,
        offset: 0,
        version: store::tracker_preview_version(db, "work").unwrap().unwrap(),
    }
}

#[cfg(unix)]
fn tracker_page() -> shared_types::TrackerIssueListOutcome {
    shared_types::TrackerIssueListOutcome::Fresh {
        issues: Vec::new(),
        records: Vec::new(),
        lookup_failures: Vec::new(),
        next_offset: Some(20),
        fetched_at_millis: 42,
    }
}

#[cfg(unix)]
fn attach(db: &store::SqlStore, directory: &std::path::Path) -> std::sync::Arc<store::StoreHandle> {
    let cache =
        std::sync::Arc::new(store::open_or_create(&directory.join("issue-cache.redb")).unwrap());
    db.attach_issue_cache(std::sync::Arc::clone(&cache)).unwrap();
    cache
}

#[cfg(unix)]
async fn cache_page_in_detached_session(directory: &std::path::Path, repository: &std::path::Path) {
    let db = open_store(directory);
    store::put_tracker_connection(&db, &jira_connection()).unwrap();
    let cache = attach(&db, directory);
    save(&db, &tracker_key(&db, repository), &tracker_page()).await.unwrap();
    assert!(cached_rows(&cache) > 0);
}

#[cfg(unix)]
#[tokio::test]
async fn attaching_the_cache_purges_connections_changed_while_it_was_detached() {
    let directory = scratch();
    let repo = directory.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    cache_page_in_detached_session(directory.path(), &repo).await;
    let db = open_store(directory.path());
    drop(store::begin_tracker_credential_update(&db, "work").unwrap());
    let cache = attach(&db, directory.path());
    assert_eq!(db.reconcile_issue_cache().unwrap(), store::Reconciliation::Reconciled);
    assert_eq!(cached_rows(&cache), 0);
}

#[cfg(unix)]
#[tokio::test]
async fn tracker_credential_replacement_purges_cached_pages_and_fences_old_responses() {
    use shared_types::{TrackerConnection, TrackerIssueListOutcome, TrackerSource};
    use store::{begin_tracker_credential_update, put_tracker_connection, tracker_preview_version};

    let directory = scratch();
    let (db, cache) = open_store_with_cache_handle(directory.path());
    let repo = directory.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let connection = TrackerConnection {
        connection_id: "work".into(),
        base_url: "https://fixture.atlassian.net/".into(),
        label: "Work".into(),
        source: TrackerSource::Jira,
    };
    put_tracker_connection(&db, &connection).unwrap();
    let key = |assigned| CacheKey::Tracker {
        connection: connection.clone(),
        repository: repo.to_str().unwrap().to_owned(),
        prefix: "APP".into(),
        assigned,
        offset: 0,
        version: tracker_preview_version(&db, "work").unwrap().unwrap(),
    };
    let page = TrackerIssueListOutcome::Fresh {
        issues: Vec::new(),
        records: Vec::new(),
        lookup_failures: Vec::new(),
        next_offset: Some(20),
        fetched_at_millis: 42,
    };
    let before = key(false);
    save(&db, &before, &page).await.unwrap();
    mark(&db, &before.scope(), "APP-1".into(), Some(42)).await.unwrap();
    assert_eq!(load::<TrackerIssueListOutcome>(&db, &before).await.unwrap(), Some(page.clone()));
    assert_eq!(marks(&db, &before.scope()).await.unwrap()["APP-1"], 42);
    assert!(load::<TrackerIssueListOutcome>(&db, &key(true)).await.unwrap().is_none());
    let moved = directory.path().join("moved");
    std::fs::rename(&repo, &moved).unwrap();
    std::fs::create_dir(&repo).unwrap();
    assert!(load::<TrackerIssueListOutcome>(&db, &before).await.unwrap().is_none());
    std::fs::rename(&repo, directory.path().join("replacement")).unwrap();
    std::fs::rename(&moved, &repo).unwrap();
    assert!(load::<TrackerIssueListOutcome>(&db, &before).await.unwrap().is_some());
    drop(begin_tracker_credential_update(&db, "work").unwrap());
    assert_eq!(cached_rows(&cache), 0);
    assert!(save(&db, &before, &page).await.is_err());
    assert!(load::<TrackerIssueListOutcome>(&db, &key(false)).await.unwrap().is_none());
    assert!(marks(&db, &before.scope()).await.unwrap().is_empty());
}
