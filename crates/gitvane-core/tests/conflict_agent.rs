use gitvane_core::conflict_agent::{
    eligible_conflict_lane, reconcile_dispatched_draft, submit_checked,
    validate_dispatch_bundle_size,
};
use gitvane_core::model_providers::{
    ModelProviderAccount, ModelProviderAvailability, ModelProviderLane, ModelProviderSnapshot,
};
use shared_errors::{AgentRunError, ConflictAgentRefusal, Error};
use shared_types::account_registry::AccountToolKind;
use shared_types::agent_runtime::{AgentRunId, RunState};
use shared_types::agent_tooling::SHA1_OID_HEX_BYTES;
use shared_types::{
    ConflictAgentBundle, ConflictAgentNodeIdentity, ConflictAgentPath, ConflictAgentStages,
    ConflictBlob, StackId, StackOperationId,
};

const OVERSIZED_CONTENT_BYTES: usize = 13 * 1024;
const GUEST_FAMILY: &str = "claude";
const OTHER_FAMILY: &str = "codex";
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

fn account(id: &str, family: &str) -> ModelProviderAccount {
    ModelProviderAccount {
        id: id.to_owned(),
        tool: if family == GUEST_FAMILY {
            AccountToolKind::ClaudeCode
        } else {
            AccountToolKind::Codex
        },
        label: id.to_owned(),
        lane: ModelProviderLane::Subscription,
        enabled: true,
        concurrency_cap: 1,
        model_families: vec![family.to_owned()],
        running: 0,
        cooling: None,
        availability: ModelProviderAvailability::Ready,
        login_command: None,
    }
}

fn snapshot(accounts: Vec<ModelProviderAccount>) -> ModelProviderSnapshot {
    ModelProviderSnapshot {
        revision: "revision".to_owned(),
        accounts,
        available_capacity: 1,
        cooling_capacity: 0,
        claude_available: true,
        codex_available: true,
    }
}

#[test]
fn conflict_lane_skips_ready_accounts_with_the_wrong_guest_family() {
    let accounts =
        snapshot(vec![account("wrong", OTHER_FAMILY), account("eligible", GUEST_FAMILY)]);
    let selected = eligible_conflict_lane(&accounts, GUEST_FAMILY).expect("eligible lane");
    assert_eq!(selected.account_id, "eligible");
    assert_eq!(selected.model_id, GUEST_FAMILY);
    assert!(
        eligible_conflict_lane(&snapshot(vec![account("wrong", OTHER_FAMILY)]), GUEST_FAMILY)
            .is_none()
    );
}

#[test]
fn dispatch_refuses_conflict_input_larger_than_guest_prompt_budget() {
    let bundle = ConflictAgentBundle::seal(
        ConflictAgentNodeIdentity {
            stack_id: StackId::new("stack-a".to_owned()),
            operation_id: StackOperationId::new("operation-a".to_owned()),
            branch_name: "feature/a".to_owned(),
        },
        vec![ConflictAgentPath {
            path: "src/lib.rs".to_owned(),
            stages: ConflictAgentStages {
                ancestor: None,
                ours: Some(ConflictBlob {
                    oid: "a".repeat(SHA1_OID_HEX_BYTES),
                    mode: 0o100644,
                    content: vec![b'a'; OVERSIZED_CONTENT_BYTES],
                }),
                theirs: None,
            },
        }],
    )
    .expect("sealed bundle");
    assert!(matches!(
        validate_dispatch_bundle_size(&bundle),
        Err(Error::ConflictAgentRefused { reason: ConflictAgentRefusal::InvalidBundle })
    ));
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

#[tokio::test]
async fn recovery_blocked_keeps_dispatched_draft() {
    assert_unsettled_draft(RunState::RecoveryBlocked).await;
}

#[tokio::test]
async fn cancelling_keeps_dispatched_draft() {
    assert_unsettled_draft(RunState::Cancelling).await;
}

async fn assert_unsettled_draft(state: RunState) {
    let directory = tempfile::tempdir().expect("store directory");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let run_id = AgentRunId::from_bytes(TEST_RUN_ID);
    store::record_conflict_agent_run(&store, REPOSITORY_ID.to_owned(), run_id, draft_bundle())
        .await
        .expect("pending draft");
    assert!(matches!(
        reconcile_dispatched_draft(&store, run_id, |_| async move { Ok(state) }).await,
        Err(Error::AgentRun { reason: AgentRunError::StopUnconfirmed { .. } })
    ));
    assert!(
        store::get_conflict_agent_draft(&store, run_id).await.expect("retained draft").is_some()
    );
}
