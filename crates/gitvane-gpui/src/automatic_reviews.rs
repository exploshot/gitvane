use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use gitvane_core::automatic_reviews::{AutomaticReviews, ReviewOutcome, review_day};
use gitvane_core::notifications::PullRequestFact;
use gpui::{App, AppContext, AsyncApp, Entity};
use shared_errors::Result;
use shared_types::automatic_review::{
    AutomaticReviewState, REVIEW_RUNS, ReviewPass, StoredAutomaticReview,
};
use tokio::sync::Mutex;
use tokio::sync::mpsc::unbounded_channel;

use crate::copy;
use crate::jobs::{BackgroundJobs, JobCanceller, JobOutcome, is_cancelled, settle};
use crate::messages::{MessageCentre, deliver_from_task};
use crate::model::{NoticeScope, ReviewFeed, SharedReviewFeed, review_notice};
use crate::runtime::RepositoryRuntime;
use crate::theme;
use texts::Label;

#[derive(Clone)]
struct Surfaces {
    runtime: RepositoryRuntime,
    jobs: Entity<BackgroundJobs>,
    messages: Entity<MessageCentre>,
    feed: Entity<ReviewFeed>,
    reviews: Arc<Mutex<AutomaticReviews>>,
}

pub fn follow_automatic_reviews(
    runtime: RepositoryRuntime,
    jobs: Entity<BackgroundJobs>,
    messages: Entity<MessageCentre>,
    profile_directory: &Path,
    cx: &mut App,
) {
    let feed = cx.new(|_| ReviewFeed::default());
    let reviews = Arc::new(Mutex::new(AutomaticReviews::new(profile_directory)));
    cx.set_global(SharedReviewFeed { feed: feed.clone(), reviews: Arc::clone(&reviews) });
    let surfaces = Surfaces { runtime, jobs, messages, feed, reviews };
    cx.spawn(async move |cx: &mut AsyncApp| {
        loop {
            cx.background_executor().timer(theme::AUTOMATIC_REVIEW_INTERVAL).await;
            match surfaces.runtime.due_automatic_reviews(Arc::clone(&surfaces.reviews)).await {
                Ok(due) => {
                    for fact in due {
                        let surfaces = surfaces.clone();
                        cx.spawn(async move |cx: &mut AsyncApp| {
                            let pull_request = fact.identity.clone();
                            run_review(&surfaces, fact, cx).await;
                            surfaces.reviews.lock().await.ended(&pull_request);
                        })
                        .detach();
                    }
                }
                Err(error) => report_unavailable(&surfaces, error.to_string(), cx),
            }
        }
    })
    .detach();
}

fn report_unavailable(surfaces: &Surfaces, detail: String, cx: &mut AsyncApp) {
    if surfaces.feed.update(cx, |feed, _| feed.first_report(detail.clone())) {
        let summary = copy::AUTOMATIC_REVIEW_UNAVAILABLE;
        deliver_from_task(&surfaces.messages, summary, Some(detail), cx);
    }
}

fn canceller(
    surfaces: &Surfaces,
    fact: &PullRequestFact,
    cancelled: Rc<Cell<bool>>,
) -> JobCanceller {
    let runtime = surfaces.runtime.clone();
    let messages = surfaces.messages.clone();
    let pull_request = fact.identity.clone();
    Rc::new(move |_, cx| {
        cancelled.set(true);
        let cancelling = runtime.cancel_automatic_review(pull_request.clone());
        let messages = messages.clone();
        cx.spawn(async move |cx: &mut AsyncApp| {
            if let Err(error) = cancelling.await {
                let detail = Some(error.to_string());
                deliver_from_task(&messages, copy::AUTOMATIC_REVIEW_CANCEL_FAILED, detail, cx);
            }
        })
        .detach();
    })
}

async fn run_review(surfaces: &Surfaces, fact: PullRequestFact, cx: &mut AsyncApp) {
    let (sender, mut started) = unbounded_channel();
    let mut work = surfaces.runtime.prepare_automatic_review(fact.clone(), move |review| {
        if let Err(error) = sender.send(review.clone()) {
            tracing::warn!(%error, "the start of an automatic review reached no listener");
        }
    });
    let cancelled = Rc::new(Cell::new(false));
    let mut job = None;
    let outcome = loop {
        let poll = cx.background_executor().timer(theme::AUTOMATIC_REVIEW_PROGRESS_INTERVAL);
        tokio::select! {
            biased;
            Some(review) = started.recv() => {
                if job.is_none() {
                    let canceller = canceller(surfaces, &fact, Rc::clone(&cancelled));
                    let number = review.number;
                    let label = Label::sentence(move || copy::review_job_label(number));
                    let id = surfaces.jobs.update(cx, |jobs, cx| {
                        jobs.start_cancellable(label, canceller, cx)
                    });
                    job = Some((id, None));
                }
                follow_pass(surfaces, &review, &mut job, cx);
            }
            outcome = &mut work => break outcome,
            () = poll => {
                if job.is_some() {
                    match surfaces.runtime.running_automatic_reviews().await {
                        Ok(running) => {
                            for (_, review) in running {
                                if review.pull_request == fact.identity {
                                    follow_pass(surfaces, &review, &mut job, cx);
                                }
                            }
                        }
                        Err(error) => report_unavailable(surfaces, error.to_string(), cx),
                    }
                }
            }
        }
    };
    surfaces.feed.update(cx, |_, cx| cx.notify());
    if let Some((id, _)) = job {
        let ended = job_outcome(&outcome, cancelled.get());
        settle(&surfaces.jobs, &surfaces.messages, id, ended, cx);
    }
    if !cancelled.get() {
        report_outcome(surfaces, &fact, outcome, cx);
    }
}

fn follow_pass(
    surfaces: &Surfaces,
    review: &StoredAutomaticReview,
    job: &mut Option<(u64, Option<ReviewPass>)>,
    cx: &mut AsyncApp,
) {
    let AutomaticReviewState::Running { pass, .. } = review.state else {
        return;
    };
    let Some((id, shown)) = job else {
        return;
    };
    if *shown == Some(pass) {
        return;
    }
    *shown = Some(pass);
    let completed = match pass {
        ReviewPass::Find => 0,
        ReviewPass::Disprove => 1,
    };
    let reported = surfaces
        .jobs
        .update(cx, |jobs, cx| jobs.report(*id, completed, Some(u32::from(REVIEW_RUNS)), cx));
    if let Err(error) = reported {
        deliver_from_task(&surfaces.messages, copy::JOB_UNTRACKED, Some(error.to_string()), cx);
    }
    surfaces.feed.update(cx, |_, cx| cx.notify());
}

fn job_outcome(outcome: &Result<ReviewOutcome>, cancelled: bool) -> JobOutcome {
    if cancelled {
        return JobOutcome::Cancelled;
    }
    match outcome {
        Ok(ReviewOutcome::Finished(review))
            if matches!(review.state, AutomaticReviewState::Failed { .. }) =>
        {
            JobOutcome::Failed
        }
        Ok(_) => JobOutcome::Finished,
        Err(error) if is_cancelled(error) => JobOutcome::Cancelled,
        Err(_) => JobOutcome::Failed,
    }
}

fn report_outcome(
    surfaces: &Surfaces,
    fact: &PullRequestFact,
    outcome: Result<ReviewOutcome>,
    cx: &mut AsyncApp,
) {
    let state = match outcome {
        Ok(ReviewOutcome::NotApplicable) => return,
        Ok(ReviewOutcome::Skipped(skip)) => AutomaticReviewState::Skipped(skip),
        Ok(ReviewOutcome::Finished(review)) => review.state,
        Err(error) => {
            let detail = format!("{} #{}: {error}", fact.repository, fact.number);
            return report_unavailable(surfaces, detail, cx);
        }
    };
    let today = review_day();
    let scope = NoticeScope {
        account: &fact.identity.provider_account_id,
        repository: &fact.repository,
        number: fact.number,
        head_oid: &fact.head_oid,
        day: &today,
    };
    let Some(notice) = review_notice(&state, &scope) else {
        return;
    };
    if surfaces.feed.update(cx, |feed, _| feed.first_report(notice.key)) {
        deliver_from_task(&surfaces.messages, notice.summary, Some(notice.detail), cx);
    }
}
