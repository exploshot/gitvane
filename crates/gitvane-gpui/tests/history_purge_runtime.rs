use gitvane_gpui::model::purge_job_id;
use shared_types::history_purge::{PathMatcher, PruneEmpty, PurgeRequest, RefScope};
use shared_types::repository_insights::HistorySizeOutcome;
use tokio::runtime::Runtime;
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::reads::ReadOperation;

use crate::repository_mount;

const LARGE_BLOB_PATH: &str = "large.bin";
const LARGE_BLOB_BODY: &str = "7777777777777777777777777777777777777777\n";

#[test]
fn find_select_and_preview_a_purge_through_the_real_scheduler() {
    let root = tempfile::tempdir().expect("root");
    let repository = repository_mount::init_repository(root.path());
    repository_mount::commit_files(
        &repository,
        &[("kept.txt".to_owned(), "kept\n".to_owned())],
        "kept file",
    );
    repository_mount::commit_files(
        &repository,
        &[(LARGE_BLOB_PATH.to_owned(), LARGE_BLOB_BODY.to_owned())],
        "large blob",
    );
    let tokio = Runtime::new().expect("tokio runtime");
    let (_database, session, canonical) = repository_mount::open_store_session(&tokio, root.path());

    let outcome = tokio
        .block_on(
            session.read(canonical.clone(), ReadOperation::HistorySize { scope: RefScope::All }),
        )
        .expect("find large files")
        .into_history_size()
        .expect("history size result");
    let HistorySizeOutcome::Ready(report) = outcome else {
        panic!("history size unavailable");
    };
    assert!(
        report.blobs.iter().any(|blob| blob.path == LARGE_BLOB_PATH),
        "large blob missing from the audit"
    );

    let request = PurgeRequest {
        paths: vec![PathMatcher::Exact { path: LARGE_BLOB_PATH.as_bytes().to_vec() }],
        refs: RefScope::All,
        replace_text: Vec::new(),
        prune_empty: PruneEmpty::Drop,
        dry_run: true,
        add_to_gitignore: false,
        expected_plan_fingerprint: None,
    };
    let preview = tokio.block_on(session.mutate_with_job(
        canonical,
        MutationOperation::PurgeHistory { request },
        purge_job_id().expect("job id"),
    ));
    assert!(preview.is_ok(), "{preview:?}");
}
