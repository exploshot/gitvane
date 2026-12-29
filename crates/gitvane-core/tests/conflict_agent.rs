use gitvane_core::antigravity::AntigravityAvailability;
use gitvane_core::conflict_agent::{
    eligible_conflict_lane, reconcile_dispatched_draft, submit_checked,
};
use gitvane_core::model_providers::{
    ModelProviderAccount, ModelProviderAvailability, ModelProviderLane, ModelProviderSnapshot,
};
use shared_errors::{ConflictAgentRefusal, Error};
use shared_types::account_registry::{AccountToolKind, KeyAccountUse, LoginEmail};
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

fn lane_account(
    id: &str,
    lane: ModelProviderLane,
    availability: ModelProviderAvailability,
    automatic_use: bool,
) -> ModelProviderAccount {
    ModelProviderAccount {
        id: id.to_owned(),
        tool: AccountToolKind::ClaudeCode,
        label: id.to_owned(),
        lane,
        enabled: true,
        concurrency_cap: 1,
        model_families: vec!["claude".to_owned()],
        running: 0,
        cooling: None,
        availability,
        on_this_computer: None,
        vm_sign_ins: matches!(lane, ModelProviderLane::Subscription)
            .then_some(usize::from(matches!(availability, ModelProviderAvailability::Ready))),
        vm_sign_ins_in_use: 0,
        login_command: None,
        login_email: LoginEmail::Absent,
        automatic_use,
        key_account_use: if automatic_use {
            KeyAccountUse::WhenNeeded
        } else {
            KeyAccountUse::Unasked
        },
        run_limit: None,
        service_url: None,
        model: None,
        key_check: None,
        key_refusal: None,
    }
}

#[test]
fn the_conflict_agent_uses_a_key_account_only_when_automatic_use_is_on() {
    let chosen = |subscription, automatic_use| {
        let snapshot = ModelProviderSnapshot {
            revision: String::new(),
            accounts: vec![
                lane_account(
                    "key",
                    ModelProviderLane::ApiKey,
                    ModelProviderAvailability::Ready,
                    automatic_use,
                ),
                lane_account("subscription", ModelProviderLane::Subscription, subscription, false),
            ],
            available_capacity: 0,
            cooling_capacity: 0,
            claude_available: Some(true),
            antigravity_terms_confirmed: false,
            codex_available: Some(false),
            antigravity: AntigravityAvailability::Ready,
        };
        eligible_conflict_lane(&snapshot, "claude").map(|lane| lane.account_id)
    };
    assert_eq!(chosen(ModelProviderAvailability::SignedOut, false), None);
    assert_eq!(chosen(ModelProviderAvailability::SignedOut, true).as_deref(), Some("key"));
    assert_eq!(chosen(ModelProviderAvailability::Ready, true).as_deref(), Some("subscription"));
}
