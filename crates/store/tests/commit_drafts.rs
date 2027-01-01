use store::{CommitDraft, get_commit_draft, open_app_sql_store, put_commit_draft};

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
    assert_eq!(get_commit_draft(&store, "/work/a").expect("get"), Some(draft));
    assert_eq!(get_commit_draft(&store, "/work/b").expect("get"), None);
    put_commit_draft(&store, "/work/a", None).expect("remove");
    assert_eq!(get_commit_draft(&store, "/work/a").expect("get"), None);
}
