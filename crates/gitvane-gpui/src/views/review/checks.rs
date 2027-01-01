use crate::clipboard::copy_to_clipboard;
use crate::messages::push_severity;
use shared_types::ci_runs::CiStep;

use super::*;

impl ReviewView {
    pub(super) fn load_ci(&mut self, cx: &mut Context<Self>) {
        if self.ci.is_some() {
            return;
        }
        self.ci = Some(CiInsightsBody::Loading);
        self.ci_generation += 1;
        let generation = self.ci_generation;
        let Some(repository) = self.repository(copy::REVIEW_LOAD_FAILED.as_str(), cx) else {
            self.ci = None;
            return;
        };
        let loading = self.runtime.repository_ci_insights(repository, self.model.target().number);
        spawn_ci_insights(
            self.jobs.clone(),
            self.messages.clone(),
            loading,
            cx,
            move |view, outcome, cx| {
                if view.ci_generation != generation {
                    return;
                }
                match outcome {
                    Ok(body) => view.ci = Some(body),
                    Err(error) => {
                        view.ci = None;
                        view.report(copy::REPO_PR_CI_FAILED.as_str(), &error, cx);
                    }
                }
            },
        );
    }

    pub(super) fn refresh_check_detail(&mut self, cx: &mut Context<Self>) {
        let open = self.check_log.detail.0.as_ref();
        let Some(job_id) = open.and_then(|(check, _)| check.job_id.as_deref()) else {
            return;
        };
        let Some(check) = self.model.check_by_job(job_id).cloned() else {
            self.handle(ReviewAction::CloseCheckLog, cx);
            let error = Error::Validation { reason: copy::REVIEW_CHECK_INVALID.to_owned() };
            self.report(copy::REVIEW_CHECK_LOG_FAILED.as_str(), &error, cx);
            return;
        };
        if check.log_job().is_none() {
            self.check_log.drop_log();
        }
        if let Some((open, _)) = &mut self.check_log.detail.0 {
            *open = check;
        }
    }

    pub(super) fn open_check(&mut self, job_id: &str, jump: CheckJump, cx: &mut Context<Self>) {
        let Some(check) = self.model.check_by_job(job_id).cloned() else {
            let error = Error::Validation { reason: copy::REVIEW_CHECK_INVALID.to_owned() };
            self.report(copy::REVIEW_CHECK_LOG_FAILED.as_str(), &error, cx);
            return;
        };
        self.show_check(check, jump, cx);
    }

    pub(super) fn show_check(
        &mut self,
        check: ReviewCheck,
        jump: CheckJump,
        cx: &mut Context<Self>,
    ) {
        let log = check
            .log_job()
            .map(|job_id| CheckLog::new(job_id.to_owned(), self.model.check_running(job_id)));
        self.show_check_log(check, log, jump, cx);
    }

    pub(super) fn rerun_check_job(&mut self, cx: &mut Context<Self>) {
        let Some(job_id) = self.model.rerun_confirming().map(str::to_owned) else {
            return;
        };
        let Some(repository) = self.repository(copy::PR_RERUN_JOB_FAILED.as_str(), cx) else {
            self.model.cancel_rerun_confirm();
            return;
        };
        let Some(expected_head) = self.current_head() else {
            self.model.cancel_rerun_confirm();
            let error = Error::Validation { reason: copy::PR_ACTION_NO_HEAD.to_owned() };
            self.report(copy::PR_RERUN_JOB_FAILED.as_str(), &error, cx);
            return;
        };
        let command = PullRequestCommand::Action(ProviderPullRequestActionRequest {
            repository,
            number: self.model.target().number,
            expected_head,
            action: ProviderPullRequestAction::RerunJob { job_id: job_id.clone() },
        });
        let work = match pull_request_command_work(&self.runtime, None, command.clone()) {
            Ok(work) => work,
            Err(error) => {
                self.model.cancel_rerun_confirm();
                self.report(command.job_and_failure().1.as_str(), &error, cx);
                return;
            }
        };
        self.model.start_rerun(&job_id);
        let settled_job = job_id.clone();
        spawn_pull_request_command(
            &command,
            work,
            (self.jobs.clone(), self.messages.clone()),
            |view: &mut Self| &mut view.bar,
            |_: &mut Self, _: &Error, _: &mut Context<Self>| false,
            move |view: &mut Self, delivered, cx| {
                view.model.end_rerun(&settled_job, delivered);
                if delivered {
                    push_severity(
                        &view.messages,
                        MessageSeverity::Info,
                        copy::REVIEW_CHECK_RERUN_QUEUED,
                        None,
                        None,
                        cx,
                    );
                    view.ci = None;
                    view.load_ci(cx);
                    view.reload_checks(cx);
                }
            },
            cx,
        );
    }

    pub(super) fn pull_request_bar_action(
        &mut self,
        action: PullRequestBarAction,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.model.pull_request_row() else {
            let error =
                Error::Validation { reason: copy::REVIEW_PULL_REQUEST_UNAVAILABLE.to_owned() };
            self.report(copy::PR_ACTION_FAILED_TO_START.as_str(), &error, cx);
            return;
        };
        match self.bar.apply(action, row, self.linked.is_some()) {
            PullRequestBarEffect::None | PullRequestBarEffect::OpenReview(_) => {}
            PullRequestBarEffect::OpenInBrowser(_) => self.open_provider(cx),
            PullRequestBarEffect::StartStack(seed) => {
                match self.repository.as_ref().and_then(WeakEntity::upgrade) {
                    Some(repository) => {
                        repository.update(cx, |view, cx| view.start_stack(seed, cx));
                        cx.emit(ReviewEvent::ShowRepository(repository));
                    }
                    None => {
                        let reason = copy::PR_START_STACK_REPOSITORY_CLOSED.to_owned();
                        let error = Error::Validation { reason };
                        self.report(copy::PR_ACTION_FAILED_TO_START.as_str(), &error, cx);
                    }
                }
            }
            PullRequestBarEffect::Copy(text, line) => copy_to_clipboard(text, line, cx),
            PullRequestBarEffect::Run(command) => self.run_pull_request_command(command, cx),
            PullRequestBarEffect::SearchReviewers(query) => {
                let pool = match self.repository.as_ref().and_then(WeakEntity::upgrade) {
                    Some(repository) => repository.read(cx).reviewer_pool(row),
                    None => self.model.target().reviewer_pool(row),
                };
                let revision = self.bar.begin_reviewer_search(pool);
                let runtime = self.runtime.clone();
                let row = row.clone();
                spawn_reviewer_search(
                    revision,
                    move || Ok(runtime.reviewer_candidates(&row, query)),
                    self.messages.clone(),
                    |view: &mut Self| &mut view.bar,
                    Self::pull_request_bar_action,
                    cx,
                );
            }
            PullRequestBarEffect::CountDrafts(revision, command) => spawn_sent_drafts(
                revision,
                *command,
                &self.runtime,
                self.messages.clone(),
                |view: &mut Self| &mut view.bar,
                cx,
            ),
            PullRequestBarEffect::Refused(reason) => {
                self.messages.update(cx, |messages, cx| messages.push_warning(reason, cx))
            }
            PullRequestBarEffect::Failed(error) => {
                self.report(copy::PR_ACTION_FAILED_TO_START.as_str(), &error, cx)
            }
        }
        cx.notify();
    }

    fn run_pull_request_command(&mut self, command: PullRequestCommand, cx: &mut Context<Self>) {
        let linked = self.linked.as_ref().map(|linked| linked.path.as_path());
        let posted_comment = command.posted_comment();
        match pull_request_command_work(&self.runtime, linked, command.clone()) {
            Ok(work) => spawn_pull_request_command(
                &command,
                work,
                (self.jobs.clone(), self.messages.clone()),
                |view: &mut Self| &mut view.bar,
                |view: &mut Self, error: &Error, cx: &mut Context<Self>| {
                    if matches!(
                        error,
                        Error::SwitchMutationRefused {
                            reason: shared_errors::SwitchMutationRefusal::FilesInTheWay { .. },
                            ..
                        }
                    ) {
                        view.report(copy::SWITCH_BLOCKED_OPEN_REPOSITORY.as_str(), error, cx);
                        true
                    } else {
                        false
                    }
                },
                move |view: &mut Self, delivered, cx| {
                    view.bar.finish(delivered, posted_comment.as_ref());
                    view.refresh_merge_options(true, cx);
                    if delivered {
                        view.refresh(cx);
                    }
                },
                cx,
            ),
            Err(error) => {
                self.bar.finish(false, command.posted_comment().as_ref());
                self.report(command.job_and_failure().1.as_str(), &error, cx);
            }
        }
    }

    pub(super) fn apply_snapshot_checks(
        &mut self,
        checks: &[ProviderCheck],
        cx: &mut Context<Self>,
    ) {
        self.model.refresh_snapshot_checks(checks);
        self.refresh_check_detail(cx);
        let running = self.check_log.detail.log().map(|log| self.model.check_running(log.job_id()));
        if let Some(running) = running {
            self.settle_check_log(running, cx);
        }
        cx.notify();
    }

    fn reload_checks(&mut self, cx: &mut Context<Self>) {
        let Some(repository) = self.repository(copy::REVIEW_LOAD_FAILED.as_str(), cx) else {
            return;
        };
        let loading = self.runtime.provider_review_status(repository, self.model.target().number);
        self.spawn_tracked(
            copy::JOB_LOADING_REVIEW_STATUS.as_str(),
            loading,
            cx,
            |view, outcome, cx| match outcome {
                Ok(status) => {
                    view.model.refresh_checks(&status);
                    view.refresh_check_detail(cx);
                    view.report_checks_failure(&split_status_diagnostics(&status).0, cx);
                }
                Err(error) => view.report(copy::REVIEW_LOAD_FAILED.as_str(), &error, cx),
            },
        );
    }
}

impl CheckLogHost for ReviewView {
    type Subject = ReviewCheck;

    fn log_pane(&mut self) -> &mut CheckLogPane<ReviewCheck> {
        &mut self.check_log
    }

    fn log_tracking(&self) -> (Entity<BackgroundJobs>, Entity<MessageCentre>) {
        (self.jobs.clone(), self.messages.clone())
    }

    fn request_check_log(
        &mut self,
        job_id: String,
        searched: Option<String>,
        cx: &mut Context<Self>,
    ) -> Option<RuntimeFuture<ProviderJobLog>> {
        let repository = self.repository(copy::REVIEW_LOAD_FAILED.as_str(), cx)?;
        Some(self.runtime.provider_job_log(repository, job_id, searched))
    }

    fn request_check_steps(
        &mut self,
        job_id: String,
        cx: &mut Context<Self>,
    ) -> Option<RuntimeFuture<Vec<CiStep>>> {
        let repository = self.repository(copy::REVIEW_LOAD_FAILED.as_str(), cx)?;
        Some(self.runtime.check_job_steps(repository, job_id))
    }
}
