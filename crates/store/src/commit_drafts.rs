use serde::{Deserialize, Serialize};
use shared_errors::Result;

use crate::SqlStore;
use crate::engine::{COMMIT_DRAFTS, RecordKey};
use crate::sql::records::validate_body_field;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitDraft {
    pub summary: String,
    pub description: String,
    pub author_name: String,
    pub author_email: String,
    pub amend: bool,
    pub amend_head: Option<String>,
}

pub fn get_commit_draft(store: &SqlStore, worktree_path: &str) -> Result<Option<CommitDraft>> {
    let key = RecordKey::new().text(worktree_path);
    Ok(store.durable().get(&COMMIT_DRAFTS, &key)?.map(|record| record.value))
}

fn validate(draft: &CommitDraft) -> Result<()> {
    [&draft.summary, &draft.description, &draft.author_name, &draft.author_email]
        .into_iter()
        .try_for_each(|text| validate_body_field(text))
}

pub fn commit_draft_fits(draft: &CommitDraft) -> bool {
    validate(draft).is_ok()
}

pub fn put_commit_draft(
    store: &SqlStore,
    worktree_path: &str,
    draft: Option<&CommitDraft>,
) -> Result<()> {
    let key = RecordKey::new().text(worktree_path);
    let Some(draft) = draft else {
        return store.durable().delete_if_present(&COMMIT_DRAFTS, &key).map(drop);
    };
    validate(draft)?;
    store.durable().put(&COMMIT_DRAFTS, &key, draft)
}
