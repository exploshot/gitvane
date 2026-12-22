use gitvane_core::conflict_agent::{reconcile_dispatched_draft, submit_checked};
use shared_errors::{ConflictAgentRefusal, Error};
use shared_types::agent_runtime::{AgentRunId, RunState};
use shared_types::agent_tooling::SHA1_OID_HEX_BYTES;
use shared_types::{
    ConflictAgentBundle, ConflictAgentNodeIdentity, ConflictAgentPath, ConflictAgentStages,
    ConflictBlob, StackId, StackOperationId,
};

const REPOSITORY_ID: &str = "repository-a";
const CONFLICT_PATH: &str = "src/lib.rs";
const TEST_RUN_ID: [u8; 16] = [9; 16];

#[tokio::test]
async fn revoked_authority_during_submission_cancels_the_submitted_run() {
    let active = std::sync::atomic::AtomicBool::new(true);
    let cancelled = std::sync::atomic::AtomicBool::new(false);
    let result = submit_checked(
        || {
            if active.load(std::sync::atomic::Ordering::SeqCst) {
                Ok(())
            } else {
                Err(Error::ConflictAgentRefused { reason: ConflictAgentRefusal::Unavailable })
            }
        },
        async {
            active.store(false, std::sync::atomic::Ordering::SeqCst);
            Ok(TEST_RUN_ID)
        },
        |submitted| {
            let submitted = *submitted;
            let cancelled = &cancelled;
            async move {
                assert_eq!(submitted, TEST_RUN_ID);
                cancelled.store(true, std::sync::atomic::Ordering::SeqCst);
                Ok(())
            }
        },
    )
    .await;
    assert!(matches!(
        result,
        Err(Error::ConflictAgentRefused { reason: ConflictAgentRefusal::Unavailable })
    ));
    assert!(cancelled.load(std::sync::atomic::Ordering::SeqCst));
}

#[tokio::test]
async fn revoked_authority_before_submission_never_submits() {
    let submitted = std::sync::atomic::AtomicBool::new(false);
    let result = submit_checked(
        || Err(Error::ConflictAgentRefused { reason: ConflictAgentRefusal::Unavailable }),
        async {
            submitted.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(TEST_RUN_ID)
        },
        |_| async { Ok(()) },
    )
    .await;
    assert!(matches!(
        result,
        Err(Error::ConflictAgentRefused { reason: ConflictAgentRefusal::Unavailable })
    ));
    assert!(!submitted.load(std::sync::atomic::Ordering::SeqCst));
}

#[tokio::test]
async fn late_unavailable_reconciles_dispatched_run_before_discarding_draft() {
    let directory = tempfile::tempdir().expect("store directory");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let run_id = AgentRunId::from_bytes(TEST_RUN_ID);
    store::record_conflict_agent_run(&store, REPOSITORY_ID.to_owned(), run_id, draft_bundle())
        .await
        .expect("pending draft");
    let cancelled = std::sync::atomic::AtomicBool::new(false);
    let store_ref = &store;
    let cancelled_ref = &cancelled;
    reconcile_dispatched_draft(&store, run_id, |_| async move {
        assert!(
            store::get_conflict_agent_draft(store_ref, run_id)
                .await
                .expect("draft before cancellation")
                .is_some()
        );
        cancelled_ref.store(true, std::sync::atomic::Ordering::SeqCst);
        Ok(RunState::Cancelled)
    })
    .await
    .expect("reconciled run");
    assert!(cancelled.load(std::sync::atomic::Ordering::SeqCst));
    assert!(
        store::get_conflict_agent_draft(&store, run_id).await.expect("settled draft").is_none()
    );
}

fn draft_bundle() -> ConflictAgentBundle {
    ConflictAgentBundle::seal(
        ConflictAgentNodeIdentity {
            stack_id: StackId::new("stack-a".to_owned()),
            operation_id: StackOperationId::new("operation-a".to_owned()),
            branch_name: "feature/a".to_owned(),
        },
        vec![ConflictAgentPath {
            path: CONFLICT_PATH.to_owned(),
            stages: ConflictAgentStages {
                ancestor: None,
                ours: Some(ConflictBlob {
                    oid: "a".repeat(SHA1_OID_HEX_BYTES),
                    mode: 0o100644,
                    content: b"ours".to_vec(),
                }),
                theirs: None,
            },
        }],
    )
    .expect("sealed bundle")
}
