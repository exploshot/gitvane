use gitvane_core::ai_help::AiHelpAskResponse;
use gitvane_core::commit_suggestion::{
    CommitSuggestionMaterialRequest, gather_commit_suggestion_material,
};
use shared_errors::{AiHelpRefusal, Error, Result};
use shared_types::ai_help::{AiHelpConsentState, AiHelpService};
use shared_types::commit_suggestion::{CommitSuggestionHintKind, SuggestedCommitMessage};
use shared_types::endpoint::RepositoryEndpoint;
use tokio::sync::watch;
use workspace_runtime::reads::ReadOperation;

use super::*;
use crate::model::{
    CommitSuggestionAvailability, CommitSuggestionOutcome, CommitSuggestionPhase,
    CommitSuggestionScope, CommitSuggestionStep, ComposerSnapshot, commit_suggestion_availability,
};

#[derive(Debug, Clone, Copy)]
enum CommitSuggestionConsentAction {
    Allow,
    NotNow,
}

const STAGED_SIGNATURE_SEPARATOR: char = '\u{1}';

impl RepositoryView {
    pub(crate) fn load_ai_help_off(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.managed_backend() else {
            return;
        };
        let overview = backend.ai_help_overview();
        self.spawn_single_flight(
            LoadKind::AiHelpOff,
            copy::JOB_LOADING_AI_HELP,
            overview,
            cx,
            move |view, outcome, cx| match outcome {
                Ok(overview) => {
                    view.ai_help_off =
                        Some(matches!(overview.status.settings.service, AiHelpService::Off));
                    cx.notify();
                }
                Err(error) => push_failure(&view.messages, copy::AI_HELP_LOAD_FAILED, &error, cx),
            },
        );
    }

    fn commit_suggestion_branch(&self) -> Option<String> {
        match &self.state {
            RepositoryState::Ready(data) => {
                data.branches.iter().find(|branch| branch.is_head).map(|branch| branch.name.clone())
            }
            _ => None,
        }
    }

    pub(super) fn commit_suggestion_staged_signature(&self) -> String {
        let mut staged = self.shown().staged_paths();
        staged.sort();
        staged.join(&STAGED_SIGNATURE_SEPARATOR.to_string())
    }

    pub(super) fn commit_suggestion_scope(&self) -> CommitSuggestionScope {
        CommitSuggestionScope {
            repository: self.path.to_string_lossy().into_owned(),
            branch: self.commit_suggestion_branch(),
            amend: self.composer.amend(),
            staged_signature: self.commit_suggestion_staged_signature(),
        }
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
            available: matches!(availability, CommitSuggestionAvailability::Available),
            disabled_reason,
            show_settings_link: matches!(availability, CommitSuggestionAvailability::Off),
            phase: self.commit_suggestion.phase(),
            can_bring_back: self.commit_suggestion.can_bring_back(),
            has_applied: self.commit_suggestion.applied().is_some(),
            has_offer: self.commit_suggestion.pending_offer().is_some(),
        }
    }

    pub(super) fn start_commit_suggestion(
        &mut self,
        kind: CommitSuggestionHintKind,
        cx: &mut Context<Self>,
    ) {
        if self.commit_suggestion.running() {
            return;
        }
        let Some(backend) = self.managed_backend() else {
            push_failure(
                &self.messages,
                copy::COMMIT_SUGGESTION_FAILED,
                &Error::AiHelp { reason: AiHelpRefusal::Off },
                cx,
            );
            return;
        };
        let scope = self.commit_suggestion_scope();
        let typed = ComposerSnapshot {
            summary: self.composer.commit_summary().to_owned(),
            description: self.composer.description().to_owned(),
        };
        let hint = self.commit_suggestion.start(scope.clone(), kind, typed);
        let runtime = self.runtime.clone();
        let path = self.path.clone();
        let amend = self.composer.amend();
        let head_sha = self.shown().head_sha().map(str::to_owned);
        let identity_email = self.identity.as_ref().map(|identity| identity.email.clone());
        let branch = scope.branch.clone();
        let bindings_future = backend.tracker_bindings(path.clone());

        let (sender, receiver) = watch::channel(false);
        self.commit_suggestion_cancel = Some(sender);

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let prepared = async {
                let bindings = bindings_future.await?;
                let request = CommitSuggestionMaterialRequest {
                    amend,
                    head_sha,
                    identity_email,
                    branch,
                    bindings,
                    hint,
                };
                let material = gather_commit_suggestion_material(
                    path.clone(),
                    request,
                    move |read_path, operation: ReadOperation| {
                        runtime.read_operation(read_path, operation, Ok)
                    },
                )
                .await?;
                let repository = RepositoryEndpoint::Local { path: path.clone() };
                backend
                    .commit_suggestion_prepare(repository, material.instruction, material.material)
                    .await
            }
            .await;

            let prepared = match prepared {
                Ok(prepared) => prepared,
                Err(error) => {
                    if let Some(view) = this.upgrade() {
                        view.update(cx, |view, cx| {
                            view.commit_suggestion.cancel();
                            push_failure(
                                &view.messages,
                                copy::COMMIT_SUGGESTION_FAILED,
                                &error,
                                cx,
                            );
                            cx.notify();
                        });
                    }
                    return;
                }
            };
            let details = prepared.details();
            let consent = details.consent;
            let size_must_be_shown = details.size_must_be_shown;
            let Some(view) = this.upgrade() else {
                return;
            };
            let step = view.update(cx, |view, _| {
                view.commit_suggestion.decide(&scope, consent, size_must_be_shown)
            });
            match step {
                CommitSuggestionStep::Stale => {}
                CommitSuggestionStep::Refused(reason) => {
                    view.update(cx, |view, cx| {
                        push_failure(
                            &view.messages,
                            copy::COMMIT_SUGGESTION_FAILED,
                            &Error::AiHelp { reason },
                            cx,
                        );
                        cx.notify();
                    });
                }
                CommitSuggestionStep::Confirm => {
                    let question = if matches!(consent, AiHelpConsentState::NeedsConsent) {
                        let repository = RepositoryEndpoint::Local { path: path.clone() };
                        match backend.ai_help_consent_question(repository).await {
                            Ok(question) => Some(question),
                            Err(error) => {
                                view.update(cx, |view, cx| {
                                    view.commit_suggestion.cancel();
                                    push_failure(
                                        &view.messages,
                                        copy::COMMIT_SUGGESTION_FAILED,
                                        &error,
                                        cx,
                                    );
                                    cx.notify();
                                });
                                return;
                            }
                        }
                    } else {
                        None
                    };
                    view.update(cx, |view, cx| {
                        view.commit_suggestion_consent_question = question;
                        view.commit_suggestion_prepared = Some(prepared);
                        cx.notify();
                    });
                }
                CommitSuggestionStep::Send => {
                    let sent = backend.commit_suggestion_send(prepared, receiver).await;
                    view.update(cx, |view, cx| {
                        view.apply_commit_suggestion_result(&scope, sent, cx);
                    });
                }
            }
        })
        .detach();
    }

    fn commit_suggestion_consent_action(
        &mut self,
        action: CommitSuggestionConsentAction,
        cx: &mut Context<Self>,
    ) {
        match action {
            CommitSuggestionConsentAction::Allow => self.confirm_commit_suggestion(cx),
            CommitSuggestionConsentAction::NotNow => self.decline_commit_suggestion(cx),
        }
    }

    fn confirm_commit_suggestion(&mut self, cx: &mut Context<Self>) {
        let Some(prepared) = self.commit_suggestion_prepared.take() else {
            return;
        };
        let question = self.commit_suggestion_consent_question.take();
        let scope = self.commit_suggestion_scope();
        if !self.commit_suggestion.confirm_allow(&scope) {
            push_note(
                &self.messages,
                copy::COMMIT_SUGGESTION_FAILED,
                Some(copy::COMMIT_SUGGESTION_CHANGED.to_owned()),
                cx,
            );
            cx.notify();
            return;
        }
        let Some(backend) = self.managed_backend() else {
            return;
        };
        let (sender, receiver) = watch::channel(false);
        self.commit_suggestion_cancel = Some(sender);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome: Result<(SuggestedCommitMessage, AiHelpAskResponse)> = async {
                if let Some(question) = question {
                    backend.set_ai_help_consent(question, true).await?;
                }
                backend.commit_suggestion_send(prepared.size_shown(), receiver).await
            }
            .await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    view.apply_commit_suggestion_result(&scope, outcome, cx)
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn decline_commit_suggestion(&mut self, cx: &mut Context<Self>) {
        self.commit_suggestion_prepared = None;
        self.commit_suggestion_consent_question = None;
        self.commit_suggestion.decline();
        cx.notify();
    }

    pub(super) fn cancel_commit_suggestion(&mut self, cx: &mut Context<Self>) {
        if let Some(cancel) = self.commit_suggestion_cancel.take() {
            cancel.send_replace(true);
        }
        self.commit_suggestion_prepared = None;
        self.commit_suggestion_consent_question = None;
        self.commit_suggestion.cancel();
        cx.notify();
    }

    fn apply_commit_suggestion_result(
        &mut self,
        scope: &CommitSuggestionScope,
        result: Result<(SuggestedCommitMessage, AiHelpAskResponse)>,
        cx: &mut Context<Self>,
    ) {
        self.commit_suggestion_cancel = None;
        let outcome = self.commit_suggestion.complete(scope, result.map(|(message, _)| message));
        match outcome {
            CommitSuggestionOutcome::Stale => {}
            CommitSuggestionOutcome::Failed(line) => {
                push_note(&self.messages, copy::COMMIT_SUGGESTION_FAILED, Some(line), cx);
            }
            CommitSuggestionOutcome::Apply(message) => self.apply_suggested_message(&message),
            CommitSuggestionOutcome::Offered(_) => {}
        }
        cx.notify();
    }

    fn apply_suggested_message(&mut self, message: &SuggestedCommitMessage) {
        self.composer.focus(ComposerField::Summary);
        self.composer.set_active_text(message.title.clone());
        self.composer.focus(ComposerField::Description);
        if let Some(body) = message.body.clone() {
            self.composer.set_active_text(body);
        } else {
            self.composer.set_active_text(String::new());
        }
        self.composer.focus(ComposerField::Summary);
    }

    pub(super) fn accept_commit_suggestion_offer(&mut self, cx: &mut Context<Self>) {
        if let Some(message) = self.commit_suggestion.accept_offer() {
            self.apply_suggested_message(&message);
        }
        cx.notify();
    }

    pub(super) fn dismiss_commit_suggestion_offer(&mut self, cx: &mut Context<Self>) {
        self.commit_suggestion.dismiss_offer();
        cx.notify();
    }

    pub(super) fn bring_back_commit_suggestion_text(&mut self, cx: &mut Context<Self>) {
        if let Some(typed) = self.commit_suggestion.bring_back() {
            self.composer.focus(ComposerField::Summary);
            self.composer.set_active_text(typed.summary);
            self.composer.focus(ComposerField::Description);
            self.composer.set_active_text(typed.description);
            self.composer.focus(ComposerField::Summary);
        }
        cx.notify();
    }

    pub(super) fn note_commit_suggestion_typed(&mut self) {
        self.commit_suggestion.note_typed();
    }

    pub(super) fn open_ai_help_settings(&mut self, cx: &mut Context<Self>) {
        cx.emit(RepositoryEvent::OpenAiHelpSettings);
    }

    pub(super) fn commit_suggestion_consent_modal(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let prepared = self.commit_suggestion_prepared.as_ref()?;
        let size_only = self.commit_suggestion_consent_question.is_none();
        let on_action = Self::bind(&cx.entity(), Self::commit_suggestion_consent_action);
        Some(ai_help_consent_dialog(
            prepared.details(),
            size_only,
            &self.commit_suggestion_focus,
            &self.commit_suggestion_file_scroll,
            &on_action,
            CommitSuggestionConsentAction::Allow,
            CommitSuggestionConsentAction::NotNow,
        ))
    }
}
