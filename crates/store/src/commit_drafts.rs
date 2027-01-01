use serde::{Deserialize, Serialize};
use shared_errors::Result;

use crate::SqlStore;
use crate::engine::{COMMIT_DRAFTS, RecordKey};
use crate::sql::validate_body_field;

const STASH_KEY_PART: &str = "stash";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitDraft {
    pub summary: String,
    pub description: String,
    pub author_name: String,
    pub author_email: String,
    pub amend: bool,
    pub amend_head: Option<String>,
    #[serde(skip)]
    pub stash_message: String,
}

fn keys(worktree_path: &str) -> [RecordKey; 2] {
    let commit = RecordKey::new().text(worktree_path);
    [commit, RecordKey::new().text(worktree_path).text(STASH_KEY_PART)]
}

pub fn get_commit_draft(store: &SqlStore, worktree_path: &str) -> Result<Option<CommitDraft>> {
    let [commit_key, stash_key] = keys(worktree_path);
    let commit = store.durable().get(&COMMIT_DRAFTS, &commit_key)?.map(|record| record.value);
    let Some(stash) = store.durable().get(&COMMIT_DRAFTS, &stash_key)? else {
        return Ok(commit);
    };
    let mut draft = CommitDraft::default();
    if let Some(commit) = commit {
        draft = commit;
    }
    draft.stash_message = stash.value.summary;
    Ok(Some(draft))
}

fn validate(draft: &CommitDraft) -> Result<()> {
    let CommitDraft { summary, description, author_name, author_email, stash_message, .. } = draft;
    [summary, description, author_name, author_email, stash_message]
        .into_iter()
        .try_for_each(|text| validate_body_field(text))
}

pub fn commit_draft_fits(draft: &CommitDraft) -> bool {
    validate(draft).is_ok()
}

pub fn forget_committed_draft(store: &SqlStore, worktree_path: &str) -> Result<()> {
    let [commit_key, _] = keys(worktree_path);
    store.durable().delete_if_present(&COMMIT_DRAFTS, &commit_key).map(drop)
}

pub fn put_commit_draft(
    store: &SqlStore,
    worktree_path: &str,
    draft: Option<&CommitDraft>,
) -> Result<()> {
    let [commit_key, stash_key] = keys(worktree_path);
    let Some(draft) = draft else {
        store.durable().delete_if_present(&COMMIT_DRAFTS, &commit_key)?;
        return store.durable().delete_if_present(&COMMIT_DRAFTS, &stash_key).map(drop);
    };
    validate(draft)?;
    store.durable().put(&COMMIT_DRAFTS, &commit_key, draft)?;
    if draft.stash_message.is_empty() {
        return store.durable().delete_if_present(&COMMIT_DRAFTS, &stash_key).map(drop);
    }
    let stash = CommitDraft { summary: draft.stash_message.clone(), ..CommitDraft::default() };
    store.durable().put(&COMMIT_DRAFTS, &stash_key, &stash)
}
