use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Instant;

use diesel::prelude::*;
use shared_errors::{Error, Result};

use super::{
    Job, SQL_DATABASE_SUBJECT, SQL_WRITER_BATCH_BYTE_LIMIT, SQL_WRITER_BATCH_JOB_LIMIT,
    WRITER_LANE_COUNT, WorkerState, contain_job_panic,
};
use crate::sql::error::map_backend_error;
use crate::sql::job_budget::{JobBudgetLog, JobKind};
use crate::sql::lane_queue::LaneQueue;

const GROUP_COMMIT_OPERATION: &str = "sql_store_group_commit";

pub(super) type WriterQueue = LaneQueue<WriterJob, WRITER_LANE_COUNT>;

type BatchedRun = Box<dyn FnOnce(Result<&mut SqliteConnection>) -> JobCompletion + Send>;

type CompletionDelivery = Box<dyn FnOnce(Option<&Error>) + Send>;

pub(super) enum WriterJob {
    Exclusive { job: Job, dispatched_at: Instant },
    Batched(BatchedJob),
}

impl WriterJob {
    pub(super) fn exclusive(job: Job) -> Self {
        Self::Exclusive { job, dispatched_at: Instant::now() }
    }
}

pub(super) struct BatchedJob {
    payload_bytes: usize,
    dispatched_at: Instant,
    run: BatchedRun,
}

impl BatchedJob {
    fn run(self, connection: Result<&mut SqliteConnection>) -> JobCompletion {
        (self.run)(connection)
    }
}

struct JobCompletion {
    succeeded: bool,
    deliver: CompletionDelivery,
}

impl JobCompletion {
    fn settle(self, group_failure: Option<&Error>) {
        (self.deliver)(group_failure);
    }
}

#[derive(Default)]
struct GroupBudget {
    jobs: usize,
    payload_bytes: usize,
}

impl GroupBudget {
    fn admits(&self, job: &BatchedJob) -> bool {
        self.jobs < SQL_WRITER_BATCH_JOB_LIMIT
            && self.payload_bytes.saturating_add(job.payload_bytes) <= SQL_WRITER_BATCH_BYTE_LIMIT
    }

    fn charge(&mut self, job: &BatchedJob) {
        self.jobs += 1;
        self.payload_bytes = self.payload_bytes.saturating_add(job.payload_bytes);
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
    payload_bytes: usize,
    budget_log: Arc<JobBudgetLog>,
    work: F,
    respond: S,
) -> WriterJob
where
    T: Send + 'static,
    F: FnOnce(&mut SqliteConnection) -> Result<T> + Send + 'static,
    S: FnOnce(Result<T>) + Send + 'static,
{
    WriterJob::Batched(BatchedJob {
        payload_bytes,
        dispatched_at: Instant::now(),
        run: Box::new(move |connection| {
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
        }),
    })
}

pub(super) fn run_writer_loop(queue: &WriterQueue, state: &mut WorkerState) {
    while let Some((lane, job)) = queue.pop_with_lane() {
        match job {
            WriterJob::Exclusive { job, dispatched_at } => {
                state.begin_job(dispatched_at);
                job(state);
            }
            WriterJob::Batched(first) => run_batched(queue, state, lane, first),
        }
    }
}

fn next_batched(queue: &WriterQueue, lane: usize, budget: &mut GroupBudget) -> Option<BatchedJob> {
    let admitted = queue.pop_unpreempted(lane, |job| match job {
        WriterJob::Batched(batched) if budget.admits(&batched) => Ok(batched),
        declined => Err(declined),
    })?;
    budget.charge(&admitted);
    Some(admitted)
}

fn run_batched(queue: &WriterQueue, state: &mut WorkerState, lane: usize, first: BatchedJob) {
    state.begin_job(first.dispatched_at);
    let mut budget = GroupBudget::default();
    budget.charge(&first);
    match next_batched(queue, lane, &mut budget) {
        None => run_lone(state, first).settle(None),
        Some(second) => {
            state.lifecycle.record_grouped_writer_transaction();
            commit_group(queue, state, lane, budget, VecDeque::from([first, second]));
        }
    }
}

fn run_lone(state: &mut WorkerState, job: BatchedJob) -> JobCompletion {
    match state.acquire_writer_lock() {
        Ok(lock) => {
            let completion = job.run(state.connection());
            drop(lock);
            completion
        }
        Err(refusal) => job.run(Err(refusal)),
    }
}

fn commit_group(
    queue: &WriterQueue,
    state: &mut WorkerState,
    lane: usize,
    mut budget: GroupBudget,
    mut carried: VecDeque<BatchedJob>,
) {
    let mut completions: Vec<JobCompletion> = Vec::new();
    let failure = match state.acquire_writer_lock() {
        Ok(lock) => {
            let committed = match state.connection() {
                Ok(connection) => connection
                    .immediate_transaction::<(), diesel::result::Error, _>(|connection| {
                        while let Some(job) =
                            carried.pop_front().or_else(|| next_batched(queue, lane, &mut budget))
                        {
                            run_in_savepoint(connection, job, &mut completions)?;
                        }
                        Ok(())
                    })
                    .err()
                    .map(|error| {
                        map_backend_error(GROUP_COMMIT_OPERATION, SQL_DATABASE_SUBJECT, error)
                    }),
                Err(error) => Some(error),
            };
            drop(lock);
            committed
        }
        Err(refusal) => Some(refusal),
    };
    for completion in completions {
        completion.settle(failure.as_ref());
    }
    if let Some(failure) = failure {
        for job in carried {
            job.run(Err(failure.clone())).settle(None);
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
        let completion = job.run(Ok(connection));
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
