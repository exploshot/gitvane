use gpui::{AsyncApp, Context, KeyDownEvent, WeakEntity};
use shared_errors::{Error, Result};
use shared_types::multiplan::MultiplanAnalysis;

use super::PullRequestPanel;
use crate::copy;
use crate::jobs::track;
use crate::model::{
    GraphKey, MultiplanLoad, MultiplanSection, QuestionAction, ensure_build_started,
};

impl PullRequestPanel {
    pub(super) fn open_multiplan(&mut self, cx: &mut Context<Self>) {
        self.multiplan.selected = true;
        self.saved.set_applied(None);
        self.multiplan.load = MultiplanLoad::Loading;
        self.multiplan_generation += 1;
        let generation = self.multiplan_generation;
        let loading = self.runtime.multiplans();
        self.spawn_multiplan(
            copy::JOB_LOADING_MULTIPLANS,
            copy::MULTIPLAN_LIST_FAILED,
            generation,
            loading,
            cx,
            |panel, list, cx| {
                panel.multiplan.set_list(list);
                if let Some(id) = panel.multiplan.current().map(str::to_owned) {
                    panel.select_multiplan(&id, cx);
                }
            },
        );
        cx.notify();
    }

    pub(super) fn select_multiplan(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Err(error) = self.multiplan.select(id) {
            self.report_multiplan(copy::MULTIPLAN_LOAD_FAILED, &error, cx);
            return;
        }
        self.multiplan_generation += 1;
        let generation = self.multiplan_generation;
        let loading = self.runtime.multiplan_analysis(id.to_owned());
        self.spawn_multiplan(
            copy::JOB_LOADING_MULTIPLAN,
            copy::MULTIPLAN_LOAD_FAILED,
            generation,
            loading,
            cx,
            |panel, analysis, cx| {
                if let Err(error) = panel.multiplan.set_analysis(&analysis) {
                    panel.report_multiplan(copy::MULTIPLAN_LOAD_FAILED, &error, cx);
                }
            },
        );
        let nearby = self.runtime.multiplan_nearby(id.to_owned());
        self.spawn_multiplan(
            copy::JOB_LOADING_MULTIPLAN_NEARBY,
            copy::MULTIPLAN_NEARBY_FAILED,
            generation,
            nearby,
            cx,
            |panel, nearby, _| panel.multiplan.set_nearby(nearby),
        );
        cx.notify();
    }

    pub(super) fn add_multiplan_pr(&mut self, pr_id: &str, cx: &mut Context<Self>) {
        match self.multiplan.add_request(pr_id) {
            Ok((id, identity, revision)) => {
                let work = self.runtime.add_multiplan_provider(id, identity, revision);
                self.run_multiplan_action(
                    copy::JOB_ADDING_MULTIPLAN_PR,
                    copy::MULTIPLAN_ADD_FAILED,
                    work,
                    cx,
                );
            }
            Err(error) => self.report_multiplan(copy::MULTIPLAN_ADD_FAILED, &error, cx),
        }
    }

    pub(super) fn change_multiplan_window(&mut self, cx: &mut Context<Self>) {
        match self.multiplan.window_request() {
            Ok((id, window, revision)) => {
                let work = self.runtime.set_multiplan_window(id, window, revision);
                self.run_multiplan_action(
                    copy::JOB_CHANGING_MULTIPLAN_WINDOW,
                    copy::MULTIPLAN_WINDOW_FAILED,
                    work,
                    cx,
                );
            }
            Err(error) => self.report_multiplan(copy::MULTIPLAN_WINDOW_FAILED, &error, cx),
        }
    }

    pub(super) fn type_multiplan_window_start(&mut self, start: String, cx: &mut Context<Self>) {
        self.multiplan.set_window_start(start);
        cx.notify();
    }

    pub(super) fn toggle_multiplan_nearby(&mut self, cx: &mut Context<Self>) {
        self.multiplan.toggle_nearby();
        cx.notify();
    }

    pub(super) fn create_multiplan(&mut self, cx: &mut Context<Self>) {
        let title = self.multiplan.title().trim().to_owned();
        if title.is_empty() {
            return;
        }
        let creating = self.runtime.create_multiplan(title);
        let generation = self.multiplan_generation;
        self.spawn_multiplan(
            copy::JOB_CREATING_MULTIPLAN,
            copy::MULTIPLAN_CREATE_FAILED,
            generation,
            creating,
            cx,
            |panel, created, cx| {
                let multiplan = created.snapshot.multiplan;
                let id = multiplan.id.clone();
                panel.multiplan.add_created(multiplan);
                panel.select_multiplan(&id, cx);
            },
        );
    }

    pub(super) fn type_multiplan_title(&mut self, title: String, cx: &mut Context<Self>) {
        self.multiplan.set_title(title);
        cx.notify();
    }

    pub(super) fn pick_multiplan_pr(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Err(error) = self.multiplan.select_approval_pr(id) {
            self.report_multiplan(copy::MULTIPLAN_LOAD_FAILED, &error, cx);
        }
        cx.notify();
    }

    pub(super) fn multiplan_graph_key(
        &mut self,
        event: &KeyDownEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.multiplan.selected || self.multiplan.section != MultiplanSection::Dependencies {
            return false;
        }
        let Some(key) = GraphKey::of(&event.keystroke) else {
            return false;
        };
        match key {
            GraphKey::Move(movement) => self.multiplan.move_graph_focus(movement),
            GraphKey::Open => {
                if let Some(id) = self.multiplan.graph_focus().map(str::to_owned) {
                    self.pick_multiplan_pr(&id, cx);
                }
            }
        }
        cx.notify();
        true
    }

    pub(super) fn close_multiplan_pr(&mut self, cx: &mut Context<Self>) {
        if let Err(error) = self.multiplan.close_approval_pr() {
            self.report_multiplan(copy::MULTIPLAN_LOAD_FAILED, &error, cx);
        }
        cx.notify();
    }

    pub(super) fn toggle_multiplan_confirm(&mut self, cx: &mut Context<Self>) {
        if let Err(error) = self.multiplan.toggle_confirmed() {
            self.report_multiplan(copy::MULTIPLAN_LOAD_FAILED, &error, cx);
        }
        cx.notify();
    }

    pub(super) fn approve_multiplan_pr(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.multiplan.approval().and_then(|view| view.target.clone()) else {
            return;
        };
        let runtime = self.runtime.clone();
        let approving = runtime.approve_multiplan(
            target.multiplan_id.clone(),
            target.pr_key,
            target.revision,
            target.content_hash,
        );
        let reloading = runtime.multiplan_analysis(target.multiplan_id);
        self.run_multiplan_action(
            copy::JOB_APPROVING_MULTIPLAN,
            copy::MULTIPLAN_APPROVE_FAILED,
            async move {
                approving.await?;
                reloading.await
            },
            cx,
        );
    }

    pub(super) fn start_multiplan_pr_build(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.multiplan.approval().and_then(|view| view.target.clone()) else {
            return;
        };
        let runtime = self.runtime.clone();
        let starting = runtime.start_multiplan_build(
            target.multiplan_id.clone(),
            target.pr_key,
            target.repository_id,
            target.target_branch,
        );
        let reloading = runtime.multiplan_analysis(target.multiplan_id);
        self.run_multiplan_action(
            copy::JOB_STARTING_MULTIPLAN_BUILD,
            copy::MULTIPLAN_START_FAILED,
            async move {
                ensure_build_started(&starting.await?)?;
                reloading.await
            },
            cx,
        );
    }

    pub(super) fn refresh_multiplan_builds(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.multiplan.current().map(str::to_owned) else {
            return;
        };
        let queued = self.runtime.queued_multiplan_builds(id.clone());
        let reloading = self.runtime.multiplan_analysis(id);
        self.run_multiplan_action(
            copy::JOB_REFRESHING_MULTIPLAN_BUILDS,
            copy::MULTIPLAN_REFRESH_FAILED,
            async move {
                queued.await?;
                reloading.await
            },
            cx,
        );
    }

    pub(super) fn multiplan_question_action(
        &mut self,
        action: QuestionAction,
        cx: &mut Context<Self>,
    ) {
        let (label, failure) = match &action {
            QuestionAction::Choose { question, option } => {
                self.multiplan.choose_option(question, option);
                cx.notify();
                return;
            }
            QuestionAction::Answer(_) => {
                (copy::JOB_ANSWERING_MULTIPLAN, copy::MULTIPLAN_ANSWER_FAILED)
            }
            QuestionAction::Reopen(_) => {
                (copy::JOB_REOPENING_MULTIPLAN, copy::MULTIPLAN_REOPEN_FAILED)
            }
            QuestionAction::Accept(_) | QuestionAction::Dismiss(_) => {
                (copy::JOB_RESOLVING_MULTIPLAN, copy::MULTIPLAN_SUGGESTION_FAILED)
            }
        };
        match self.multiplan.question_request(&action) {
            Ok((transition, command)) => {
                let work = self.runtime.question_command(transition, command);
                self.run_multiplan_action(label, failure, work, cx);
            }
            Err(error) => self.report_multiplan(failure, &error, cx),
        }
    }

    pub(super) fn mark_multiplan_read(&mut self, cx: &mut Context<Self>) {
        match self.multiplan.read_target() {
            Ok((id, pr_id, revision, content_hash)) => {
                let work = self.runtime.mark_multiplan_read(id, pr_id, revision, content_hash);
                self.run_multiplan_action(
                    copy::JOB_MARKING_MULTIPLAN_READ,
                    copy::MULTIPLAN_READ_FAILED,
                    work,
                    cx,
                );
            }
            Err(error) => self.report_multiplan(copy::MULTIPLAN_READ_FAILED, &error, cx),
        }
    }

    pub(super) fn type_multiplan_note(&mut self, note: String, cx: &mut Context<Self>) {
        self.multiplan.set_note(note);
        cx.notify();
    }

    fn run_multiplan_action(
        &mut self,
        label: &'static str,
        failure: &'static str,
        work: impl Future<Output = Result<MultiplanAnalysis>> + 'static,
        cx: &mut Context<Self>,
    ) {
        if let Err(error) = self.multiplan.set_busy(true) {
            self.report_multiplan(failure, &error, cx);
            return;
        }
        let generation = self.multiplan_generation;
        let jobs = self.jobs.clone();
        let messages = self.messages.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, label, work, cx).await;
            if let Some(panel) = this.upgrade() {
                panel.update(cx, |panel, cx| {
                    if panel.multiplan_generation == generation {
                        let applied = outcome.and_then(|analysis| {
                            panel.multiplan.set_busy(false)?;
                            panel.multiplan.set_analysis(&analysis)
                        });
                        if let Err(error) = applied {
                            panel.report_multiplan(failure, &error, cx);
                            if let Err(error) = panel.multiplan.set_busy(false) {
                                panel.report_multiplan(failure, &error, cx);
                            }
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn report_multiplan(&self, summary: &'static str, error: &Error, cx: &mut Context<Self>) {
        self.messages
            .update(cx, |messages, cx| messages.push(summary, Some(error.to_string()), cx));
    }

    fn spawn_multiplan<T: 'static>(
        &self,
        label: &'static str,
        failure: &'static str,
        generation: u64,
        work: impl Future<Output = Result<T>> + 'static,
        cx: &mut Context<Self>,
        apply: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) {
        let jobs = self.jobs.clone();
        let messages = self.messages.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, label, work, cx).await;
            if let Some(panel) = this.upgrade() {
                panel.update(cx, |panel, cx| {
                    if panel.multiplan_generation == generation {
                        match outcome {
                            Ok(value) => apply(panel, value, cx),
                            Err(error) => {
                                if panel.multiplan.load == MultiplanLoad::Loading {
                                    panel.multiplan.load = MultiplanLoad::Failed;
                                }
                                panel.report_multiplan(failure, &error, cx);
                            }
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }
}
