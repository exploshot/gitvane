use std::{sync::mpsc, time::Duration};

use ngg::ipc::dispatch::{GitOperationKind, GitScheduler};
use shared_types::{JobCancelRequest, JobCancellationReason, JobId, JobPhase};
use specta_typescript::{BigIntExportBehavior, Typescript};

const DEADLINE: Duration = Duration::from_secs(10);

#[test]
fn pull_is_registered_with_explicit_policy_job_and_typed_outcome() {
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("bindings.ts");
    ngg::specta_builder()
        .export(Typescript::default().bigint(BigIntExportBehavior::Number), &output)
        .unwrap();
    let bindings = std::fs::read_to_string(output).unwrap();
    let commands: Vec<_> = bindings.lines().filter(|line| line.starts_with("async ")).collect();
    assert!(commands.len() > 1);
    let pull: Vec<_> =
        commands.iter().filter(|line| line.starts_with("async pullBranch(")).collect();
    assert_eq!(pull.len(), 1);
    assert!(pull[0].contains("request: PullRequest"));
    assert!(pull[0].contains("job: JobId"));
    assert!(pull[0].contains("Promise<Result<PullOutcome, IpcError>>"));
    assert!(bindings.contains("TAURI_INVOKE(\"pull_branch\", { repoPath, request, job })"));
    assert!(
        bindings.contains("export type PullPolicy = \"fastForwardOnly\" | \"merge\" | \"rebase\"")
    );
}

#[tokio::test]
async fn transport_cancellation_is_cooperative_and_never_relabels_completed_integration() {
    for before_integration in [true, false] {
        let scheduler = GitScheduler::new(Default::default()).unwrap();
        let worker = scheduler.clone();
        let job = JobId { query_key: "pull".into(), sequence: 1 };
        let submitted = job.clone();
        let (started, running) = tokio::sync::oneshot::channel();
        let (release, wait) = mpsc::channel();
        let task = tokio::spawn(async move {
            worker
                .run(
                    GitOperationKind::TransportMutation,
                    Some("/repo".into()),
                    Some(submitted),
                    move |context| {
                        assert!(!context.cancellation_requested()?);
                        started.send(()).unwrap();
                        wait.recv_timeout(DEADLINE).unwrap();
                        assert!(context.cancellation_requested()?);
                        if before_integration {
                            context.complete_transport_cancellation()?;
                        }
                        Ok(before_integration)
                    },
                )
                .await
        });
        tokio::time::timeout(DEADLINE, running).await.unwrap().unwrap();
        scheduler
            .cancel(&JobCancelRequest {
                job: job.clone(),
                reason: JobCancellationReason::RequestedByUser,
            })
            .unwrap();
        release.send(()).unwrap();
        assert_eq!(task.await.unwrap().unwrap(), before_integration);
        let phase = scheduler.poll(&job).unwrap().phase;
        if before_integration {
            assert!(matches!(phase, JobPhase::Cancelled { .. }));
        } else {
            assert!(matches!(phase, JobPhase::Succeeded));
        }
    }
}
