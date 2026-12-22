use std::sync::Arc;

use sha2::{Digest, Sha256};
use shared_types::pull_request_snapshot::PullRequestSnapshotKey;
use store::{
    CredentialReference, ProviderAccountRecord, ProviderHost, ProviderRepositoryRecord, RecordId,
    SqlStore, StoredDeployment, StoredProviderKind, list_team_changes, merge_team_snapshot,
    open_app_sql_store,
};
use team_docs::{ThreadComment, ThreadDocument, ThreadRecord};
use workspace_runtime::team_thread_mirror::{
    load_thread_document, persist_thread_document, thread_document_name,
};

const NUMBER: u64 = 7;

async fn machine(directory: &std::path::Path) -> (Arc<SqlStore>, PullRequestSnapshotKey) {
    let store = Arc::new(open_app_sql_store(directory).expect("store"));
    let account = RecordId::generate().expect("account id");
    store
        .upsert_provider_account(ProviderAccountRecord {
            id: account.clone(),
            provider_kind: StoredProviderKind::GitHub,
            deployment: StoredDeployment::Cloud,
            host: ProviderHost::parse("github.com").expect("host"),
            origin: "https://github.com:443".to_owned(),
            remote_account_id: "account-1".to_owned(),
            credential_reference: CredentialReference::parse("keychain:credential-1")
                .expect("credential"),
            login: None,
        })
        .await
        .expect("account");
    let repository = RecordId::generate().expect("repository id");
    store
        .upsert_provider_repository(ProviderRepositoryRecord {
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
    let (first, first_key) = machine(first_directory.path()).await;
    let (second, second_key) = machine(second_directory.path()).await;
    assert_ne!(first_key.provider_repository_id, second_key.provider_repository_id);

    let earlier = ThreadDocument::new(1).expect("earlier document");
    earlier.open_local("earlier", draft("earlier")).expect("earlier thread");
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
    assert!(list_team_changes(&second, &earlier_name).expect("earlier updates").is_empty());
}
