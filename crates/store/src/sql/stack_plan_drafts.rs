use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};

use crate::SqlStore;
use crate::engine::{RecordKey, STACK_PLAN_DRAFTS, STACK_PLAN_TITLES, WriteSet};
use crate::sql::limits::STACK_MAX_NODES;
use crate::sql::records::{MAX_TEXT_FIELD_BYTES, validate_text_field};

const MAX_COMMITS_PER_LAYER: usize = 256;
const NO_LAYERS: &str = "stack plan draft has no layers";
const TOO_MANY_LAYERS: &str = "stack plan draft has too many layers";
const TOO_MANY_COMMITS: &str = "stack plan layer has too many commits";
const DUPLICATE_LAYER_ID: &str = "stack plan draft repeats a layer id";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum StackPlanLayerSource {
    Existing { branch: String },
    Commits { oids: Vec<String> },
    Empty,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StackPlanLayer {
    pub id: u64,
    pub branch_name: String,
    pub title: String,
    pub source: StackPlanLayerSource,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StackPlanDraft {
    pub display_name: String,
    pub layers: Vec<StackPlanLayer>,
}

fn validate_draft_text(value: &str) -> Result<()> {
    if value.is_empty() {
        return Ok(());
    }
    validate_text_field(value, MAX_TEXT_FIELD_BYTES)
}

impl StackPlanLayerSource {
    fn validated(&self) -> Result<()> {
        match self {
            Self::Existing { branch } => validate_draft_text(branch),
            Self::Commits { oids } => {
                if oids.len() > MAX_COMMITS_PER_LAYER {
                    return Err(Error::Validation { reason: TOO_MANY_COMMITS.to_owned() });
                }
                oids.iter().try_for_each(|oid| validate_draft_text(oid))
            }
            Self::Empty => Ok(()),
        }
    }
}

impl StackPlanDraft {
    fn validated(&self) -> Result<()> {
        validate_draft_text(&self.display_name)?;
        if self.layers.is_empty() {
            return Err(Error::Validation { reason: NO_LAYERS.to_owned() });
        }
        if self.layers.len() > STACK_MAX_NODES {
            return Err(Error::Validation { reason: TOO_MANY_LAYERS.to_owned() });
        }
        let mut seen_ids = HashSet::with_capacity(self.layers.len());
        for layer in &self.layers {
            if !seen_ids.insert(layer.id) {
                return Err(Error::Validation { reason: DUPLICATE_LAYER_ID.to_owned() });
            }
            validate_draft_text(&layer.branch_name)?;
            validate_draft_text(&layer.title)?;
            layer.source.validated()?;
        }
        Ok(())
    }
}

fn draft_key(repository_identity: &str) -> Result<RecordKey> {
    validate_text_field(repository_identity, MAX_TEXT_FIELD_BYTES)?;
    Ok(RecordKey::new().text(repository_identity))
}

fn title_key(repository_identity: &str, branch_name: &str) -> Result<RecordKey> {
    validate_text_field(repository_identity, MAX_TEXT_FIELD_BYTES)?;
    validate_text_field(branch_name, MAX_TEXT_FIELD_BYTES)?;
    Ok(RecordKey::new().text(repository_identity).text(branch_name))
}

pub fn save_stack_plan_draft(
    store: &SqlStore,
    repository_identity: &str,
    draft: &StackPlanDraft,
) -> Result<()> {
    draft.validated()?;
    store.durable().put(&STACK_PLAN_DRAFTS, &draft_key(repository_identity)?, draft)
}

pub fn load_stack_plan_draft(
    store: &SqlStore,
    repository_identity: &str,
) -> Result<Option<StackPlanDraft>> {
    Ok(store
        .durable()
        .get(&STACK_PLAN_DRAFTS, &draft_key(repository_identity)?)?
        .map(|record| record.value))
}

pub fn discard_stack_plan_draft(store: &SqlStore, repository_identity: &str) -> Result<bool> {
    store.durable().delete_if_present(&STACK_PLAN_DRAFTS, &draft_key(repository_identity)?)
}

pub fn save_stack_plan_titles(
    store: &SqlStore,
    repository_identity: &str,
    titles: &[(String, String)],
) -> Result<()> {
    store.durable().commit_optimistic(|_| {
        let mut writes = WriteSet::new();
        for (branch_name, title) in titles {
            validate_text_field(title, MAX_TEXT_FIELD_BYTES)?;
            writes.put(&STACK_PLAN_TITLES, &title_key(repository_identity, branch_name)?, title)?;
        }
        Ok((writes, ()))
    })
}

pub fn load_stack_plan_title(
    store: &SqlStore,
    repository_identity: &str,
    branch_name: &str,
) -> Result<Option<String>> {
    Ok(store
        .durable()
        .get(&STACK_PLAN_TITLES, &title_key(repository_identity, branch_name)?)?
        .map(|record| record.value))
}

pub fn discard_stack_plan_title(
    store: &SqlStore,
    repository_identity: &str,
    branch_name: &str,
) -> Result<bool> {
    store
        .durable()
        .delete_if_present(&STACK_PLAN_TITLES, &title_key(repository_identity, branch_name)?)
}
