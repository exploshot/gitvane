use shared_types::agent_runtime::AgentRunId;
use shared_types::{
    ConflictAgentBundle, ConflictAgentNodeIdentity, ConflictAgentPath, ConflictAgentProposal,
    ConflictAgentStages, ConflictBlob, ConflictResolution, ConflictResolutionChoice, StackId,
    StackOperationId,
};
use store::{
    get_conflict_agent_draft, latest_conflict_agent_draft, open_app_sql_store,
    record_conflict_agent_run, save_conflict_agent_draft, settle_conflict_agent_draft,
};

const REPOSITORY: &str = "/fixture/repository";
const OPERATION: &str = "operation-a";
const BRANCH: &str = "feature/a";
const CONFLICT_PATH: &str = "src/lib.rs";

fn bundle() -> ConflictAgentBundle {
    ConflictAgentBundle::seal(
        ConflictAgentNodeIdentity {
            stack_id: StackId::new("stack-a".to_owned()),
            operation_id: StackOperationId::new(OPERATION.to_owned()),
            branch_name: BRANCH.to_owned(),
        },
        vec![ConflictAgentPath {
            path: CONFLICT_PATH.to_owned(),
            stages: ConflictAgentStages {
                ancestor: None,
                ours: Some(ConflictBlob {
                    oid: "a".repeat(40),
                    mode: 0o100644,
                    content: b"ours".to_vec(),
                }),
                theirs: None,
            },
        }],
    )
    .expect("sealed bundle")
}

fn proposal(bundle: &ConflictAgentBundle) -> ConflictAgentProposal {
    ConflictAgentProposal {
        node: bundle.node().clone(),
        resolutions: vec![ConflictResolution {
            path: CONFLICT_PATH.to_owned(),
            choice: ConflictResolutionChoice::Merged { content: b"resolved".to_vec() },
        }],
    }
}

#[tokio::test]
async fn pending_conflict_agent_draft_survives_reopen_and_cannot_be_resurrected() {
    let directory = tempfile::tempdir().expect("directory");
    let store = open_app_sql_store(directory.path()).expect("store");
    let run_id = AgentRunId::from_bytes([7; 16]);
    let sealed = bundle();
    let candidate = proposal(&sealed);
    record_conflict_agent_run(&store, REPOSITORY.to_owned(), run_id, sealed.clone())
        .await
        .expect("record run");
    save_conflict_agent_draft(
        &store,
        REPOSITORY.to_owned(),
        run_id,
        sealed.clone(),
        candidate.clone(),
    )
    .await
    .expect("save draft");
    store.close().await.expect("close owner");

    let reopened = open_app_sql_store(directory.path()).expect("reopen");
    let latest = latest_conflict_agent_draft(
        &reopened,
        REPOSITORY.to_owned(),
        OPERATION.to_owned(),
        BRANCH.to_owned(),
    )
    .await
    .expect("latest")
    .expect("pending draft");
    assert_eq!(latest.run_id, run_id);
    assert_eq!(latest.bundle, sealed);
    assert_eq!(latest.proposal.as_ref().expect("proposal").resolutions[0].path, CONFLICT_PATH);
    assert!(settle_conflict_agent_draft(&reopened, run_id, false).await.expect("discard"));
    assert!(get_conflict_agent_draft(&reopened, run_id).await.expect("read").is_none());
    assert!(!settle_conflict_agent_draft(&reopened, run_id, true).await.expect("accept"));
    assert!(
        save_conflict_agent_draft(&reopened, REPOSITORY.to_owned(), run_id, sealed, candidate,)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn dispatched_conflict_agent_run_survives_reopen_before_proposal() {
    let directory = tempfile::tempdir().expect("directory");
    let store = open_app_sql_store(directory.path()).expect("store");
    let run_id = AgentRunId::from_bytes([8; 16]);
    let sealed = bundle();
    record_conflict_agent_run(&store, REPOSITORY.to_owned(), run_id, sealed.clone())
        .await
        .expect("record run");
    store.close().await.expect("close owner");

    let reopened = open_app_sql_store(directory.path()).expect("reopen");
    let latest = latest_conflict_agent_draft(
        &reopened,
        REPOSITORY.to_owned(),
        OPERATION.to_owned(),
        BRANCH.to_owned(),
    )
    .await
    .expect("latest")
    .expect("dispatched run");
    assert_eq!(latest.run_id, run_id);
    assert_eq!(latest.bundle, sealed);
    assert!(latest.proposal.is_none());

    save_conflict_agent_draft(
        &reopened,
        REPOSITORY.to_owned(),
        run_id,
        sealed.clone(),
        proposal(&sealed),
    )
    .await
    .expect("save completed proposal");
    let completed =
        get_conflict_agent_draft(&reopened, run_id).await.expect("read").expect("pending draft");
    assert!(completed.proposal.is_some());
}
