use agents::conflict_delivery::guest_stdin_bytes;
use agents::microvm::task_protocol::MAX_INPUT_BYTES;
use gitvane_core::conflict_agent::{
    dispatch_input, eligible_conflict_lane, reconcile_dispatched_draft, require_lane,
    submit_checked,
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

const LARGE_CONTENT_BYTES: usize = MAX_INPUT_BYTES * 4;
const ACCOUNT_ID: &str = "00000000-0000-4000-8000-000000000001";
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
        login_email: shared_types::account_registry::LoginEmail::Absent,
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
fn dispatch_input_keeps_a_large_bundle_out_of_guest_stdin() {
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
                    content: vec![b'a'; LARGE_CONTENT_BYTES],
                }),
                theirs: None,
            },
        }],
    )
    .expect("sealed bundle");
    let input = dispatch_input(bundle, ACCOUNT_ID.to_owned(), GUEST_FAMILY.to_owned())
        .expect("dispatch input");
    let stdin = guest_stdin_bytes(&input).expect("guest stdin");
    let parsed: serde_json::Value = serde_json::from_slice(&stdin).expect("guest json");
    assert!(
        input.conflict_bundle().expect("sealed bundle").paths()[0]
            .stages
            .ours
            .as_ref()
            .expect("ours")
            .content
            .len()
            > MAX_INPUT_BYTES
    );
    assert!(stdin.len() < MAX_INPUT_BYTES);
    assert!(parsed.get("conflictBundle").is_none());
    assert!(parsed["conflictBundleFile"]["path"].as_str().is_some());
    assert!(parsed["conflictBundleFile"]["bytes"].as_u64().is_some());
    assert!(parsed["conflictBundleFile"]["sha256"].as_str().is_some());
    assert_eq!(parsed["instructions"].as_str(), Some(input.instructions().as_str()));
    assert!(input.instructions().as_str().contains("conflictBundleFile"));
    assert!(!input.instructions().as_str().contains(&"a".repeat(SHA1_OID_HEX_BYTES)));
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

#[test]
fn start_refuses_when_no_provider_account_is_eligible() {
    let populated = snapshot(vec![account("eligible", GUEST_FAMILY)]);
    assert_eq!(populated.accounts.len(), 1);
    let lane = require_lane(eligible_conflict_lane(&populated, GUEST_FAMILY)).expect("lane");
    assert_eq!(lane.account_id, "eligible");
    let empty = snapshot(Vec::new());
    assert!(empty.accounts.is_empty());
    assert!(matches!(
        require_lane(eligible_conflict_lane(&empty, GUEST_FAMILY)),
        Err(Error::ConflictAgentRefused { reason: ConflictAgentRefusal::Unavailable })
    ));
    assert!(matches!(
        require_lane(None),
        Err(Error::ConflictAgentRefused { reason: ConflictAgentRefusal::Unavailable })
    ));
}
