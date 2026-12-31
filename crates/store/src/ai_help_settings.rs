use sha2::{Digest, Sha256};
use shared_errors::{Error, Result};
use shared_types::{AiHelpSettings, CodeMeaningChoice, StoredAiHelpConsent};

use crate::SqlStore;
use crate::engine::{
    AI_HELP_CONSENT, AI_HELP_PAID_USE, AI_HELP_SETTINGS, CODE_MEANING_CHOICE, RecordKey, WriteSet,
};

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

pub fn get_code_meaning_choice(store: &SqlStore) -> Result<Option<CodeMeaningChoice>> {
    store
        .durable()
        .get(&CODE_MEANING_CHOICE, &settings_key())?
        .map(|record| {
            serde_json::from_str(&record.value)
                .map_err(|error| Error::Validation { reason: error.to_string() })
        })
        .transpose()
}

pub fn set_code_meaning_choice(store: &SqlStore, choice: Option<&CodeMeaningChoice>) -> Result<()> {
    let encoded = choice
        .map(serde_json::to_string)
        .transpose()
        .map_err(|error| Error::Validation { reason: error.to_string() })?;
    store.durable().commit_optimistic(|_| {
        let mut writes = WriteSet::new();
        match &encoded {
            Some(encoded) => writes.put(&CODE_MEANING_CHOICE, &settings_key(), encoded)?,
            None => writes.delete(&CODE_MEANING_CHOICE, &settings_key())?,
        }
        Ok((writes, ()))
    })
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
const CONSENT_ID_CHARACTERS: usize = 16;

fn consent_id(key: &RecordKey) -> String {
    format!("{:x}", Sha256::digest(key.as_bytes())).chars().take(CONSENT_ID_CHARACTERS).collect()
}

#[derive(Debug, Clone)]
pub struct SavedAiHelpConsent {
    pub id: String,
    pub repository_directory: Result<String>,
    pub consent: Result<StoredAiHelpConsent>,
}

pub fn list_ai_help_consents(store: &SqlStore) -> Result<Vec<SavedAiHelpConsent>> {
    let records = store
        .durable()
        .with_engine(|engine| engine.snapshot()?.scan_each(&AI_HELP_CONSENT, &RecordKey::new()))?;
    Ok(records
        .into_iter()
        .map(|(key, record)| SavedAiHelpConsent {
            id: consent_id(&key),
            repository_directory: key.texts().and_then(|texts| {
                texts
                    .into_iter()
                    .next()
                    .ok_or_else(|| Error::Validation { reason: CONSENT_KEY_MALFORMED.to_owned() })
            }),
            consent: record.map(|record| record.value),
        })
        .collect())
}

pub fn forget_ai_help_consent(store: &SqlStore, id: &str) -> Result<bool> {
    store.durable().commit_optimistic(|snapshot| {
        let key = snapshot
            .keys_in_prefix(&AI_HELP_CONSENT, &RecordKey::new())?
            .into_iter()
            .find(|key| consent_id(key) == id);
        let mut writes = WriteSet::new();
        if let Some(key) = &key {
            writes.delete(&AI_HELP_PAID_USE, key)?;
            writes.delete(&AI_HELP_CONSENT, key)?;
        }
        Ok((writes, key.is_some()))
    })
}
