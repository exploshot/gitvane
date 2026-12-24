use super::*;

impl ReviewView {
    pub(super) fn copy_check_log(&mut self, cx: &mut Context<Self>) {
        let copied = self.check_detail.log().map_or_else(
            || {
                Err(Error::Validation {
                    reason: copy::REVIEW_CHECK_LOG_COPY_UNAVAILABLE.to_owned(),
                })
            },
            |log| log.copyable_text().map(|text| (text, log.truncated())),
        );
        match copied {
            Ok((text, truncated)) => {
                let announcement = if truncated {
                    copy::REVIEW_CHECK_LOG_COPIED_TRUNCATED
                } else {
                    copy::REVIEW_CHECK_LOG_COPIED
                }
                .to_owned();
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                self.messages.update(cx, |messages, cx| {
                    messages.push_severity(MessageSeverity::Info, announcement, None, None, cx)
                });
            }
            Err(error) => self.report(copy::REVIEW_CHECK_LOG_COPY_FAILED, &error, cx),
        }
    }

    pub(super) fn load_ci(&mut self, cx: &mut Context<Self>) {
        if self.ci.is_some() {
            return;
        }
        self.ci = Some(CiInsightsBody::Loading);
        self.ci_generation += 1;
        let generation = self.ci_generation;
        let Some(repository) = self.repository(copy::REVIEW_LOAD_FAILED, cx) else {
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
                        view.report(copy::REPO_PR_CI_FAILED, &error, cx);
                    }
                }
            },
        );
    }

    pub(super) fn refresh_check_detail(&mut self, cx: &mut Context<Self>) {
        let open = self.check_detail.0.as_ref();
        let Some(job_id) = open.and_then(|(check, _)| check.job_id.as_deref()) else {
            return;
        };
        let Some(check) = self.model.check_by_job(job_id).cloned() else {
            self.handle(ReviewAction::CloseCheckLog, cx);
            let error = Error::Validation { reason: copy::REVIEW_CHECK_INVALID.to_owned() };
            self.report(copy::REVIEW_CHECK_LOG_FAILED, &error, cx);
            return;
        };
        if let Some((open, log)) = &mut self.check_detail.0 {
            if check.log_job().is_none() {
                self.check_log_generation += 1;
                *log = None;
            }
            *open = check;
        }
    }

    pub(super) fn open_check(&mut self, job_id: &str, jump: CheckJump, cx: &mut Context<Self>) {
        let Some(check) = self.model.check_by_job(job_id).cloned() else {
            self.check_jump = CheckJump::AtTop;
            let error = Error::Validation { reason: copy::REVIEW_CHECK_INVALID.to_owned() };
            self.report(copy::REVIEW_CHECK_LOG_FAILED, &error, cx);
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
        let loads = log.is_some();
        self.check_log_generation += 1;
        self.check_detail = CheckDetail(Some((check, log)));
        self.check_jump = jump;
        self.check_log_ticks = 0;
        self.check_log_scroll.set_offset(point(px(0.0), px(0.0)));
        self.check_log_focus_pending = true;
        if loads {
            self.reload_check_log(None, cx);
        }
    }

    pub(super) fn rerun_check_job(&mut self, cx: &mut Context<Self>) {
        let Some(job_id) = self.model.rerun_confirming().map(str::to_owned) else {
            return;
        };
        let Some(repository) = self.repository(copy::PR_RERUN_JOB_FAILED, cx) else {
            self.model.cancel_rerun_confirm();
            return;
        };
        let Some(expected_head) = self.current_head() else {
            self.model.cancel_rerun_confirm();
            let error = Error::Validation { reason: copy::PR_ACTION_NO_HEAD.to_owned() };
            self.report(copy::PR_RERUN_JOB_FAILED, &error, cx);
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
                self.report(command.failure_summary(), &error, cx);
                return;
            }
        };
        self.model.start_rerun(&job_id);
        let settled_job = job_id.clone();
        spawn_pull_request_command(
            &command,
            work,
            self.jobs.clone(),
            self.messages.clone(),
            |_: &mut Self, _: &Error, _: &mut Context<Self>| false,
            move |view: &mut Self, delivered, cx| {
                view.model.end_rerun(&settled_job, delivered);
                if delivered {
                    view.messages.update(cx, |messages, cx| {
                        messages.push_severity(
                            MessageSeverity::Info,
                            copy::REVIEW_CHECK_RERUN_QUEUED,
                            None,
                            None,
                            cx,
                        )
                    });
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
            self.report(copy::PR_ACTION_FAILED_TO_START, &error, cx);
            return;
        };
        match self.bar.apply(action, row, self.linked.is_some()) {
            PullRequestBarEffect::None | PullRequestBarEffect::OpenReview(_) => {}
            PullRequestBarEffect::OpenInBrowser(_) => self.open_provider(cx),
            PullRequestBarEffect::Copy(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text))
            }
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
            PullRequestBarEffect::Refused(reason) => {
                self.messages.update(cx, |messages, cx| messages.push_warning(reason, cx))
            }
            PullRequestBarEffect::Failed(error) => {
                self.report(copy::PR_ACTION_FAILED_TO_START, &error, cx)
            }
        }
        cx.notify();
    }

    fn run_pull_request_command(&mut self, command: PullRequestCommand, cx: &mut Context<Self>) {
        let linked = self.linked.as_ref().map(|linked| linked.path.as_path());
        match pull_request_command_work(&self.runtime, linked, command.clone()) {
            Ok(work) => spawn_pull_request_command(
                &command,
                work,
                self.jobs.clone(),
                self.messages.clone(),
                |view: &mut Self, error: &Error, cx: &mut Context<Self>| {
                    if matches!(
                        error,
                        Error::SwitchMutationRefused {
                            reason: shared_errors::SwitchMutationRefusal::FilesInTheWay { .. },
                            ..
                        }
                    ) {
                        view.report(copy::SWITCH_BLOCKED_OPEN_REPOSITORY, error, cx);
                        true
                    } else {
                        false
                    }
                },
                |view: &mut Self, delivered, cx| {
                    view.bar.finish(delivered);
                    view.refresh_merge_options(true, cx);
                    if delivered {
                        view.refresh(cx);
                    }
                },
                cx,
            ),
            Err(error) => {
                self.bar.finish(false);
                self.report(command.failure_summary(), &error, cx);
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
        let finished = self.check_detail.log_mut().is_some_and(|log| {
            let running = self.model.check_running(log.job_id());
            let finished = log.running() && !running;
            log.set_running(running);
            finished
        });
        if finished {
            self.reload_searched_check_log(cx);
        }
        cx.notify();
    }

    fn reload_checks(&mut self, cx: &mut Context<Self>) {
        let Some(repository) = self.repository(copy::REVIEW_LOAD_FAILED, cx) else {
            return;
        };
        let loading = self.runtime.provider_review_status(repository, self.model.target().number);
        self.spawn_tracked(copy::JOB_LOADING_REVIEW_STATUS, loading, cx, |view, outcome, cx| {
            match outcome {
                Ok(status) => {
                    view.model.refresh_checks(&status);
                    view.refresh_check_detail(cx);
                    view.report_checks_failure(&split_status_diagnostics(&status).0, cx);
                }
                Err(error) => view.report(copy::REVIEW_LOAD_FAILED, &error, cx),
            }
        });
    }

    fn reload_searched_check_log(&mut self, cx: &mut Context<Self>) {
        let searched = self.check_detail.log().and_then(|log| log.searched().map(str::to_owned));
        self.reload_check_log(searched, cx);
    }

    fn reload_check_log(&mut self, searched: Option<String>, cx: &mut Context<Self>) {
        self.check_log_generation += 1;
        let generation = self.check_log_generation;
        let Some(repository) = self.repository(copy::REVIEW_LOAD_FAILED, cx) else {
            self.check_jump = CheckJump::AtTop;
            self.with_check_log(CheckLog::fail);
            return;
        };
        let Some(log) = self.check_detail.log_mut() else {
            return;
        };
        log.reload();
        let running = log.running();
        let fetching =
            self.runtime.provider_job_log(repository, log.job_id().to_owned(), searched.clone());
        let loading = async move {
            match fetching.await {
                Err(Error::ProviderJobLogUnavailable) if running => Ok(None),
                other => other.map(Some),
            }
        };
        self.spawn_tracked(copy::JOB_LOADING_CHECK_LOG, loading, cx, move |view, outcome, cx| {
            if view.check_log_generation != generation {
                return;
            }
            match (view.check_detail.log_mut(), outcome) {
                (Some(log), Ok(Some(job_log))) => {
                    log.apply(searched, job_log);
                    if view.check_jump == CheckJump::FirstError {
                        log.jump_to_first_error();
                        view.check_jump = CheckJump::AtTop;
                    }
                }
                (Some(log), Ok(None)) => log.pend(),
                (Some(log), Err(error)) => {
                    view.check_jump = CheckJump::AtTop;
                    log.fail();
                    view.report(copy::REVIEW_CHECK_LOG_FAILED, &error, cx);
                }
                (None, _) => {}
            }
            if view.check_detail.log().is_some_and(CheckLog::running) {
                view.schedule_check_log_tick(generation, cx);
            }
        });
        cx.notify();
    }

    fn schedule_check_log_tick(&mut self, generation: u64, cx: &mut Context<Self>) {
        let doublings = self.check_log_ticks.min(theme::CHECK_LOG_BACKOFF_MAX_DOUBLINGS);
        let delay = theme::CHECK_LOG_REFRESH_INTERVAL * 2u32.pow(doublings);
        self.check_log_ticks = self.check_log_ticks.saturating_add(1);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(delay).await;
            let Some(view) = this.upgrade() else {
                return;
            };
            view.update(cx, |view, cx| {
                let live = view.check_log_generation == generation
                    && view.check_detail.log().is_some_and(CheckLog::running);
                if live {
                    view.reload_searched_check_log(cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn with_check_log(&mut self, change: impl FnOnce(&mut CheckLog)) {
        if let Some(log) = self.check_detail.log_mut() {
            change(log);
        }
    }

    pub(super) fn toggle_check_log_wrap(&mut self) {
        let width = flow_width_px(&self.check_log_scroll);
        if let Some(log) = self.check_detail.log_mut() {
            let before = log.row_heights(width);
            log.toggle_wrap();
            let after = log.row_heights(width);
            keep_top(&self.check_log_scroll, &before, &after);
        }
    }

    pub(super) fn apply_check_log_reveal(&mut self, window: &mut Window) {
        let Some(log) = self.check_detail.log_mut() else {
            return;
        };
        let Some(position) = log.take_reveal() else {
            return;
        };
        let heights = log.row_heights(flow_width_px(&self.check_log_scroll));
        if self.check_log_scroll.bounds().size.height <= px(0.0) {
            window.request_animation_frame();
        }
        jump_to_row(&self.check_log_scroll, &heights, position);
    }

    pub(super) fn submit_check_log_find(&mut self, forward: bool, cx: &mut Context<Self>) {
        let pending = self.check_detail.log().is_some_and(CheckLog::query_pending);
        if !pending {
            self.with_check_log(|log| log.step(forward));
            return;
        }
        if let Some(reason) = self.check_detail.log().and_then(CheckLog::find_refusal) {
            return self.report(copy::REVIEW_CHECK_LOG_FAILED, &refused(reason), cx);
        }
        let query = self.check_detail.log().and_then(CheckLog::search_query);
        self.reload_check_log(query, cx);
    }
}
