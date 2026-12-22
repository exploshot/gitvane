#![allow(dead_code)]

use shared_errors::Result;
use store::engine::{
    DEFAULT_COMMIT_LIMITS, Engine, PROVIDER_REPOSITORIES, PROVIDER_REPOSITORIES_BY_FULL_PATH,
    PROVIDER_REPOSITORIES_BY_REMOTE_ID, PULL_REQUEST_CACHE_REVISIONS, REPOSITORIES,
    REPOSITORY_BY_GIT_DIR, RecordKey, WriteSet,
};
use store::{
    ProviderRepositoryHistoryRecord, ProviderRepositoryRecord, RepositoryRecord, SqlStore,
};

pub(crate) trait SeedStore {
    async fn seed_repository(&self, record: RepositoryRecord) -> Result<()>;
    async fn seed_provider_repository(&self, record: ProviderRepositoryRecord) -> Result<()>;
}

impl SeedStore for SqlStore {
    async fn seed_repository(&self, record: RepositoryRecord) -> Result<()> {
        let engine = Engine::open(self.database_path(), DEFAULT_COMMIT_LIMITS)?;
        let mut writes = WriteSet::new();
        writes.put(&REPOSITORIES, &RecordKey::new().text(record.id.as_str()), &record)?;
        writes.put(
            &REPOSITORY_BY_GIT_DIR,
            &RecordKey::new().text(record.canonical_git_dir.as_str()),
            &record.id,
        )?;
        engine.submit(writes)?.wait()?;
        engine.close()
    }

    async fn seed_provider_repository(&self, record: ProviderRepositoryRecord) -> Result<()> {
        let engine = Engine::open(self.database_path(), DEFAULT_COMMIT_LIMITS)?;
        let mut writes = WriteSet::new();
        let key = RecordKey::new().text(record.id.as_str());
        let snapshot = engine.snapshot()?;
        if let Some(prior) = snapshot.get(&PROVIDER_REPOSITORIES, &key)? {
            let prior = prior.value.repository;
            writes.delete(
                &PROVIDER_REPOSITORIES_BY_REMOTE_ID,
                &RecordKey::new()
                    .text(prior.provider_account_id.as_str())
                    .text(&prior.remote_repository_id),
            )?;
            writes.delete(
                &PROVIDER_REPOSITORIES_BY_FULL_PATH,
                &RecordKey::new()
                    .text(prior.provider_account_id.as_str())
                    .text(&prior.full_path.to_ascii_lowercase()),
            )?;
        }
        writes.put(
            &PROVIDER_REPOSITORIES,
            &key,
            &ProviderRepositoryHistoryRecord { repository: record.clone(), superseded: false },
        )?;
        writes.put(
            &PROVIDER_REPOSITORIES_BY_REMOTE_ID,
            &RecordKey::new()
                .text(record.provider_account_id.as_str())
                .text(&record.remote_repository_id),
            &record.id,
        )?;
        writes.put(
            &PROVIDER_REPOSITORIES_BY_FULL_PATH,
            &RecordKey::new()
                .text(record.provider_account_id.as_str())
                .text(&record.full_path.to_ascii_lowercase()),
            &record.id,
        )?;
        if snapshot.get(&PULL_REQUEST_CACHE_REVISIONS, &key)?.is_none() {
            writes.put(&PULL_REQUEST_CACHE_REVISIONS, &key, &0)?;
        }
        drop(snapshot);
        engine.submit(writes)?.wait()?;
        engine.close()
    }
}
