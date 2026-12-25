use shared_errors::Result;
use shared_types::{AiHelpSettings, RepositoryIdentity, StoredAiHelpConsent};

use crate::SqlStore;
use crate::engine::{AI_HELP_CONSENT, AI_HELP_SETTINGS, RecordKey};

fn settings_key() -> RecordKey {
    RecordKey::new()
}

fn consent_key(repository_directory: &str, service_identity: &str) -> RecordKey {
    RecordKey::new().text(repository_directory).text(service_identity)
}

pub fn get_ai_help_settings(store: &SqlStore) -> Result<AiHelpSettings> {
    match store.durable().get(&AI_HELP_SETTINGS, &settings_key())? {
        Some(record) => Ok(record.value),
        None => Ok(AiHelpSettings::default()),
    }
}

pub fn set_ai_help_settings(store: &SqlStore, settings: &AiHelpSettings) -> Result<()> {
    store.durable().put(&AI_HELP_SETTINGS, &settings_key(), settings)
}

pub fn get_ai_help_consent(
    store: &SqlStore,
    repository_directory: &str,
    repository_identity: &RepositoryIdentity,
    service_identity: &str,
) -> Result<Option<bool>> {
    let key = consent_key(repository_directory, service_identity);
    let Some(record) = store.durable().get(&AI_HELP_CONSENT, &key)? else {
        return Ok(None);
    };
    if record.value.directory_identity != repository_identity.as_str() {
        return Ok(None);
    }
    Ok(Some(record.value.granted))
}

pub fn set_ai_help_consent(
    store: &SqlStore,
    repository_directory: &str,
    repository_identity: &RepositoryIdentity,
    service_identity: &str,
    granted: bool,
    set_at_ms: i64,
) -> Result<()> {
    let key = consent_key(repository_directory, service_identity);
    let stored = StoredAiHelpConsent {
        directory_identity: repository_identity.as_str().to_owned(),
        service_identity: service_identity.to_owned(),
        granted,
        set_at_ms,
    };
    store.durable().put(&AI_HELP_CONSENT, &key, &stored)
}
