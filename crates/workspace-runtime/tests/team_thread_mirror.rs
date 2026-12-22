#[path = "../../store/tests/support/record_seed.rs"]
mod record_seed;
use record_seed::SeedStore;

use std::sync::Arc;

use sha2::{Digest, Sha256};
use shared_types::pull_request_snapshot::{
    PullRequestSnapshotKey, PullRequestSnapshotManifest, SnapshotResource, SnapshotResourceState,
};
use store::{
    CredentialReference, ProviderAccountRecord, ProviderHost, ProviderRepositoryRecord, RecordId,
    SqlStore, StoredDeployment, StoredProviderKind, list_team_changes, merge_team_snapshot,
    open_app_sql_store,
};
use team_docs::{ProviderThread, ThreadComment, ThreadDocument, ThreadOrigin, ThreadRecord};
use workspace_runtime::team_thread_mirror::{
    load_thread_document, persist_thread_document, thread_document_name,
};

const NUMBER: u64 = 7;

const ORIGIN: &str = "https://github.com:443";
const OTHER_PORT_ORIGIN: &str = "https://github.com:8443";
const HEAD: &str = "1111111111111111111111111111111111111111";
const SWEPT_AT: i64 = 1;

async fn machine(
    directory: &std::path::Path,
    origin: &str,
) -> (Arc<SqlStore>, PullRequestSnapshotKey) {
    let store = Arc::new(open_app_sql_store(directory).expect("store"));
    let account = RecordId::generate().expect("account id");
    store
        .upsert_provider_account(ProviderAccountRecord {
            id: account.clone(),
            provider_kind: StoredProviderKind::GitHub,
            deployment: StoredDeployment::Cloud,
            host: ProviderHost::parse("github.com").expect("host"),
            origin: origin.to_owned(),
            remote_account_id: "account-1".to_owned(),
            credential_reference: CredentialReference::parse("keychain:credential-1")
                .expect("credential"),
            login: None,
        })
        .await
        .expect("account");
    let repository = RecordId::generate().expect("repository id");
    store
        .seed_provider_repository(ProviderRepositoryRecord {
            id: repository.clone(),
            provider_account_id: account,
            remote_repository_id: "remote-repo-1".to_owned(),
            display_name: "widgets".to_owned(),
            full_path: "owner/widgets".to_owned(),
        })
        .await
        .expect("repository");
    let key = PullRequestSnapshotKey {
        provider_repository_id: repository.as_str().to_owned(),
        number: NUMBER,
    };
    (store, key)
}

async fn pin_swept(store: &SqlStore, key: &PullRequestSnapshotKey) {
    let repository = store
        .find_provider_repository(RecordId::parse(&key.provider_repository_id).expect("id"))
        .await
        .expect("repository read")
        .expect("repository");
    let resources = SnapshotResource::ALL
        .into_iter()
        .map(|resource| SnapshotResourceState {
            swept_at: Some(SWEPT_AT),
            ..SnapshotResourceState::pending(resource)
        })
        .collect();
    store
        .cache_pull_request_snapshot(PullRequestSnapshotManifest {
            key: key.clone(),
            provider_account_id: repository.provider_account_id.as_str().to_owned(),
            head_oid: HEAD.to_owned(),
            base_oid: None,
            pinned_at: SWEPT_AT,
            resources,
            pinned: true,
            opened_at: SWEPT_AT,
        })
        .await
        .expect("snapshot cached");
}

fn draft(body: &str) -> ThreadRecord {
    ThreadRecord {
        origin: None,
        path: Some("src/lib.rs".to_owned()),
        line: Some(1),
        resolved: false,
        comments: vec![ThreadComment {
            external_id: None,
            author: "reviewer".to_owned(),
            body: body.to_owned(),
        }],
    }
}

fn record_scoped_name(key: &PullRequestSnapshotKey) -> String {
    let digest = Sha256::new()
        .chain_update(&key.provider_repository_id)
        .chain_update([0])
        .chain_update(key.number.to_string())
        .finalize();
    let mut name = format!("pr-threads-{digest:x}");
    name.truncate(git_engine::MAX_TEAM_DOCUMENT_IDENTIFIER_LENGTH);
    name
}

#[tokio::test]
async fn two_machines_share_one_thread_document_and_keep_earlier_threads() {
    let first_directory = tempfile::tempdir().expect("first directory");
    let second_directory = tempfile::tempdir().expect("second directory");
    let (first, first_key) = machine(first_directory.path(), ORIGIN).await;
    let (second, second_key) = machine(second_directory.path(), ORIGIN).await;
    assert_ne!(first_key.provider_repository_id, second_key.provider_repository_id);

    let earlier = ThreadDocument::new(1).expect("earlier document");
    earlier.open_local("earlier", draft("earlier")).expect("earlier thread");
    earlier.open_local("sent", draft("sent")).expect("sent thread");
    earlier.record_posted("sent", "team-thread:sent").expect("posted thread");
    earlier
        .mirror_provider(&[ProviderThread {
            origin: ThreadOrigin { provider: "earlier".to_owned(), thread_id: "1".to_owned() },
            path: None,
            line: None,
            resolved: false,
            comments: Vec::new(),
        }])
        .expect("earlier provider thread");
    pin_swept(&second, &second_key).await;
    let earlier_snapshot = earlier.snapshot().expect("earlier snapshot");
    let earlier_name = record_scoped_name(&second_key);
    merge_team_snapshot(&second, &earlier_name, |_| Ok(earlier_snapshot.clone()))
        .expect("earlier stored");

    let document = load_thread_document(&first, &first_key).await.expect("first document");
    document.open_local("shared", draft("shared")).expect("shared thread");
    persist_thread_document(&first, &first_key, document).await.expect("persisted");

    let name = thread_document_name(&first, &first_key).await.expect("first name");
    assert_eq!(name, thread_document_name(&second, &second_key).await.expect("second name"));

    let updates = list_team_changes(&first, &name).expect("first updates");
    assert!(!updates.is_empty());
    for update in updates {
        merge_team_snapshot(&second, &name, |stored| {
            let merged = ThreadDocument::new(2)?;
            for earlier_update in stored {
                merged.merge_stored(earlier_update)?;
            }
            merged.merge_stored(&update)?;
            merged.snapshot()
        })
        .expect("replicated");
    }

    let shared = load_thread_document(&second, &second_key).await.expect("second document");
    assert_eq!(shared.local_threads().expect("threads").len(), 2);
    assert_eq!(shared.posted_local_threads().expect("posted threads").len(), 1);
    assert!(shared.provider_threads().expect("provider threads").is_empty());
    assert!(list_team_changes(&second, &earlier_name).expect("earlier updates").is_empty());
    let manifest = second
        .read_pull_request_snapshot(second_key)
        .await
        .expect("snapshot read")
        .expect("snapshot");
    let threads: Vec<_> = manifest
        .resources
        .iter()
        .filter(|state| state.resource == SnapshotResource::Threads)
        .collect();
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0].swept_at, None);
}

#[tokio::test]
async fn forges_on_one_host_with_equal_ids_keep_separate_thread_documents() {
    let first_directory = tempfile::tempdir().expect("first directory");
    let second_directory = tempfile::tempdir().expect("second directory");
    let (first, first_key) = machine(first_directory.path(), ORIGIN).await;
    let (second, second_key) = machine(second_directory.path(), OTHER_PORT_ORIGIN).await;
    assert_ne!(
        thread_document_name(&first, &first_key).await.expect("first name"),
        thread_document_name(&second, &second_key).await.expect("second name")
    );
}
