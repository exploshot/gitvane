use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use std::time::{Duration, Instant};

use gitvane_core::lfs_checkout::LfsTransfer;
use gpui::{App, AsyncApp, Context, Entity, SharedString, WeakEntity};
use shared_errors::{Error, JobCancellationCause, Result};
use texts::{Caption, Label};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::copy;
use crate::messages::{MessageCentre, deliver_from_task};
use crate::runtime::{ReadStart, RuntimeFuture};
use crate::theme;

pub use workspace_runtime::jobs::{is_live_duplicate, is_scheduler_shutdown, is_superseded};

pub const SUPERSEDED_RETRY_LIMIT: u32 = 4;

const PERCENT_SCALE: u64 = 100;
const BYTE_PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobStage {
    Queued,
    Running,
    Waiting,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobOutcome {
    Finished,
    Failed,
    Cancelled,
    Unavailable(Caption),
    Warning(Caption),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveJob {
    pub id: u64,
    pub label: Label,
    pub subject: Option<SharedString>,
    pub stage: JobStage,
    pub completed: u32,
    pub total: Option<u32>,
    pub bytes: Option<(u64, u64)>,
    pub started_at: Instant,
    pub routine: bool,
}

impl ActiveJob {
    fn shown(&self) -> bool {
        !self.routine || self.elapsed(Instant::now()) >= theme::JOB_ROUTINE_VISIBLE_AFTER
    }

    pub fn elapsed(&self, now: Instant) -> Duration {
        now.saturating_duration_since(self.started_at)
    }

    pub fn percent(&self) -> Option<u8> {
        let (completed, total) = match self.bytes {
            Some(bytes) => bytes,
            None => (u64::from(self.completed), u64::from(self.total?)),
        };
        if total == 0 {
            return None;
        }
        let scaled = completed.saturating_mul(PERCENT_SCALE) / total;
        u8::try_from(scaled.min(PERCENT_SCALE)).ok()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinishedJob {
    pub id: u64,
    pub label: Label,
    pub subject: Option<SharedString>,
    pub outcome: JobOutcome,
    pub elapsed: Duration,
    pub openable: Option<PathBuf>,
}

pub type JobCanceller = Rc<dyn Fn(u64, &mut App)>;
pub type JobOpener = Rc<dyn Fn(PathBuf, &mut App)>;

#[derive(Clone)]
pub struct JobAction {
    pub label: Caption,
    pub run: Rc<dyn Fn(&mut App)>,
}

pub struct BackgroundJobs {
    active: Vec<ActiveJob>,
    finished: Vec<FinishedJob>,
    cancellers: HashMap<u64, JobCanceller>,
    actions: HashMap<u64, Vec<JobAction>>,
    next_id: u64,
}

impl BackgroundJobs {
    pub fn new() -> Self {
        Self {
            active: Vec::new(),
            finished: Vec::new(),
            cancellers: HashMap::new(),
            actions: HashMap::new(),
            next_id: 0,
        }
    }

    pub fn running(&self) -> impl Iterator<Item = &ActiveJob> {
        self.active.iter().filter(|job| job.stage == JobStage::Running && job.shown())
    }

    pub fn queued(&self) -> impl Iterator<Item = &ActiveJob> {
        self.active.iter().filter(|job| job.stage == JobStage::Queued && job.shown())
    }

    pub fn finished(&self) -> &[FinishedJob] {
        &self.finished
    }

    pub fn started_count(&self) -> u64 {
        self.next_id
    }

    pub fn active_count(&self) -> usize {
        self.active.len()
    }

    pub fn waiting(&self) -> impl Iterator<Item = &ActiveJob> {
        self.active.iter().filter(|job| job.stage == JobStage::Waiting)
    }

    pub fn current(&self) -> Option<&ActiveJob> {
        self.running().next().or_else(|| self.queued().next()).or_else(|| self.waiting().next())
    }

    pub fn others(&self) -> usize {
        self.active.iter().filter(|job| job.shown()).count().saturating_sub(1)
    }

    pub fn visible(&self) -> bool {
        self.active.iter().any(ActiveJob::shown) || !self.finished.is_empty()
    }

    pub fn start(&mut self, label: impl Into<Label>, cx: &mut Context<Self>) -> u64 {
        self.admit(label.into(), JobStage::Running, false, cx)
    }

    pub fn start_routine(&mut self, label: impl Into<Label>, cx: &mut Context<Self>) -> u64 {
        let id = self.admit(label.into(), JobStage::Running, true, cx);
        Self::notify_when_shown(cx);
        id
    }

    pub fn enqueue_routine(&mut self, label: impl Into<Label>, cx: &mut Context<Self>) -> u64 {
        let id = self.admit(label.into(), JobStage::Queued, true, cx);
        Self::notify_when_shown(cx);
        id
    }

    fn notify_when_shown(cx: &mut Context<Self>) {
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(theme::JOB_ROUTINE_VISIBLE_AFTER).await;
            if let Some(jobs) = this.upgrade() {
                jobs.update(cx, |_, cx| cx.notify());
            }
        })
        .detach();
    }

    pub fn start_routine_cancellable(
        &mut self,
        label: impl Into<Label>,
        canceller: JobCanceller,
        cx: &mut Context<Self>,
    ) -> u64 {
        let id = self.start_routine(label, cx);
        self.cancellers.insert(id, canceller);
        id
    }

    pub fn holds_any<L: Clone + Into<Label>>(&self, labels: &[L]) -> bool {
        let labels: Vec<Label> = labels.iter().cloned().map(Into::into).collect();
        self.active.iter().any(|job| labels.contains(&job.label))
    }

    pub fn start_cancellable(
        &mut self,
        label: impl Into<Label>,
        canceller: JobCanceller,
        cx: &mut Context<Self>,
    ) -> u64 {
        let id = self.start(label, cx);
        self.cancellers.insert(id, canceller);
        id
    }

    pub fn start_waiting(
        &mut self,
        label: impl Into<Label>,
        actions: Vec<JobAction>,
        cx: &mut Context<Self>,
    ) -> u64 {
        let id = self.admit(label.into(), JobStage::Waiting, false, cx);
        self.actions.insert(id, actions);
        id
    }

    pub fn revise(
        &mut self,
        id: u64,
        label: impl Into<Label>,
        actions: Vec<JobAction>,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.job_mut(id)?.label = label.into();
        self.actions.insert(id, actions);
        cx.notify();
        Ok(())
    }

    pub fn actions_of(&self, id: u64) -> &[JobAction] {
        self.actions.get(&id).map_or(&[], Vec::as_slice)
    }

    pub fn cancellable(&self, id: u64) -> bool {
        self.cancellers.contains_key(&id)
    }

    pub fn cancel(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(canceller) = self.cancellers.get(&id).cloned() {
            canceller(id, cx);
        }
    }

    fn admit(
        &mut self,
        label: Label,
        stage: JobStage,
        routine: bool,
        cx: &mut Context<Self>,
    ) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.active.push(ActiveJob {
            id,
            label,
            subject: None,
            stage,
            completed: 0,
            total: None,
            bytes: None,
            started_at: Instant::now(),
            routine,
        });
        cx.notify();
        id
    }

    fn untracked() -> Error {
        Error::Validation { reason: copy::JOB_UNTRACKED.to_owned() }
    }

    fn job_mut(&mut self, id: u64) -> Result<&mut ActiveJob> {
        self.active.iter_mut().find(|job| job.id == id).ok_or_else(Self::untracked)
    }

    pub fn describe(
        &mut self,
        id: u64,
        subject: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.job_mut(id)?.subject = Some(subject.into());
        cx.notify();
        Ok(())
    }

    pub fn report(
        &mut self,
        id: u64,
        completed: u32,
        total: Option<u32>,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let job = self.job_mut(id)?;
        if job.stage == JobStage::Queued {
            job.started_at = Instant::now();
        }
        job.stage = JobStage::Running;
        job.completed = completed;
        job.total = total;
        cx.notify();
        Ok(())
    }

    pub fn discard(&mut self, id: u64, cx: &mut Context<Self>) -> Result<()> {
        self.retire(id)?;
        cx.notify();
        Ok(())
    }

    fn retire(&mut self, id: u64) -> Result<ActiveJob> {
        let index = self.active.iter().position(|job| job.id == id).ok_or_else(Self::untracked)?;
        let job = self.active.remove(index);
        self.cancellers.remove(&job.id);
        self.actions.remove(&job.id);
        Ok(job)
    }

    pub fn finish(&mut self, id: u64, outcome: JobOutcome, cx: &mut Context<Self>) -> Result<()> {
        self.finish_openable(id, outcome, None, cx)
    }

    pub fn finish_openable(
        &mut self,
        id: u64,
        outcome: JobOutcome,
        openable: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let job = self.retire(id)?;
        let elapsed = job.elapsed(Instant::now());
        if matches!(outcome, JobOutcome::Finished | JobOutcome::Cancelled)
            && openable.is_none()
            && elapsed < theme::JOB_ROUTINE_VISIBLE_AFTER
        {
            cx.notify();
            return Ok(());
        }
        self.finished.push(FinishedJob {
            id: job.id,
            label: job.label,
            subject: job.subject,
            outcome,
            elapsed,
            openable,
        });
        let overflow = self.finished.len().saturating_sub(theme::JOB_HISTORY_LIMIT);
        self.finished.drain(..overflow);
        cx.notify();
        Ok(())
    }
}

impl Default for BackgroundJobs {
    fn default() -> Self {
        Self::new()
    }
}

pub fn settle(
    jobs: &Entity<BackgroundJobs>,
    messages: &Entity<MessageCentre>,
    id: u64,
    outcome: JobOutcome,
    cx: &mut AsyncApp,
) {
    let finished = jobs.update(cx, |jobs, cx| jobs.finish(id, outcome, cx));
    report_untracked(messages, finished, cx);
}

pub fn mark_started(
    jobs: &Entity<BackgroundJobs>,
    messages: &Entity<MessageCentre>,
    id: u64,
    cx: &mut AsyncApp,
) {
    let reported =
        jobs.update(cx, |jobs, cx| jobs.report(id, theme::JOB_STARTED_COMPLETED_UNITS, None, cx));
    report_untracked(messages, reported, cx);
}

pub fn describe(
    jobs: &Entity<BackgroundJobs>,
    messages: &Entity<MessageCentre>,
    id: u64,
    subject: String,
    cx: &mut AsyncApp,
) {
    let described = jobs.update(cx, |jobs, cx| jobs.describe(id, subject, cx));
    report_untracked(messages, described, cx);
}

pub fn discard(
    jobs: &Entity<BackgroundJobs>,
    messages: &Entity<MessageCentre>,
    id: u64,
    cx: &mut AsyncApp,
) {
    let discarded = jobs.update(cx, |jobs, cx| jobs.discard(id, cx));
    report_untracked(messages, discarded, cx);
}

fn report_untracked(messages: &Entity<MessageCentre>, outcome: Result<()>, cx: &mut AsyncApp) {
    if let Err(error) = outcome {
        deliver_from_task(messages, copy::JOB_UNTRACKED, Some(error.to_string()), cx);
    }
}

pub async fn track<T>(
    jobs: &Entity<BackgroundJobs>,
    messages: &Entity<MessageCentre>,
    label: impl Into<Label>,
    work: impl Future<Output = Result<T>>,
    cx: &mut AsyncApp,
) -> Result<T> {
    track_classified(jobs, messages, label, work, |_| JobOutcome::Finished, cx).await
}

pub struct JobTracking<T> {
    pub routine: bool,
    pub canceller: Option<JobCanceller>,
    pub classify: fn(&T) -> JobOutcome,
    pub residual: fn(&T) -> Option<(&'static str, String)>,
}

impl<T> JobTracking<T> {
    pub fn finished() -> Self {
        Self {
            routine: false,
            canceller: None,
            classify: |_| JobOutcome::Finished,
            residual: |_| None,
        }
    }

    pub fn routine() -> Self {
        Self { routine: true, ..Self::finished() }
    }
}

pub fn spawn_tracked_with<V: 'static, T: 'static>(
    jobs: Entity<BackgroundJobs>,
    messages: Entity<MessageCentre>,
    label: Option<::texts::Text>,
    tracking: JobTracking<T>,
    work: impl Future<Output = Result<T>> + 'static,
    cx: &mut Context<V>,
    apply: impl FnOnce(&mut V, Result<T>, &mut Context<V>) + 'static,
) {
    let JobTracking { routine, canceller, classify, residual } = tracking;
    cx.spawn(async move |this: WeakEntity<V>, cx: &mut AsyncApp| {
        let outcome = match (label, canceller) {
            (Some(label), Some(canceller)) => {
                track_cancellable_classified(&jobs, &messages, label, canceller, classify, work, cx)
                    .await
            }
            (Some(label), None) if routine => {
                track_routine(&jobs, &messages, label, work, classify, cx).await
            }
            (Some(label), None) => {
                track_classified(&jobs, &messages, label, work, classify, cx).await
            }
            (None, _) => work.await,
        };
        if let Ok(value) = &outcome
            && let Some((summary, detail)) = residual(value)
        {
            deliver_from_task(&messages, summary, Some(detail), cx);
        }
        if let Some(view) = this.upgrade() {
            view.update(cx, |view, cx| {
                apply(view, outcome, cx);
                cx.notify();
            });
        }
    })
    .detach();
}

macro_rules! tracked_view {
    ($view:ty) => {
        impl $view {
            pub(crate) fn spawn_tracked<T: 'static>(
                &self,
                label: impl Into<Option<::texts::Text>>,
                work: impl std::future::Future<Output = shared_errors::Result<T>> + 'static,
                cx: &mut gpui::Context<Self>,
                apply: impl FnOnce(&mut Self, shared_errors::Result<T>, &mut gpui::Context<Self>)
                + 'static,
            ) {
                let (jobs, messages) = (self.jobs.clone(), self.messages.clone());
                $crate::jobs::spawn_tracked_with(
                    jobs,
                    messages,
                    label.into(),
                    $crate::jobs::JobTracking::finished(),
                    work,
                    cx,
                    apply,
                );
            }
        }
    };
}

pub(crate) use tracked_view;

pub async fn run_started<T>(
    jobs: &Entity<BackgroundJobs>,
    messages: &Entity<MessageCentre>,
    id: u64,
    work: impl Future<Output = Result<T>> + ReadStart,
    cx: &mut AsyncApp,
) -> Result<T> {
    let Some(started) = work.read_start() else {
        return work.await;
    };
    let mut work = std::pin::pin!(work);
    let outcome = tokio::select! {
        biased;
        outcome = &mut work => outcome,
        () = started.notified() => {
            mark_started(jobs, messages, id, cx);
            work.as_mut().await
        }
    };
    if !outcome.as_ref().is_err_and(is_cancelled) {
        mark_started(jobs, messages, id, cx);
    }
    outcome
}

pub async fn track_read<T>(
    jobs: &Entity<BackgroundJobs>,
    messages: &Entity<MessageCentre>,
    label: impl Into<Label>,
    work: impl Future<Output = Result<T>> + ReadStart,
    cx: &mut AsyncApp,
) -> Result<T> {
    let id = jobs.update(cx, |jobs, cx| jobs.enqueue_routine(label, cx));
    let result = run_started(jobs, messages, id, work, cx).await;
    settle_result(jobs, messages, id, &result, |_| JobOutcome::Finished, cx);
    result
}

pub async fn track_routine<T>(
    jobs: &Entity<BackgroundJobs>,
    messages: &Entity<MessageCentre>,
    label: impl Into<Label>,
    work: impl Future<Output = Result<T>>,
    classify: impl Fn(&T) -> JobOutcome,
    cx: &mut AsyncApp,
) -> Result<T> {
    let id = jobs.update(cx, |jobs, cx| jobs.start_routine(label, cx));
    settle_work(jobs, messages, id, work, classify, cx).await
}

pub async fn track_classified<T>(
    jobs: &Entity<BackgroundJobs>,
    messages: &Entity<MessageCentre>,
    label: impl Into<Label>,
    work: impl Future<Output = Result<T>>,
    classify: impl Fn(&T) -> JobOutcome,
    cx: &mut AsyncApp,
) -> Result<T> {
    let id = jobs.update(cx, |jobs, cx| jobs.start(label, cx));
    settle_work(jobs, messages, id, work, classify, cx).await
}

pub async fn track_cancellable<T>(
    jobs: &Entity<BackgroundJobs>,
    messages: &Entity<MessageCentre>,
    label: impl Into<Label>,
    canceller: JobCanceller,
    work: impl Future<Output = Result<T>>,
    cx: &mut AsyncApp,
) -> Result<T> {
    track_cancellable_classified(
        jobs,
        messages,
        label,
        canceller,
        |_| JobOutcome::Finished,
        work,
        cx,
    )
    .await
}

pub async fn track_cancellable_classified<T>(
    jobs: &Entity<BackgroundJobs>,
    messages: &Entity<MessageCentre>,
    label: impl Into<Label>,
    canceller: JobCanceller,
    classify: fn(&T) -> JobOutcome,
    work: impl Future<Output = Result<T>>,
    cx: &mut AsyncApp,
) -> Result<T> {
    let id = jobs.update(cx, |jobs, cx| jobs.start_cancellable(label, canceller, cx));
    settle_work(jobs, messages, id, work, classify, cx).await
}

pub async fn settle_work<T>(
    jobs: &Entity<BackgroundJobs>,
    messages: &Entity<MessageCentre>,
    id: u64,
    work: impl Future<Output = Result<T>>,
    classify: impl Fn(&T) -> JobOutcome,
    cx: &mut AsyncApp,
) -> Result<T> {
    let result = work.await;
    settle_result(jobs, messages, id, &result, classify, cx);
    result
}

fn settle_result<T>(
    jobs: &Entity<BackgroundJobs>,
    messages: &Entity<MessageCentre>,
    id: u64,
    result: &Result<T>,
    classify: impl Fn(&T) -> JobOutcome,
    cx: &mut AsyncApp,
) {
    if result.as_ref().is_err_and(is_superseded) {
        discard(jobs, messages, id, cx);
        return;
    }
    let outcome = match result {
        Ok(value) => classify(value),
        Err(error) => failure_outcome(error),
    };
    settle(jobs, messages, id, outcome, cx);
}

pub fn failure_outcome(error: &Error) -> JobOutcome {
    if is_cancelled(error) { JobOutcome::Cancelled } else { JobOutcome::Failed }
}

pub fn is_cancelled(error: &Error) -> bool {
    is_superseded(error) || is_user_cancelled(error)
}

pub fn is_user_cancelled(error: &Error) -> bool {
    match error {
        Error::JobCancelled { cause, .. } => *cause == JobCancellationCause::RequestedByUser,
        Error::AiHelp { reason: shared_errors::AiHelpRefusal::Cancelled } => true,
        error => error.is_job_cancelled(),
    }
}

pub fn is_endpoint_unsupported(error: &Error) -> bool {
    matches!(error, Error::RepositoryEndpointUnsupported { .. })
}

pub async fn retry_superseded<T>(mut read: impl FnMut() -> RuntimeFuture<T>) -> Result<T> {
    let mut retries = 0;
    loop {
        match read().await {
            Err(error)
                if is_superseded(&error)
                    && !is_live_duplicate(&error)
                    && retries < SUPERSEDED_RETRY_LIMIT =>
            {
                retries += 1
            }
            result => return result,
        }
    }
}

pub fn follow_lfs_checkouts(
    mut transfers: UnboundedReceiver<Arc<LfsTransfer>>,
    jobs: Entity<BackgroundJobs>,
    messages: Entity<MessageCentre>,
    cx: &mut App,
) {
    cx.spawn(async move |cx: &mut AsyncApp| {
        while let Some(transfer) = transfers.recv().await {
            let (jobs, messages) = (jobs.clone(), messages.clone());
            cx.spawn(async move |cx: &mut AsyncApp| {
                let canceller: JobCanceller = {
                    let transfer = Arc::clone(&transfer);
                    Rc::new(move |_id: u64, _cx: &mut App| transfer.cancel())
                };
                let timer = cx.background_executor().clone();
                let progress = (Arc::clone(transfer.received()), transfer.bytes);
                let label = if transfer.sends {
                    copy::LFS_UPLOAD_JOB_LABEL
                } else {
                    copy::LFS_DOWNLOAD_JOB_LABEL
                };
                let finished = async move {
                    while !transfer.is_finished() {
                        timer.timer(BYTE_PROGRESS_INTERVAL).await;
                    }
                    transfer.outcome()
                };
                let tracked =
                    track_lfs_transfer(&jobs, &messages, canceller, finished, progress, label, cx)
                        .await;
                if let Err(error) = tracked {
                    tracing::debug!(%error, "a Git LFS transfer ended early");
                }
            })
            .detach();
        }
    })
    .detach();
}

pub async fn track_lfs_download<T>(
    jobs: &Entity<BackgroundJobs>,
    messages: &Entity<MessageCentre>,
    canceller: JobCanceller,
    work: impl Future<Output = Result<T>>,
    progress: (Arc<AtomicU64>, u64),
    cx: &mut AsyncApp,
) -> Result<T> {
    let label = copy::LFS_DOWNLOAD_JOB_LABEL;
    track_lfs_transfer(jobs, messages, canceller, work, progress, label, cx).await
}

async fn track_lfs_transfer<T>(
    jobs: &Entity<BackgroundJobs>,
    messages: &Entity<MessageCentre>,
    canceller: JobCanceller,
    work: impl Future<Output = Result<T>>,
    progress: (Arc<AtomicU64>, u64),
    label: impl Into<Label>,
    cx: &mut AsyncApp,
) -> Result<T> {
    let id = jobs.update(cx, |jobs, cx| {
        let id = jobs.start_cancellable(label, canceller, cx);
        jobs.job_mut(id)?.bytes = Some((0, progress.1));
        Ok::<u64, Error>(id)
    })?;
    let mut work = std::pin::pin!(work);
    let mut shown = 0;
    let result = loop {
        let timer = cx.background_executor().timer(BYTE_PROGRESS_INTERVAL);
        tokio::select! {
            biased;
            result = &mut work => break result,
            () = timer => {
                let bytes = progress.0.load(Ordering::Relaxed).min(progress.1);
                if bytes != shown {
                    let reported = jobs.update(cx, |jobs, cx| {
                        jobs.job_mut(id)?.bytes = Some((bytes, progress.1));
                        cx.notify();
                        Ok(())
                    });
                    report_untracked(messages, reported, cx);
                    shown = bytes;
                }
            }
        }
    };
    settle_result(jobs, messages, id, &result, |_| JobOutcome::Finished, cx);
    result
}
