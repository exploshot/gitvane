use std::time::Duration;

use shared_errors::Error;
use workspace_runtime::jobs::{GitScheduler, READ_QUEUE_DEADLINE, SchedulerLimits, named_job};

const DEADLINE_MARGIN: Duration = Duration::from_secs(1);

fn single_admission_scheduler() -> GitScheduler {
    GitScheduler::new(SchedulerLimits { admitted: 1, ..SchedulerLimits::default() }).unwrap()
}

async fn wait_until_registered(scheduler: &GitScheduler, id: &shared_types::JobId) {
    while scheduler.poll(id).is_err() {
        tokio::task::yield_now().await;
    }
}

#[tokio::test(start_paused = true)]
async fn queued_read_behind_a_stuck_holder_fails_with_a_typed_deadline_error() {
    let scheduler = single_admission_scheduler();
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, released) = tokio::sync::oneshot::channel::<()>();
    let holder_scheduler = scheduler.clone();
    let holder = tokio::spawn(async move {
        holder_scheduler
            .run_background_async(named_job("deadline-holder").unwrap(), move |_| async move {
                entered.send(()).unwrap();
                released.await.unwrap();
                Ok(())
            })
            .await
    });
    started.await.unwrap();
    let queued_id = named_job("deadline-queued").unwrap();
    let queued_scheduler = scheduler.clone();
    let queued_job = queued_id.clone();
    let queued = tokio::spawn(async move {
        queued_scheduler.run_background_async(queued_job, |_| async { Ok(()) }).await
    });
    wait_until_registered(&scheduler, &queued_id).await;
    tokio::time::advance(READ_QUEUE_DEADLINE + DEADLINE_MARGIN).await;
    let failure = queued.await.unwrap().unwrap_err();
    assert!(matches!(
        failure,
        Error::JobQueueDeadlineExceeded { ref query_key, seconds }
            if *query_key == queued_id.query_key && seconds == READ_QUEUE_DEADLINE.as_secs()
    ));
    release.send(()).unwrap();
    holder.await.unwrap().unwrap();
    let later = scheduler
        .run_background_async(named_job("deadline-after").unwrap(), |_| async { Ok("served") })
        .await
        .unwrap();
    assert_eq!(later, "served");
}
