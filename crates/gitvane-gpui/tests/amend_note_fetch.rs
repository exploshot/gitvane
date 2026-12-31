use std::time::{SystemTime, UNIX_EPOCH};

use gitvane_gpui::copy;
use gitvane_gpui::model::{ConsequenceRead, RemoteRewriteNote};
use shared_types::{DestructiveOperation, OperationConsequence, RemoteRewrite};

fn consequence(remote_rewrite: RemoteRewrite) -> OperationConsequence {
    OperationConsequence {
        signatures: Default::default(),
        branches_above: Vec::new(),
        landed: Vec::new(),
        operation: DestructiveOperation::DropCommit { commit_oid: "a".repeat(40) },
        discarded_commits: Vec::new(),
        deleted_refs: Vec::new(),
        discarded_paths: Vec::new(),
        changed_paths: Vec::new(),
        removed_worktree_paths: Vec::new(),
        loss: None,
        truncated: false,
        blockers: Vec::new(),
        remote_rewrite: Some(remote_rewrite),
    }
}

fn rewrite(last_fetched_unix: Option<i64>) -> RemoteRewrite {
    RemoteRewrite {
        published_commits: 1,
        capped: false,
        incomplete: false,
        branches: [("origin/main".to_owned(), 1)].into(),
        last_fetched_unix,
        touches_default_branch: Some(false),
        own_branch: false,
        rewritten_branch: None,
    }
}

#[test]
fn the_amend_note_names_how_long_ago_the_remotes_were_fetched() {
    let Ok(elapsed) = SystemTime::now().duration_since(UNIX_EPOCH) else {
        panic!("system clock before epoch");
    };
    let now = elapsed.as_secs() as i64;
    let read = ConsequenceRead::Ready(Box::new(consequence(rewrite(Some(now - 7_200)))));
    let Some(note) = RemoteRewriteNote::of(&read) else {
        panic!("expected a note for a published rewrite");
    };
    assert!(note.summary.ends_with("Last fetch: 2h ago."), "{}", note.summary);
}

#[test]
fn the_amend_note_says_the_fetch_time_is_unknown() {
    let read = ConsequenceRead::Ready(Box::new(consequence(rewrite(None))));
    let Some(note) = RemoteRewriteNote::of(&read) else {
        panic!("expected a note for a published rewrite");
    };
    assert!(note.summary.ends_with(copy::REWRITE_LAST_FETCH_UNKNOWN.as_str()), "{}", note.summary);
}

#[test]
fn the_note_and_the_hover_name_the_same_fetch_time() {
    let Ok(elapsed) = SystemTime::now().duration_since(UNIX_EPOCH) else {
        panic!("system clock before epoch");
    };
    let now = elapsed.as_secs() as i64;
    let read = ConsequenceRead::Ready(Box::new(consequence(rewrite(Some(now - 7_200)))));
    let Some(note) = RemoteRewriteNote::of(&read) else {
        panic!("expected a note for a published rewrite");
    };
    assert!(note.summary.contains("2h ago"), "{}", note.summary);
    assert!(note.full.contains("2h ago"), "{}", note.full);
}

#[test]
fn a_fetch_time_in_the_future_is_unknown_in_the_note_and_the_hover() {
    let Ok(elapsed) = SystemTime::now().duration_since(UNIX_EPOCH) else {
        panic!("system clock before epoch");
    };
    let now = elapsed.as_secs() as i64;
    let read = ConsequenceRead::Ready(Box::new(consequence(rewrite(Some(now + 3_600)))));
    let Some(note) = RemoteRewriteNote::of(&read) else {
        panic!("expected a note for a published rewrite");
    };
    assert!(note.summary.ends_with(copy::REWRITE_LAST_FETCH_UNKNOWN.as_str()), "{}", note.summary);
    assert!(!note.full.contains("ago"), "{}", note.full);
    assert!(note.full.contains("unknown"), "{}", note.full);
}

#[test]
fn the_short_note_names_the_consequence_before_the_shortened_branches() {
    let mut rewrite = rewrite(None);
    rewrite.branches =
        ["origin/feature", "origin/main", "origin/release"].map(|name| (name.to_owned(), 1)).into();
    rewrite.touches_default_branch = Some(true);
    rewrite.rewritten_branch = Some("main".to_owned());
    let Some(note) = RemoteRewriteNote::of(&ConsequenceRead::Ready(Box::new(consequence(rewrite))))
    else {
        panic!("expected a note for a published rewrite");
    };
    assert_eq!(
        note.summary.as_ref(),
        "Rewriting needs a remote overwrite. Default branch: revert is safer, others may have \
         this. 1 commit is already on origin/main and 2 more. Last fetch unknown."
    );
}
