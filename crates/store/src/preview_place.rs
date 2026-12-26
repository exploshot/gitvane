use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};
use shared_types::preview::PreviewIdentity;

use crate::SqlStore;
use crate::engine::{PREVIEW_PLACES, RecordKey};

pub const PREVIEW_PLACE_LIMIT: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredPreviewPlace {
    pub repository_path: String,
    pub repository_identity: String,
    pub pull_request_id: String,
    pub route: String,
}

impl SqlStore {
    pub fn preview_place(&self, identity: &PreviewIdentity) -> Result<Option<String>> {
        let record = self.durable().get(&PREVIEW_PLACES, &RecordKey::new());
        if matches!(record, Err(Error::Store { operation: "decode", .. })) {
            self.durable().delete_if_present(&PREVIEW_PLACES, &RecordKey::new())?;
        }
        Ok(record?.and_then(|record| {
            record.value.into_iter().find_map(|place| {
                (place.repository_identity == identity.repository_identity
                    && place.pull_request_id == identity.pull_request_id)
                    .then_some(place.route)
            })
        }))
    }

    pub fn keep_preview_place(&self, place: &StoredPreviewPlace) -> Result<()> {
        self.edit_preview_places(|places| {
            places.retain(|held| {
                held.repository_identity != place.repository_identity
                    || held.pull_request_id != place.pull_request_id
            });
            places.push(place.clone());
            places.drain(..places.len().saturating_sub(PREVIEW_PLACE_LIMIT));
        })
    }

    pub fn forget_preview_places(
        &self,
        repository_path: &str,
        repository_identity: Option<&str>,
    ) -> Result<()> {
        self.edit_preview_places(|places| {
            let opened_there: HashSet<String> = places
                .iter()
                .filter(|held| held.repository_path == repository_path)
                .map(|held| held.repository_identity.clone())
                .collect();
            places.retain(|held| {
                !opened_there.contains(&held.repository_identity)
                    && repository_identity != Some(held.repository_identity.as_str())
            });
        })
    }

    fn edit_preview_places(&self, edit: impl Fn(&mut Vec<StoredPreviewPlace>)) -> Result<()> {
        self.durable().update(|snapshot, writes| {
            let mut places = match snapshot.get(&PREVIEW_PLACES, &RecordKey::new())? {
                Some(record) => record.value,
                None => Vec::new(),
            };
            edit(&mut places);
            writes.put(&PREVIEW_PLACES, &RecordKey::new(), &places)
        })
    }
}
