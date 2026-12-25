use gitvane_core::ai_help::{AiHelpAskResponse, AiHelpPreparedRequest};
use gitvane_core::commit_suggestion::{
    CommitSuggestionBasis, CommitSuggestionMaterialRequest, commit_suggestion_basis,
    gather_commit_suggestion_material,
};
use shared_errors::{AiHelpRefusal, CommitSuggestionRefusal, Error, Result};
use shared_types::commit_suggestion::{CommitSuggestionHintKind, SuggestedCommitMessage};
use tokio::sync::watch;

use super::*;
use crate::model::{
    CommitSuggestionAvailability, CommitSuggestionFacts, CommitSuggestionOutcome,
    CommitSuggestionRun, CommitSuggestionStep, commit_suggestion_availability,
};

#[derive(Debug, Clone, Copy)]
enum CommitSuggestionConsentAction {
    Allow,
    NotNow,
}

impl RepositoryView {
    pub(crate) fn load_ai_help_off(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.managed_backend() else {
            return;
        };
        self.spawn_single_flight(
            LoadKind::AiHelpOff,
            copy::JOB_LOADING_AI_HELP,
            backend.ai_help_off(),
            cx,
            move |view, outcome, cx| match outcome {
                Ok(off) => {
                    view.ai_help_off = Some(off);
                    cx.notify();
                }
                Err(error) => push_failure(&view.messages, copy::AI_HELP_LOAD_FAILED, &error, cx),
            },
        );
    }

    fn commit_suggestion_operation_reason(&self) -> Option<&'static str> {
        match &self.state {
            RepositoryState::Ready(data) => data.operation().map(|operation| operation.job_label()),
            _ => None,
        }
    }

    pub(super) fn commit_suggestion_ui(&self) -> CommitSuggestionUi {
        let remote = matches!(self.state, RepositoryState::Remote);
        let operation = self.commit_suggestion_operation_reason();
        let nothing_staged = !self.composer.amend() && self.shown().staged_count() == 0;
        let availability = commit_suggestion_availability(
            remote,
            operation.is_some(),
            self.ai_help_off == Some(true),
            nothing_staged,
        );
        let disabled_reason: Option<SharedString> = match availability {
            CommitSuggestionAvailability::Available => None,
            CommitSuggestionAvailability::Off => Some(copy::COMMIT_SUGGESTION_OFF.into()),
            CommitSuggestionAvailability::Remote => {
                Some(AiHelpRefusal::RemoteRepository.to_string().into())
            }
            CommitSuggestionAvailability::OperationInProgress => {
                operation.map(|label| copy::commit_suggestion_operation_blocked(label).into())
            }
            CommitSuggestionAvailability::NothingStaged => {
                Some(copy::COMMIT_SUGGESTION_NOTHING_STAGED.into())
            }
        };
        CommitSuggestionUi {
            disabled_reason,
            show_settings_link: matches!(availability, CommitSuggestionAvailability::Off),
            phase: self.commit_suggestion.phase(),
            can_bring_back: self.commit_suggestion.can_bring_back(),
            has_applied: self.commit_suggestion.applied().is_some(),
            has_offer: self.commit_suggestion.pending_offer().is_some(),
            note: copy::commit_suggestion_note(self.commit_suggestion.facts())
                .map(|(summary, full)| (summary.into(), full.into())),
        }
    }

    fn commit_suggestion_basis(
        &self,
    ) -> impl Future<Output = Result<CommitSuggestionBasis>> + use<> {
        let runtime = self.runtime.clone();
        commit_suggestion_basis(self.shown_path(), self.composer.amend(), move |path, operation| {
            runtime.read_operation(path, operation, Ok)
        })
    }

    fn shown_commit_suggestion_basis(
        &self,
        basis: Result<CommitSuggestionBasis>,
    ) -> Result<CommitSuggestionBasis> {
        let basis = basis?;
        if basis.amend != self.composer.amend() || basis.repository != self.shown_path() {
            return Err(Error::CommitSuggestion {
                reason: CommitSuggestionRefusal::StagedChangeMoved,
            });
        }
        Ok(basis)
    }

    pub(super) fn start_commit_suggestion(
        &mut self,
        kind: CommitSuggestionHintKind,
        cx: &mut Context<Self>,
    ) {
        if self.commit_suggestion.running() {
            return;
        }
        let refuse = |reason, cx: &mut Context<Self>| {
            let error = Error::AiHelp { reason };
            push_failure(&self.messages, copy::COMMIT_SUGGESTION_FAILED, &error, cx);
        };
        if matches!(self.state, RepositoryState::Remote) {
            return refuse(AiHelpRefusal::RemoteRepository, cx);
        }
        let Some(backend) = self.managed_backend() else {
            return refuse(AiHelpRefusal::Off, cx);
        };
        let (run, hint) = self.commit_suggestion.start(kind, self.composer.snapshot());
        let runtime = self.runtime.clone();
        let path = self.shown_path();
        let amend = self.composer.amend();
        let identity_email = self.identity.as_ref().map(|identity| identity.email.clone());
        let collected_from = backend.repository_clone(path.clone());
        let bindings = backend.tracker_bindings(path.clone());
        let (sender, receiver) = watch::channel(false);
        self.commit_suggestion_cancel = Some(sender);

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let prepared = async {
                let bindings = bindings.await?;
                let collected_from = collected_from.await?;
                let request =
                    CommitSuggestionMaterialRequest { amend, identity_email, bindings, hint };
                let material =
                    gather_commit_suggestion_material(path, request, move |path, operation| {
                        runtime.read_operation(path, operation, Ok)
                    })
                    .await?;
                let basis = material.basis.clone();
                Ok((basis, backend.commit_suggestion_prepare(collected_from, material).await?))
            }
            .await;
            let Some(view) = this.upgrade() else {
                return;
            };
            let released = view
                .update(cx, |view, cx| view.apply_prepared_commit_suggestion(run, prepared, cx));
            if let Some(prepared) = released {
                let facts = CommitSuggestionFacts::from(prepared.details());
                let sent = backend.commit_suggestion_send(prepared, receiver).await;
                Self::finish_commit_suggestion(&this, run, facts, sent, cx).await;
            }
        })
        .detach();
        cx.notify();
    }

    fn apply_prepared_commit_suggestion(
        &mut self,
        run: CommitSuggestionRun,
        prepared: Result<(CommitSuggestionBasis, AiHelpPreparedRequest)>,
        cx: &mut Context<Self>,
    ) -> Option<AiHelpPreparedRequest> {
        let decided = prepared.and_then(|(basis, prepared)| {
            let details = prepared.details();
            let basis = self.shown_commit_suggestion_basis(Ok(basis));
            let step = self.commit_suggestion.decide(
                run,
                basis,
                details.consent,
                details.size_must_be_shown,
            )?;
            Ok((step, prepared))
        });
        cx.notify();
        match decided {
            Ok((CommitSuggestionStep::Send, prepared)) => return Some(prepared),
            Ok((CommitSuggestionStep::Confirm, prepared)) => {
                self.commit_suggestion_prepared = Some(prepared);
            }
            Ok((CommitSuggestionStep::Stale, _)) => {}
            Err(error) => self.fail_commit_suggestion(run, &error, cx),
        }
        None
    }

    fn fail_commit_suggestion(
        &mut self,
        run: CommitSuggestionRun,
        error: &Error,
        cx: &mut Context<Self>,
    ) {
        if self.commit_suggestion.fail(run) {
            self.commit_suggestion_cancel = None;
            push_failure(&self.messages, copy::COMMIT_SUGGESTION_FAILED, error, cx);
        }
    }

    fn commit_suggestion_consent_action(
        &mut self,
        action: CommitSuggestionConsentAction,
        cx: &mut Context<Self>,
    ) {
        match action {
            CommitSuggestionConsentAction::Allow => self.confirm_commit_suggestion(cx),
            CommitSuggestionConsentAction::NotNow => self.cancel_commit_suggestion(cx),
        }
    }

    fn confirm_commit_suggestion(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.managed_backend() else {
            return;
        };
        let Some(prepared) = self.commit_suggestion_prepared.take() else {
            return;
        };
        let run = self.commit_suggestion.current_run();
        let now = self.commit_suggestion_basis();
        let (sender, receiver) = watch::channel(false);
        self.commit_suggestion_cancel = Some(sender);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let now = now.await;
            let Some(view) = this.upgrade() else {
                return;
            };
            let allowed = view.update(cx, |view, cx| {
                let now = view.shown_commit_suggestion_basis(now);
                let step = view.commit_suggestion.allow(run, now);
                if let Err(error) = &step {
                    view.fail_commit_suggestion(run, error, cx);
                }
                cx.notify();
                matches!(step, Ok(CommitSuggestionStep::Send))
            });
            if !allowed {
                return;
            }
            let facts = CommitSuggestionFacts::from(prepared.details());
            let sent = async {
                if let Some(question) = prepared.consent_question() {
                    backend.set_ai_help_consent(question, true).await?;
                }
                backend.commit_suggestion_send(prepared.size_shown(), receiver).await
            }
            .await;
            Self::finish_commit_suggestion(&this, run, facts, sent, cx).await;
        })
        .detach();
        cx.notify();
    }

    pub(super) fn cancel_commit_suggestion(&mut self, cx: &mut Context<Self>) {
        if let Some(cancel) = self.commit_suggestion_cancel.take() {
            cancel.send_replace(true);
        }
        self.commit_suggestion_prepared = None;
        self.commit_suggestion.cancel();
        cx.notify();
    }

    async fn finish_commit_suggestion(
        this: &WeakEntity<Self>,
        run: CommitSuggestionRun,
        facts: CommitSuggestionFacts,
        sent: Result<(SuggestedCommitMessage, AiHelpAskResponse)>,
        cx: &mut AsyncApp,
    ) {
        let Some(view) = this.upgrade() else {
            return;
        };
        let now = view.update(cx, |view, _| view.commit_suggestion_basis()).await;
        view.update(cx, |view, cx| {
            let now = view.shown_commit_suggestion_basis(now);
            let form = view.composer.snapshot();
            let outcome = sent.and_then(|(message, response)| {
                if let Some(detail) = response.paid_use_unsaved {
                    let summary = copy::COMMIT_SUGGESTION_PAID_USE_UNSAVED;
                    view.messages.update(cx, |messages, cx| {
                        messages.push_severity(
                            MessageSeverity::Warning,
                            summary,
                            Some(detail),
                            None,
                            cx,
                        )
                    });
                }
                let facts = CommitSuggestionFacts { cut_off: response.cut_off, ..facts };
                view.commit_suggestion.complete(run, now, form, (message, facts))
            });
            match outcome {
                Ok(CommitSuggestionOutcome::Stale) => {}
                Ok(CommitSuggestionOutcome::Offered) => view.commit_suggestion_cancel = None,
                Ok(CommitSuggestionOutcome::Apply(text)) => {
                    view.commit_suggestion_cancel = None;
                    view.composer.fill(text);
                }
                Err(error) => view.fail_commit_suggestion(run, &error, cx),
            }
            cx.notify();
        });
    }

    pub(super) fn accept_commit_suggestion_offer(&mut self, cx: &mut Context<Self>) {
        let run = self.commit_suggestion.current_run();
        let now = self.commit_suggestion_basis();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let now = now.await;
            let Some(view) = this.upgrade() else {
                return;
            };
            view.update(cx, |view, cx| {
                let now = view.shown_commit_suggestion_basis(now);
                let form = view.composer.snapshot();
                match view.commit_suggestion.accept_offer(run, now, form) {
                    Ok(CommitSuggestionOutcome::Apply(text)) => view.composer.fill(text),
                    Ok(CommitSuggestionOutcome::Stale | CommitSuggestionOutcome::Offered) => {}
                    Err(error) => {
                        push_failure(&view.messages, copy::COMMIT_SUGGESTION_FAILED, &error, cx)
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn dismiss_commit_suggestion_offer(&mut self, cx: &mut Context<Self>) {
        self.commit_suggestion.dismiss_offer();
        cx.notify();
    }

    pub(super) fn bring_back_commit_suggestion_text(&mut self, cx: &mut Context<Self>) {
        if let Some(typed) = self.commit_suggestion.bring_back(self.composer.snapshot()) {
            self.composer.fill(typed);
        }
        cx.notify();
    }

    pub(super) fn open_ai_help_settings(&mut self, cx: &mut Context<Self>) {
        cx.emit(RepositoryEvent::OpenAiHelpSettings);
    }

    pub(super) fn commit_suggestion_consent_modal(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let prepared = self.commit_suggestion_prepared.as_ref()?;
        let on_action = Self::bind(&cx.entity(), Self::commit_suggestion_consent_action);
        Some(ai_help_consent_dialog(
            prepared.details(),
            &self.commit_suggestion_focus,
            &self.commit_suggestion_file_scroll,
            &on_action,
            CommitSuggestionConsentAction::Allow,
            CommitSuggestionConsentAction::NotNow,
        ))
    }
}
