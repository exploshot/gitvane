use store::{
    CommitDraft, forget_committed_draft, get_commit_draft, open_app_sql_store, put_commit_draft,
};

#[test]
fn a_commit_draft_is_kept_per_worktree_and_removed_on_request() {
    let scratch = tempfile::tempdir().expect("scratch");
    let draft = CommitDraft {
        summary: "Fix the thing".to_owned(),
        description: "first line\nsecond line".to_owned(),
        stash_message: "half done".to_owned(),
        ..CommitDraft::default()
    };
    {
        let store = open_app_sql_store(scratch.path()).expect("store");
        put_commit_draft(&store, "/work/a", Some(&draft)).expect("put");
    }
    let store = open_app_sql_store(scratch.path()).expect("reopened store");
    assert_eq!(get_commit_draft(&store, "/work/a").expect("get"), Some(draft.clone()));
    assert_eq!(get_commit_draft(&store, "/work/b").expect("get"), None);
    forget_committed_draft(&store, "/work/a").expect("commit");
    let stash_only =
        CommitDraft { stash_message: draft.stash_message.clone(), ..CommitDraft::default() };
    assert_eq!(get_commit_draft(&store, "/work/a").expect("get"), Some(stash_only));
    put_commit_draft(&store, "/work/a", None).expect("remove");
    assert_eq!(get_commit_draft(&store, "/work/a").expect("get"), None);
}
