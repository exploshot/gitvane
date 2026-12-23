use shared_errors::Result;
use shared_types::{
    RepositoryAgentChoice, RepositoryIdentity, StoredForkRunConfirmation,
    StoredRepositoryAgentChoice,
};

use crate::SqlStore;
use crate::engine::{
    AGENT_RUN_CHOICES, AGENT_RUN_FORK_CONFIRMATIONS, RecordKey, RecordVersion, WriteSet,
};

fn choice_key(repository_directory: &str) -> RecordKey {
    RecordKey::new().text(repository_directory)
}

fn fork_confirmation_key(repository_directory: &str, commit: &str) -> RecordKey {
    RecordKey::new().text(repository_directory).text(commit)
}

pub fn get_repository_agent_choice(
    store: &SqlStore,
    repository_directory: &str,
    repository_identity: &RepositoryIdentity,
) -> Result<Option<RepositoryAgentChoice>> {
    let key = choice_key(repository_directory);
    let Some(record) = store.durable().get(&AGENT_RUN_CHOICES, &key)? else {
        return Ok(None);
    };
    if record.value.directory_identity != repository_identity.as_str() {
        return Ok(None);
    }
    Ok(Some(record.value.choice))
}

pub fn set_first_repository_agent_choice(
    store: &SqlStore,
    repository_directory: &str,
    repository_identity: &RepositoryIdentity,
    choice: RepositoryAgentChoice,
    set_at_ms: i64,
) -> Result<bool> {
    let key = choice_key(repository_directory);
    let stored = StoredRepositoryAgentChoice {
        choice,
        directory_identity: repository_identity.as_str().to_owned(),
        set_at_ms,
    };
    store.durable().commit_optimistic(|snapshot| {
        let first = snapshot.version(&AGENT_RUN_CHOICES, &key)? == RecordVersion::ABSENT;
        let mut writes = WriteSet::new();
        if first {
            writes.put_if(&AGENT_RUN_CHOICES, &key, RecordVersion::ABSENT, &stored)?;
        }
        Ok((writes, first))
    })
}

pub fn set_repository_agent_choice(
    store: &SqlStore,
    repository_directory: &str,
    repository_identity: &RepositoryIdentity,
    choice: RepositoryAgentChoice,
    set_at_ms: i64,
) -> Result<()> {
    let key = choice_key(repository_directory);
    let stored = StoredRepositoryAgentChoice {
        choice,
        directory_identity: repository_identity.as_str().to_owned(),
        set_at_ms,
    };
    store.durable().put(&AGENT_RUN_CHOICES, &key, &stored)
}

pub fn has_confirmed_fork_run(
    store: &SqlStore,
    repository_directory: &str,
    repository_identity: &RepositoryIdentity,
    commit: &str,
) -> Result<bool> {
    let key = fork_confirmation_key(repository_directory, commit);
    let Some(record) = store.durable().get(&AGENT_RUN_FORK_CONFIRMATIONS, &key)? else {
        return Ok(false);
    };
    Ok(record.value.directory_identity == repository_identity.as_str())
}

pub fn confirm_fork_run(
    store: &SqlStore,
    repository_directory: &str,
    repository_identity: &RepositoryIdentity,
    commit: &str,
    confirmed_at_ms: i64,
) -> Result<()> {
    let key = fork_confirmation_key(repository_directory, commit);
    let stored = StoredForkRunConfirmation {
        directory_identity: repository_identity.as_str().to_owned(),
        confirmed_at_ms,
    };
    store.durable().put(&AGENT_RUN_FORK_CONFIRMATIONS, &key, &stored)
}
