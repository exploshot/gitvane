use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use diesel::prelude::*;
use shared_errors::{Error, Result};

use super::{
    Job, SQL_DATABASE_SUBJECT, SQL_WRITER_BATCH_JOB_LIMIT, WRITER_LANE_COUNT, WorkerState,
    contain_job_panic,
};
use crate::sql::error::map_backend_error;
use crate::sql::job_budget::{JobBudgetLog, JobKind};
use crate::sql::lane_queue::LaneQueue;

const GROUP_COMMIT_OPERATION: &str = "sql_store_group_commit";

pub(super) type WriterQueue = LaneQueue<WriterJob, WRITER_LANE_COUNT>;

type BatchedJob = Box<dyn FnOnce(Result<&mut SqliteConnection>) -> JobCompletion + Send>;

pub(super) enum WriterJob {
    Exclusive(Job),
    Batched(BatchedJob),
}

struct JobCompletion {
    succeeded: bool,
    deliver: Box<dyn FnOnce(Option<&Error>) + Send>,
}

impl JobCompletion {
    fn settle(self, group_failure: Option<&Error>) {
        (self.deliver)(group_failure);
    }
}

enum SavepointFailure {
    Rejected,
    Database(diesel::result::Error),
}

impl From<diesel::result::Error> for SavepointFailure {
    fn from(error: diesel::result::Error) -> Self {
        Self::Database(error)
    }
}

pub(super) fn batched_job<T, F, S>(
    kind: JobKind,
    operation: &'static str,
    budget_log: Arc<JobBudgetLog>,
    work: F,
    respond: S,
) -> WriterJob
where
    T: Send + 'static,
    F: FnOnce(&mut SqliteConnection) -> Result<T> + Send + 'static,
    S: FnOnce(Result<T>) + Send + 'static,
{
    WriterJob::Batched(Box::new(move |connection| {
        let outcome =
            budget_log.measure(kind, operation, || contain_job_panic(|| work(connection?)));
        JobCompletion {
            succeeded: outcome.is_ok(),
            deliver: Box::new(move |group_failure| {
                respond(match (outcome, group_failure) {
                    (Err(own), _) => Err(own),
                    (Ok(_), Some(failure)) => Err(failure.clone()),
                    (Ok(value), None) => Ok(value),
                });
            }),
        }
    }))
}

pub(super) fn run_writer_loop(queue: &WriterQueue, state: &mut WorkerState) {
    while let Some((lane, job)) = queue.pop_with_lane() {
        state.lifecycle.writer_batches.fetch_add(1, Ordering::SeqCst);
        match job {
            WriterJob::Exclusive(job) => job(state),
            WriterJob::Batched(first) => run_batched(queue, state, lane, first),
        }
    }
}

fn next_batched(queue: &WriterQueue, lane: usize) -> Option<BatchedJob> {
    queue.pop_unpreempted(lane, |job| match job {
        WriterJob::Batched(batched) => Ok(batched),
        exclusive @ WriterJob::Exclusive(_) => Err(exclusive),
    })
}

fn run_batched(queue: &WriterQueue, state: &mut WorkerState, lane: usize, first: BatchedJob) {
    match next_batched(queue, lane) {
        None => first(state.connection()).settle(None),
        Some(second) => commit_group(queue, state, lane, VecDeque::from([first, second])),
    }
}

fn commit_group(
    queue: &WriterQueue,
    state: &mut WorkerState,
    lane: usize,
    mut carried: VecDeque<BatchedJob>,
) {
    let mut completions: Vec<JobCompletion> = Vec::new();
    let failure = match state.connection() {
        Ok(connection) => connection
            .immediate_transaction::<(), diesel::result::Error, _>(|connection| {
                while completions.len() < SQL_WRITER_BATCH_JOB_LIMIT {
                    let Some(job) = carried.pop_front().or_else(|| next_batched(queue, lane))
                    else {
                        break;
                    };
                    run_in_savepoint(connection, job, &mut completions)?;
                }
                Ok(())
            })
            .err()
            .map(|error| map_backend_error(GROUP_COMMIT_OPERATION, SQL_DATABASE_SUBJECT, error)),
        Err(error) => Some(error),
    };
    for completion in completions {
        completion.settle(failure.as_ref());
    }
    if let Some(failure) = failure {
        for job in carried {
            job(Err(failure.clone())).settle(None);
        }
    }
}

fn run_in_savepoint(
    connection: &mut SqliteConnection,
    job: BatchedJob,
    completions: &mut Vec<JobCompletion>,
) -> core::result::Result<(), diesel::result::Error> {
    let mut finished = None;
    let scoped = connection.transaction::<(), SavepointFailure, _>(|connection| {
        let completion = job(Ok(connection));
        let succeeded = completion.succeeded;
        finished = Some(completion);
        if succeeded { Ok(()) } else { Err(SavepointFailure::Rejected) }
    });
    completions.extend(finished);
    match scoped {
        Ok(()) | Err(SavepointFailure::Rejected) => Ok(()),
        Err(SavepointFailure::Database(error)) => Err(error),
    }
}
