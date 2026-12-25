use shared_errors::{Error, Result};
use shared_types::{AiHelpSettings, StoredAiHelpConsent};

use crate::SqlStore;
use crate::engine::{AI_HELP_CONSENT, AI_HELP_PAID_USE, AI_HELP_SETTINGS, RecordKey};

fn settings_key() -> RecordKey {
    RecordKey::new()
}

fn consent_key(repository_directory: &str, service_identity: &str) -> RecordKey {
    RecordKey::new().text(repository_directory).text(service_identity)
}

pub fn get_ai_help_settings(store: &SqlStore) -> Result<AiHelpSettings> {
    match store.durable().get(&AI_HELP_SETTINGS, &settings_key())? {
        Some(record) => serde_json::from_str(&record.value)
            .map_err(|error| Error::Validation { reason: error.to_string() }),
        None => Ok(AiHelpSettings::default()),
    }
}

pub fn set_ai_help_settings(store: &SqlStore, settings: &AiHelpSettings) -> Result<()> {
    let encoded = serde_json::to_string(settings)
        .map_err(|error| Error::Validation { reason: error.to_string() })?;
    store.durable().put(&AI_HELP_SETTINGS, &settings_key(), &encoded)
}

pub fn get_ai_help_consent(
    store: &SqlStore,
    repository_directory: &str,
    clone_identity: &str,
    service_identity: &str,
) -> Result<Option<bool>> {
    let key = consent_key(repository_directory, service_identity);
    let Some(record) = store.durable().get(&AI_HELP_CONSENT, &key)? else {
        return Ok(None);
    };
    if record.value.directory_identity != clone_identity {
        return Ok(None);
    }
    Ok(Some(record.value.granted))
}

pub fn set_ai_help_consent(
    store: &SqlStore,
    repository_directory: &str,
    clone_identity: &str,
    service_identity: &str,
    granted: bool,
    set_at_ms: i64,
) -> Result<()> {
    let key = consent_key(repository_directory, service_identity);
    let stored = StoredAiHelpConsent {
        directory_identity: clone_identity.to_owned(),
        service_identity: service_identity.to_owned(),
        granted,
        set_at_ms,
    };
    store.durable().put(&AI_HELP_CONSENT, &key, &stored)
}

pub fn ai_help_paid_use_recorded(
    store: &SqlStore,
    repository_directory: &str,
    clone_identity: &str,
    service_identity: &str,
) -> Result<bool> {
    let key = consent_key(repository_directory, service_identity);
    Ok(store
        .durable()
        .get(&AI_HELP_PAID_USE, &key)?
        .is_some_and(|record| record.value == clone_identity))
}

pub fn record_ai_help_paid_use(
    store: &SqlStore,
    repository_directory: &str,
    clone_identity: &str,
    service_identity: &str,
) -> Result<()> {
    let key = consent_key(repository_directory, service_identity);
    store.durable().put(&AI_HELP_PAID_USE, &key, &clone_identity.to_owned())
}

const CONSENT_KEY_MALFORMED: &str = "AI help consent key missing its repository directory";

pub fn list_ai_help_consents(store: &SqlStore) -> Result<Vec<(String, StoredAiHelpConsent)>> {
    store
        .durable()
        .scan(&AI_HELP_CONSENT)?
        .into_iter()
        .map(|(key, record)| {
            let repository_directory =
                key.texts()?.into_iter().next().ok_or_else(|| Error::Validation {
                    reason: CONSENT_KEY_MALFORMED.to_owned(),
                })?;
            Ok((repository_directory, record.value))
        })
        .collect()
}

pub fn delete_ai_help_consent(
    store: &SqlStore,
    repository_directory: &str,
    service_identity: &str,
) -> Result<bool> {
    let key = consent_key(repository_directory, service_identity);
    store.durable().delete_if_present(&AI_HELP_PAID_USE, &key)?;
    store.durable().delete_if_present(&AI_HELP_CONSENT, &key)
}
