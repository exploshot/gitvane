use shared_errors::Error;
use std::future::{Future, poll_fn};
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;
use workspace_runtime::jobs::{GitOperationKind, GitScheduler, SchedulerLimits};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, admit_and_validate_scheduled_repository,
    repository_identity_from_directory,
};

const DEADLINE: Duration = Duration::from_secs(10);
const SCHEDULER_ADMISSION_CAPACITY: usize = 1;

#[tokio::test]
async fn scheduled_repository_admission_validates_before_returning() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repository");
    git2::Repository::init(&path).unwrap();
    let scope = Arc::new(RepositoryScope::default());
    let identity = repository_identity_from_directory(&path).unwrap();
    scope.grant_repository_identity(identity.clone(), &path, GrantSource::UserDialog).unwrap();
    let scheduler = GitScheduler::new(SchedulerLimits {
        admitted: SCHEDULER_ADMISSION_CAPACITY,
        ..Default::default()
    })
    .unwrap();

    let admitted = admit_and_validate_scheduled_repository(Arc::clone(&scope), &scheduler, &path)
        .await
        .unwrap();
    assert_eq!(admitted.local(), path.as_path());
    scope.validate_repository_admission(&admitted).unwrap();

    let ungranted = root.path().join("ungranted");
    let error = admit_and_validate_scheduled_repository(Arc::clone(&scope), &scheduler, &ungranted)
        .await
        .unwrap_err();
    assert!(
        matches!(error, Error::RepositoryNotInSession { path: Some(denied) } if denied == ungranted)
    );

    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let held_scheduler = scheduler.clone();
    let held = tokio::spawn(async move {
        held_scheduler
            .run(
                GitOperationKind::Read,
                None,
                Some(workspace_runtime::jobs::named_job("test-scheduler-job").expect("test job")),
                move |_| {
                    entered.send(()).unwrap();
                    wait.recv_timeout(DEADLINE).unwrap();
                    Ok(())
                },
            )
            .await
    });
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();

    let mut queued =
        Box::pin(admit_and_validate_scheduled_repository(Arc::clone(&scope), &scheduler, &path));
    poll_fn(|context| {
        assert!(matches!(queued.as_mut().poll(context), Poll::Pending));
        Poll::Ready(())
    })
    .await;

    assert!(scope.remove_repository_grant(identity.as_str()).unwrap());
    scope.grant_repository_identity(identity, &path, GrantSource::UserDialog).unwrap();
    release.send(()).unwrap();
    tokio::time::timeout(DEADLINE, held).await.unwrap().unwrap().unwrap();
    let error = tokio::time::timeout(DEADLINE, queued).await.unwrap().unwrap_err();
    assert!(
        matches!(error, Error::RepositoryNotInSession { path: Some(denied) } if denied == path)
    );
}
