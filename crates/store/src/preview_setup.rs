use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use shared_errors::Result;

use crate::SqlStore;
use crate::engine::{PREVIEW_SETUPS, RecordKey};

pub const PREVIEW_SETUP_LIMIT: usize = 256;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredPreviewSetup {
    pub repository_path: String,
    pub repository_identity: String,
    pub compose_file: Option<String>,
    pub dockerfiles: BTreeMap<String, String>,
    #[serde(default)]
    pub start_script: Option<String>,
    pub created_values: BTreeSet<String>,
    pub taken_values: BTreeSet<String>,
    pub released_to: BTreeSet<String>,
}

impl SqlStore {
    pub fn preview_setup(&self, repository_identity: &str) -> Result<Option<StoredPreviewSetup>> {
        let record = self.durable().get(&PREVIEW_SETUPS, &RecordKey::new())?;
        Ok(record.and_then(|record| {
            record.value.into_iter().find(|held| held.repository_identity == repository_identity)
        }))
    }

    pub fn keep_preview_setup(&self, setup: &StoredPreviewSetup) -> Result<()> {
        self.edit_preview_setups(|setups| {
            setups.retain(|held| held.repository_identity != setup.repository_identity);
            setups.push(setup.clone());
            setups.drain(..setups.len().saturating_sub(PREVIEW_SETUP_LIMIT));
        })
    }

    pub fn forget_preview_setups(
        &self,
        repository_path: &str,
        repository_identity: Option<&str>,
    ) -> Result<()> {
        self.edit_preview_setups(|setups| {
            setups.retain(|held| {
                held.repository_path != repository_path
                    && repository_identity != Some(held.repository_identity.as_str())
            });
        })
    }

    fn edit_preview_setups(&self, edit: impl Fn(&mut Vec<StoredPreviewSetup>)) -> Result<()> {
        self.durable().update(|snapshot, writes| {
            let mut setups = match snapshot.get(&PREVIEW_SETUPS, &RecordKey::new())? {
                Some(record) => record.value,
                None => Vec::new(),
            };
            edit(&mut setups);
            writes.put(&PREVIEW_SETUPS, &RecordKey::new(), &setups)
        })
    }
}
