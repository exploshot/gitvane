use std::sync::Arc;

use shared_errors::Result;

use super::{
    Job, SQL_WRITER_BATCH_BYTE_LIMIT, SQL_WRITER_BATCH_JOB_LIMIT, WRITER_LANE_COUNT, WorkerState,
    contain_job_panic,
};
use crate::sql::job_budget::{JobBudgetLog, JobKind};
use crate::sql::lane_queue::LaneQueue;

pub(super) type WriterQueue = LaneQueue<WriterJob, WRITER_LANE_COUNT>;

pub(super) enum WriterJob {
    Exclusive(Job),
    Batched(BatchedJob),
}

impl WriterJob {
    pub(super) fn exclusive(job: Job) -> Self {
        Self::Exclusive(job)
    }
}

pub(super) struct BatchedJob {
    payload_bytes: usize,
    run: Box<dyn FnOnce() + Send>,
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
    F: FnOnce() -> Result<T> + Send + 'static,
    S: FnOnce(Result<T>) + Send + 'static,
{
    WriterJob::Batched(BatchedJob {
        payload_bytes,
        run: Box::new(move || {
            respond(budget_log.measure(kind, operation, || contain_job_panic(work)));
        }),
    })
}

pub(super) fn run_writer_loop(queue: &WriterQueue, state: &mut WorkerState) {
    while let Some((lane, job)) = queue.pop_with_lane() {
        match job {
            WriterJob::Exclusive(job) => job(state),
            WriterJob::Batched(first) => run_batched(queue, lane, first),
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

fn run_batched(queue: &WriterQueue, lane: usize, first: BatchedJob) {
    let mut budget = GroupBudget::default();
    budget.charge(&first);
    (first.run)();
    while let Some(job) = next_batched(queue, lane, &mut budget) {
        (job.run)();
    }
}
