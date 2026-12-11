use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use shared_errors::Error;
use workspace_runtime::jobs::{
    ASYNC_READ_RUN_DEADLINE, GitScheduler, READ_QUEUE_DEADLINE, SchedulerLimits, named_job,
};

const DEADLINE_MARGIN: Duration = Duration::from_secs(1);
const ROUNDS_EXCEEDING_READ_SLOT_CAP: usize = 40;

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
async fn repeated_queue_deadlines_do_not_drain_the_read_pool() {
    let scheduler = single_admission_scheduler();
    for round in 0..ROUNDS_EXCEEDING_READ_SLOT_CAP {
        let (entered, started) = tokio::sync::oneshot::channel();
        let (release, released) = tokio::sync::oneshot::channel::<()>();
        let holder_scheduler = scheduler.clone();
        let holder = tokio::spawn(async move {
            holder_scheduler
                .run_read_async(
                    named_job(&format!("drain-holder-{round}")).unwrap(),
                    move |_| async move {
                        entered.send(()).unwrap();
                        released.await.unwrap();
                        Ok(())
                    },
                )
                .await
        });
        started.await.unwrap();
        let queued_id = named_job(&format!("drain-queued-{round}")).unwrap();
        let queued_scheduler = scheduler.clone();
        let queued_job = queued_id.clone();
        let queued = tokio::spawn(async move {
            queued_scheduler.run_read_async(queued_job, |_| async { Ok(()) }).await
        });
        wait_until_registered(&scheduler, &queued_id).await;
        tokio::time::advance(READ_QUEUE_DEADLINE + DEADLINE_MARGIN).await;
        let failure = queued.await.unwrap().unwrap_err();
        assert!(matches!(failure, Error::JobQueueDeadlineExceeded { .. }));
        release.send(()).unwrap();
        holder.await.unwrap().unwrap();
    }
    let later = scheduler
        .run_read_async(named_job("drain-after").unwrap(), |_| async { Ok("served") })
        .await
        .unwrap();
    assert_eq!(later, "served");
}

#[tokio::test(start_paused = true)]
async fn background_async_read_outlives_the_run_deadline() {
    let scheduler = single_admission_scheduler();
    let outcome = scheduler
        .run_background_async(named_job("deadline-long-background").unwrap(), |_| async {
            tokio::time::sleep(ASYNC_READ_RUN_DEADLINE * 2).await;
            Ok("finished")
        })
        .await
        .unwrap();
    assert_eq!(outcome, "finished");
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

#[tokio::test(start_paused = true)]
async fn identical_in_flight_reads_execute_once() {
    const CALLERS: usize = 6;
    let scheduler = single_admission_scheduler();
    let executions = Arc::new(AtomicUsize::new(0));
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, released) = tokio::sync::oneshot::channel::<()>();
    let first_scheduler = scheduler.clone();
    let first_executions = Arc::clone(&executions);
    let first = tokio::spawn(async move {
        first_scheduler
            .run_read_async(named_job("deadline-shared").unwrap(), move |_| async move {
                first_executions.fetch_add(1, Ordering::AcqRel);
                entered.send(()).unwrap();
                released.await.unwrap();
                Ok("shared")
            })
            .await
    });
    started.await.unwrap();
    let mut joined = Vec::new();
    for _ in 1..CALLERS {
        let id = named_job("deadline-shared").unwrap();
        let runner = scheduler.clone();
        let counter = Arc::clone(&executions);
        let registered = id.clone();
        joined.push(tokio::spawn(async move {
            runner
                .run_read_async(registered, move |_| async move {
                    counter.fetch_add(1, Ordering::AcqRel);
                    Ok("duplicate")
                })
                .await
        }));
        wait_until_registered(&scheduler, &id).await;
    }
    assert_eq!(joined.len(), CALLERS - 1);
    release.send(()).unwrap();
    assert_eq!(first.await.unwrap().unwrap(), "shared");
    for caller in joined {
        assert_eq!(caller.await.unwrap().unwrap(), "shared");
    }
    assert_eq!(executions.load(Ordering::Acquire), 1);
}
