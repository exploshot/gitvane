use gitvane_core::ai_help::AiHelpAskResponse;
use gitvane_core::split_suggestion::{
    PreparedSplitSuggestion, SplitSuggestion, gather_split_conventions,
};
use shared_errors::{AiHelpRefusal, Error, Result};
use tokio::sync::watch;

use super::*;
use crate::model::{AskPhase, AskRun, AskStep, decide_step};

impl RepositoryView {
    pub(super) fn start_split_suggestion(&mut self, cx: &mut Context<Self>) {
        if self.split.model.is_none()
            || self.split.creating
            || self.split.ask.phase() != AskPhase::Idle
        {
            return;
        }
        let Some(backend) = self.managed_backend() else {
            let error = Error::AiHelp { reason: AiHelpRefusal::Off };
            return push_failure(&self.messages, copy::SPLIT_SUGGEST_FAILED, &error, cx);
        };
        let run = self.split.ask.start();
        let runtime = self.runtime.clone();
        let path = self.split.path.clone();
        let identity_email = self.identity.as_ref().map(|identity| identity.email.clone());
        let collected_from = backend.repository_clone(path.clone());
        let bindings = backend.tracker_bindings(path.clone());
        let preparing = async move {
            let bindings = bindings.await?;
            let collected_from = collected_from.await?;
            let conventions = gather_split_conventions(
                path.clone(),
                identity_email,
                bindings,
                move |path, operation| runtime.read_operation(path, operation, Ok),
            )
            .await?;
            backend.split_suggestion_prepare(collected_from, path, conventions).await
        };
        self.spawn_tracked(
            copy::JOB_SUGGESTING_SPLIT.as_str(),
            preparing,
            cx,
            move |view, outcome, cx| view.split_suggestion_prepared(run, outcome, cx),
        );
    }

    fn split_suggestion_prepared(
        &mut self,
        run: AskRun,
        prepared: Result<PreparedSplitSuggestion>,
        cx: &mut Context<Self>,
    ) {
        let decided = prepared.and_then(|prepared| {
            if let Some(model) = &self.split.model {
                model.require_listing(&prepared.listing.fingerprint)?;
            }
            let details = prepared.request.details();
            let step = match self.split.ask.stale_or_declined(run, details.consent)? {
                Some(stale) => stale,
                None => self
                    .split
                    .ask
                    .apply_decision(decide_step(details.consent, details.size_must_be_shown)),
            };
            Ok((step, prepared))
        });
        match decided {
            Ok((AskStep::Send, prepared)) => self.send_split_suggestion(run, prepared, cx),
            Ok((AskStep::Confirm, prepared)) => self.split.prepared = Some(prepared),
            Ok((AskStep::Stale, _)) => {}
            Err(error) => self.fail_split_suggestion(run, &error, cx),
        }
        cx.notify();
    }

    pub(super) fn allow_split_suggestion(&mut self, cx: &mut Context<Self>) {
        let run = self.split.ask.current_run();
        if let Some(prepared) = self.split.prepared.take()
            && self.split.ask.begin_send(run)
        {
            self.send_split_suggestion(run, prepared, cx);
        }
    }

    fn send_split_suggestion(
        &mut self,
        run: AskRun,
        mut prepared: PreparedSplitSuggestion,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.managed_backend() else {
            return;
        };
        let (sender, receiver) = watch::channel(false);
        self.split.cancel = Some(sender);
        let question = prepared.request.consent_question();
        prepared.request = prepared.request.size_shown();
        let fingerprint = prepared.listing.fingerprint.clone();
        let sending = async move {
            if let Some(question) = question {
                backend.set_ai_help_consent(question, true).await?;
            }
            backend.split_suggestion_send(prepared, receiver).await
        };
        self.spawn_tracked(
            copy::JOB_SUGGESTING_SPLIT.as_str(),
            sending,
            cx,
            move |view, outcome, cx| view.finish_split_suggestion(run, &fingerprint, outcome, cx),
        );
    }

    fn finish_split_suggestion(
        &mut self,
        run: AskRun,
        fingerprint: &str,
        outcome: Result<(SplitSuggestion, AiHelpAskResponse)>,
        cx: &mut Context<Self>,
    ) {
        if !self.split.ask.at(run, AskPhase::Running) {
            return;
        }
        let applied = outcome.and_then(|(suggestion, response)| {
            if let Some(detail) = response.paid_use_unsaved {
                self.warn_paid_use_unsaved(detail, cx);
            }
            match &mut self.split.model {
                Some(model) => model.suggest(fingerprint, suggestion),
                None => Ok(()),
            }
        });
        match applied {
            Ok(()) => self.cancel_split_suggestion(),
            Err(error) => self.fail_split_suggestion(run, &error, cx),
        }
        cx.notify();
    }

    fn fail_split_suggestion(&mut self, run: AskRun, error: &Error, cx: &mut Context<Self>) {
        if self.split.ask.fail(run) {
            self.split.cancel = None;
            push_failure(&self.messages, copy::SPLIT_SUGGEST_FAILED, error, cx);
        }
    }

    pub(super) fn cancel_split_suggestion(&mut self) {
        if let Some(cancel) = self.split.cancel.take() {
            cancel.send_replace(true);
        }
        self.split.prepared = None;
        self.split.ask.cancel();
    }
}
