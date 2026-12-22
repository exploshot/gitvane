use std::time::Duration;

use shared_errors::Error;
use workspace_runtime::jobs::{
    ASYNC_READ_RUN_DEADLINE, GitScheduler, READ_QUEUE_DEADLINE, SchedulerLimits, named_job,
};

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
            .run_read_async(named_job("deadline-holder").unwrap(), move |_| async move {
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
        queued_scheduler.run_read_async(queued_job, |_| async { Ok(()) }).await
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
        .run_read_async(named_job("deadline-after").unwrap(), |_| async { Ok("served") })
        .await
        .unwrap();
    assert_eq!(later, "served");
}

#[tokio::test(start_paused = true)]
async fn running_read_that_never_completes_fails_and_frees_its_admission() {
    let scheduler = single_admission_scheduler();
    let (entered, started) = tokio::sync::oneshot::channel();
    let stuck_id = named_job("deadline-stuck").unwrap();
    let stuck_job = stuck_id.clone();
    let stuck_scheduler = scheduler.clone();
    let stuck = tokio::spawn(async move {
        stuck_scheduler
            .run_read_async(stuck_job, move |_| async move {
                entered.send(()).unwrap();
                std::future::pending::<()>().await;
                Ok(())
            })
            .await
    });
    started.await.unwrap();
    tokio::time::advance(ASYNC_READ_RUN_DEADLINE - READ_QUEUE_DEADLINE / 2).await;
    let waiting_id = named_job("deadline-waiting").unwrap();
    let waiting_scheduler = scheduler.clone();
    let waiting_job = waiting_id.clone();
    let waiting = tokio::spawn(async move {
        waiting_scheduler.run_read_async(waiting_job, |_| async { Ok("admitted") }).await
    });
    wait_until_registered(&scheduler, &waiting_id).await;
    tokio::time::advance(READ_QUEUE_DEADLINE / 2 + DEADLINE_MARGIN).await;
    let failure = stuck.await.unwrap().unwrap_err();
    assert!(matches!(
        failure,
        Error::JobRunDeadlineExceeded { ref query_key, seconds }
            if *query_key == stuck_id.query_key && seconds == ASYNC_READ_RUN_DEADLINE.as_secs()
    ));
    assert_eq!(waiting.await.unwrap().unwrap(), "admitted");
}
