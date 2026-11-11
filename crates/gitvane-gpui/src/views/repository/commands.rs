use std::cell::RefCell;
use std::rc::Rc;

use gpui::{App, AsyncApp, Context, Div, WeakEntity};
use shared_errors::{Error, Result};
use shared_types::{RemoteEntry, RepositoryCommandOptions};
use workspace_runtime::transport::TransportResult;

use super::{RepositoryState, RepositoryView};
use crate::copy;
use crate::jobs::track;
use crate::messages::MessageSeverity;
use crate::model::{CommandAction, CommandPlan, CommandRefusal, settle_command_failure};
use crate::organisms::{CommandHandler, command_options_panel, command_toolbar};

impl RepositoryView {
    pub(super) fn load_command_options(&mut self, cx: &mut Context<Self>) {
        let loading = self.runtime.command_options(self.path.clone());
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome =
                track(&jobs, &messages, copy::JOB_LOADING_COMMAND_OPTIONS, loading, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| match outcome {
                    Ok(options) => {
                        view.commands.set_options(options);
                        cx.notify();
                    }
                    Err(error) => {
                        view.report_command_error(copy::COMMAND_OPTIONS_LOAD_FAILED, &error, cx)
                    }
                });
            }
        })
        .detach();
    }

    fn command_context(&self) -> Option<(Vec<RemoteEntry>, Option<String>)> {
        match &self.state {
            RepositoryState::Ready(data) => {
                Some((data.remotes.clone(), data.current_branch().map(str::to_owned)))
            }
            _ => None,
        }
    }

    pub(super) fn command_action(&mut self, action: CommandAction, cx: &mut Context<Self>) {
        let Some((remotes, branch)) = self.command_context() else {
            return;
        };
        match action {
            CommandAction::Run(kind) => {
                match self.commands.run(kind, &remotes, branch.as_deref()) {
                    Ok(plan) => self.spawn_command(plan, None, cx),
                    Err(refusal) => self.refuse_command(refusal, cx),
                }
            }
            CommandAction::Options(kind) => {
                if self.commands.open().is_none() {
                    self.close_panels();
                }
                if let Err(refusal) = self.commands.toggle(kind) {
                    self.refuse_command(refusal, cx);
                }
            }
            CommandAction::CycleRemote => self.commands.cycle_remote(&remotes),
            CommandAction::TogglePrune => self.commands.toggle_prune(),
            CommandAction::ToggleTags => self.commands.toggle_tags(),
            CommandAction::CyclePolicy => self.commands.cycle_policy(),
            CommandAction::Close => self.commands.close(),
            CommandAction::Submit => match self.commands.submit(&remotes, branch.as_deref()) {
                Some(Ok((options, plan))) => self.spawn_command(plan, Some(options), cx),
                Some(Err(refusal)) => self.refuse_command(refusal, cx),
                None => {}
            },
        }
        cx.notify();
    }

    fn refuse_command(&mut self, refusal: CommandRefusal, cx: &mut Context<Self>) {
        self.messages.update(cx, |messages, cx| {
            messages.push_severity(MessageSeverity::Warning, refusal.line(), None, None, cx)
        });
    }

    fn report_command_error(
        &mut self,
        summary: &'static str,
        error: &Error,
        cx: &mut Context<Self>,
    ) {
        if let Some(reason) = settle_command_failure(&mut self.commands, error) {
            self.state = RepositoryState::Unavailable(reason);
        }
        self.messages
            .update(cx, |messages, cx| messages.push(summary, Some(error.to_string()), cx));
        cx.notify();
    }

    fn spawn_command(
        &mut self,
        plan: CommandPlan,
        save: Option<RepositoryCommandOptions>,
        cx: &mut Context<Self>,
    ) {
        let kind = plan.kind;
        let saving =
            save.map(|options| self.runtime.set_command_options(self.path.clone(), options));
        let runtime = self.runtime.clone();
        let path = self.path.clone();
        let operation = plan.operation.clone();
        let warning = Rc::new(RefCell::new(None));
        let sink = Rc::clone(&warning);
        let work = async move {
            let settlement = runtime.transport(path, operation).await?;
            *sink.borrow_mut() = settlement.warning;
            settlement.result
        };
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let saved = match saving {
                Some(saving) => {
                    track(&jobs, &messages, copy::JOB_SAVING_COMMAND_OPTIONS, saving, cx)
                        .await
                        .map(|_| ())
                }
                None => Ok(()),
            };
            if let Err(error) = saved {
                if let Some(view) = this.upgrade() {
                    view.update(cx, |view, cx| {
                        view.commands.finish();
                        view.report_command_error(copy::COMMAND_OPTIONS_SAVE_FAILED, &error, cx)
                    });
                }
                return;
            }
            let outcome = track(&jobs, &messages, kind.job(), work, cx).await;
            let credential_warning = warning.take();
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    view.finish_command(&plan, outcome, credential_warning, cx)
                });
            }
        })
        .detach();
    }

    fn finish_command(
        &mut self,
        plan: &CommandPlan,
        outcome: Result<TransportResult>,
        credential_warning: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.commands.finish();
        if let Some(detail) = credential_warning {
            self.messages.update(cx, |messages, cx| {
                messages.push_severity(
                    MessageSeverity::Warning,
                    copy::CREDENTIAL_WARNING,
                    Some(detail),
                    None,
                    cx,
                )
            });
        }
        match outcome.and_then(|result| plan.report(result)) {
            Ok(report) => {
                let detail = (!report.warnings.is_empty()).then(|| report.warnings.join("\n"));
                self.messages.update(cx, |messages, cx| {
                    messages.push_severity(report.tone, report.summary, detail, None, cx)
                });
                self.reload(cx);
            }
            Err(error) => self.report_command_error(plan.kind.failure(&error), &error, cx),
        }
        cx.notify();
    }

    pub(super) fn command_toolbar(&self, cx: &mut Context<Self>) -> Div {
        let enabled = matches!(self.state, RepositoryState::Ready(_));
        command_toolbar(enabled, &self.command_handler(cx))
    }

    pub(super) fn command_panel(&self, cx: &mut Context<Self>) -> Option<Div> {
        let kind = self.commands.open()?;
        let RepositoryState::Ready(data) = &self.state else {
            return None;
        };
        Some(command_options_panel(
            kind,
            self.commands.draft(),
            &data.remotes,
            &self.command_handler(cx),
        ))
    }

    fn command_handler(&self, cx: &mut Context<Self>) -> CommandHandler {
        let entity = cx.entity();
        Rc::new(move |action: CommandAction, cx: &mut App| {
            entity.update(cx, |view, cx| view.command_action(action, cx))
        })
    }
}
