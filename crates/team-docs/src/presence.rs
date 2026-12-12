use loro::LoroValue;
use loro::awareness::EphemeralStore;
use shared_errors::Result;
use shared_errors::TeamDocumentRejection;

use crate::rejected;

pub struct PresenceStore(EphemeralStore);

impl PresenceStore {
    pub fn new(timeout_ms: i64) -> Self {
        Self(EphemeralStore::new(timeout_ms))
    }

    pub fn set(&self, key: &str, value: &str) {
        self.0.set(key, LoroValue::from(value));
    }

    pub fn encode(&self, key: &str) -> Vec<u8> {
        self.0.encode(key)
    }

    pub fn encode_all(&self) -> Vec<u8> {
        self.0.encode_all()
    }

    pub fn apply(&self, payload: &[u8]) -> Result<()> {
        self.0.apply(payload).map_err(|_| rejected(TeamDocumentRejection::MalformedPeerRequest))
    }

    pub fn remove_outdated(&self) {
        self.0.remove_outdated();
    }

    pub fn states(&self) -> Result<Vec<(String, String)>> {
        self.0
            .get_all_states()
            .into_iter()
            .map(|(key, value)| match value {
                LoroValue::String(text) => Ok((key, text.to_string())),
                _ => Err(rejected(TeamDocumentRejection::MalformedPeerRequest)),
            })
            .collect()
    }
}
