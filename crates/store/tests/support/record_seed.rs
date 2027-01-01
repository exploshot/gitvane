#![allow(dead_code)]

use shared_errors::Result;
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountToolKind, KeyAccountUse,
};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, IsolationClass, RunAttempt, RunGroupId, RunKind, RunState,
    WorktreeDisposition,
};
use std::path::Path;
use store::engine::{
    DEFAULT_COMMIT_LIMITS, Engine, PROVIDER_REPOSITORIES, PROVIDER_REPOSITORIES_BY_FULL_PATH,
    PROVIDER_REPOSITORIES_BY_REMOTE_ID, PULL_REQUEST_CACHE_REVISIONS, REPOSITORIES,
    REPOSITORY_BY_GIT_DIR, RecordKey, WriteSet,
};
use store::{
    AgentRunRecord, CommitOid, CredentialReference, LocalDirectoryPath, ProviderAccountRecord,
    ProviderHost, ProviderRepositoryHistoryRecord, ProviderRepositoryRecord, PullRequestRecord,
    PullRequestState, RecordId, RepositoryRecord, SqlStore, StoredDeployment, StoredProviderKind,
};

pub(crate) fn open_repository(id: RecordId, git_dir: &Path) -> RepositoryRecord {
    RepositoryRecord {
        id,
        canonical_git_dir: LocalDirectoryPath::parse(git_dir.to_str().expect("repository path"))
            .expect("canonical path"),
        display_name: "repository".to_owned(),
        last_opened_at: 1,
        pinned_rank: None,
    }
}

pub(crate) fn open_pull_request(
    id: RecordId,
    provider_repository_id: RecordId,
    head_oid: CommitOid,
) -> PullRequestRecord {
    PullRequestRecord {
        id,
        provider_repository_id,
        remote_pull_request_id: "1".to_owned(),
        number: 1,
        title: "Review".to_owned(),
        state: PullRequestState::Open,
        head_oid,
        fetched_at: 1,
        base_oid: None,
        author: None,
        labels: None,
        review_decision: None,
        provider_updated_at: None,
        facts: Default::default(),
        display: Default::default(),
    }
}

pub(crate) fn queued_run(
    run_id: AgentRunId,
    run_group_id: RunGroupId,
    repository_id: String,
    kind: RunKind,
    created_at_ms: i64,
) -> AgentRun {
    AgentRun {
        run_id,
        run_group_id,
        repository_id,
        display_name: None,
        provider: None,
        ticket_ref: None,
        worktree_id: None,
        worktree_path: None,
        kind,
        state: RunState::Queued,
        required_isolation: IsolationClass::MicroVm,
        actual_isolation: None,
        attempt: RunAttempt::new(0),
        revision: 0,
        disposition: WorktreeDisposition::None,
        failure: None,
        waiting_reset_at_ms: None,
        created_at_ms,
        updated_at_ms: created_at_ms,
    }
}

pub(crate) fn run_record(run: AgentRun, task_ref: String) -> AgentRunRecord {
    AgentRunRecord {
        run,
        resume_session_id: None,
        source_worktree_path: None,
        task_ref,
        input: None,
        worktree_admin_identity: None,
        lease_id: None,
        lease_fence: None,
        owner_instance_id: None,
        ended_at_ms: None,
    }
}

pub(crate) fn enabled_account(
    id: AccountId,
    tool: AccountToolKind,
    label: String,
    credential: AccountCredentialReference,
) -> AccountProfile {
    AccountProfile {
        id,
        tool,
        label,
        credential,
        enabled: true,
        concurrency_cap: 1,
        key_account_use: KeyAccountUse::Unasked,
        run_limit: None,
        created_at_unix_seconds: 1,
        updated_at_unix_seconds: 1,
    }
}

pub(crate) fn github_account(
    id: RecordId,
    remote_account_id: String,
    credential_reference: CredentialReference,
) -> ProviderAccountRecord {
    ProviderAccountRecord {
        id,
        provider_kind: StoredProviderKind::GitHub,
        deployment: StoredDeployment::Cloud,
        host: ProviderHost::parse("github.com").expect("host"),
        origin: "https://github.com:443".to_owned(),
        remote_account_id,
        credential_reference,
        login: None,
    }
}

pub(crate) fn group_repository(
    id: RecordId,
    provider_account_id: RecordId,
    remote_repository_id: String,
) -> ProviderRepositoryRecord {
    ProviderRepositoryRecord {
        id,
        provider_account_id,
        remote_repository_id,
        display_name: "repository".to_owned(),
        full_path: "group/repository".to_owned(),
    }
}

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
