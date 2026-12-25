use gitvane_core::ai_help::{AiHelpAskResponse, MaterialCandidate};
use gitvane_core::commit_suggestion::{
    AmendDiffPlan, amend_diff_plan, amend_old_message, author_style, build_instruction,
    linked_issue, material_from_commit_rules, material_from_diff,
};
use shared_errors::AiHelpRefusal;
use shared_types::ai_help::AiHelpService;
use shared_types::commit_suggestion::{CommitSuggestionHintKind, SuggestedCommitMessage};
use shared_types::endpoint::RepositoryEndpoint;
use tokio::sync::watch;
use workspace_runtime::message_insights::SAMPLE_LIMIT;

use super::*;
use crate::model::{
    CommitSuggestionAvailability, CommitSuggestionOutcome, CommitSuggestionStep, ComposerSnapshot,
    commit_suggestion_availability,
};

#[derive(Debug, Clone, Copy)]
enum CommitSuggestionConsentAction {
    Allow,
    NotNow,
}

impl RepositoryView {
    pub(super) fn load_ai_help_off(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.managed_backend() else {
            return;
        };
        let overview = backend.ai_help_overview();
        self.spawn_single_flight(
            LoadKind::AiHelpOff,
            copy::JOB_LOADING_AI_HELP,
            overview,
            cx,
            move |view, outcome, cx| {
                if let Ok(overview) = outcome {
                    view.ai_help_off =
                        Some(matches!(overview.status.settings.service, AiHelpService::Off));
                    cx.notify();
                }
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

    fn commit_suggestion_scope(&self) -> CommitSuggestionScope {
        CommitSuggestionScope {
            repository: self.path.to_string_lossy().into_owned(),
            branch: self.commit_suggestion_branch(),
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
            self.ai_help_off.unwrap_or(false),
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
        let branch = scope.branch.clone().unwrap_or_default();
        let repository = RepositoryEndpoint::Local { path: path.clone() };

        let rules_future = runtime.commit_message_rules(path.clone());
        let insights_future = runtime.message_insights(path.clone(), None);
        let bindings_future = backend.tracker_bindings(path.clone());
        let sample_request = PageRequest {
            generation: 0,
            cursor: None,
            limit: SAMPLE_LIMIT as u32,
            pinned_sha: None,
            seed_filter: None,
        };
        let sample_future = runtime.graph_page(path.clone(), sample_request, None);
        let amend_commit_future = amend.then(|| {
            let request = PageRequest {
                generation: 0,
                cursor: None,
                limit: 1,
                pinned_sha: None,
                seed_filter: Some(shared_types::GraphSeedFilter {
                    hidden_refs: Vec::new(),
                    solo_ref: Some(head_sha.clone().unwrap_or_default()),
                }),
            };
            runtime.graph_page(path.clone(), request, None)
        });
        let plain_diff_future =
            (!amend).then(|| runtime.working_diff(path.clone(), DiffTarget::IndexToHead));

        let (sender, receiver) = watch::channel(false);
        self.commit_suggestion_cancel = Some(sender);

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let prepared = async {
                let rules = rules_future.await?;
                let insights = insights_future.await?;
                let bindings = bindings_future.await?;
                let sample = sample_future.await?;
                let author_commits: Vec<_> = sample
                    .nodes
                    .into_iter()
                    .filter(|node| identity_email.as_deref() == Some(node.author.email.as_str()))
                    .collect();
                let style = author_style(&author_commits);
                let ticket = linked_issue(&branch, &bindings, &insights.ticket_keys);

                let (files, amend_old_message_text) = match amend_commit_future {
                    Some(amend_commit_future) => {
                        let page = amend_commit_future.await?;
                        let commit = page.nodes.into_iter().next();
                        let old_message = commit.as_ref().map(|commit| {
                            amend_old_message(&commit.summary, commit.body.as_deref())
                        });
                        let plan = amend_diff_plan(
                            head_sha.as_deref().unwrap_or_default(),
                            commit
                                .as_ref()
                                .and_then(|commit| commit.parents.first())
                                .map(String::as_str),
                        );
                        let files = match plan {
                            AmendDiffPlan::SingleParent { old_sha } => {
                                runtime
                                    .working_diff(path.clone(), DiffTarget::TreeToIndex { old_sha })
                                    .await?
                            }
                            AmendDiffPlan::NoParent { new_sha } => {
                                let old_files = runtime
                                    .working_diff(
                                        path.clone(),
                                        DiffTarget::EmptyTreeToTree { new_sha },
                                    )
                                    .await?;
                                let new_files = runtime
                                    .working_diff(path.clone(), DiffTarget::IndexToHead)
                                    .await?;
                                let mut files = old_files;
                                files.extend(new_files);
                                files
                            }
                        };
                        (files, old_message)
                    }
                    None => {
                        let future =
                            plain_diff_future.expect("a non-amend run always reads a plain diff");
                        (future.await?, None)
                    }
                };

                let mut material: Vec<MaterialCandidate> = material_from_diff(&files);
                let has_commit_rules = !rules.is_empty();
                material.extend(material_from_commit_rules(&rules));
                let instruction = build_instruction(
                    &insights,
                    &style,
                    ticket.as_deref(),
                    &hint,
                    amend_old_message_text.as_deref(),
                    has_commit_rules,
                );
                backend.commit_suggestion_prepare(repository, instruction, material).await
            }
            .await;

            let prepared = match prepared {
                Ok(prepared) => prepared,
                Err(error) => {
                    let _ = this.update(cx, |view, cx| {
                        view.commit_suggestion.cancel();
                        push_failure(&view.messages, copy::COMMIT_SUGGESTION_FAILED, &error, cx);
                        cx.notify();
                    });
                    return;
                }
            };
            let details = prepared.details();
            let consent = details.consent;
            let size_must_be_shown = details.size_must_be_shown;
            let Ok(step) = this.update(cx, |view, _| {
                view.commit_suggestion.decide(&scope, consent, size_must_be_shown)
            }) else {
                return;
            };
            match step {
                CommitSuggestionStep::Stale => {}
                CommitSuggestionStep::Refused(reason) => {
                    let _ = this.update(cx, |view, cx| {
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
                    let _ = this.update(cx, |view, cx| {
                        view.commit_suggestion_prepared = Some(prepared);
                        cx.notify();
                    });
                }
                CommitSuggestionStep::Send => {
                    let sent = backend.commit_suggestion_send(prepared, receiver).await;
                    let _ = this.update(cx, |view, cx| {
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
        if !self.commit_suggestion.confirm_allow() {
            return;
        }
        let Some(backend) = self.managed_backend() else {
            return;
        };
        let scope = self.commit_suggestion_scope();
        let (sender, receiver) = watch::channel(false);
        self.commit_suggestion_cancel = Some(sender);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let sent = backend.commit_suggestion_send(prepared.size_shown(), receiver).await;
            let _ = this.update(cx, |view, cx| {
                view.apply_commit_suggestion_result(&scope, sent, cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn decline_commit_suggestion(&mut self, cx: &mut Context<Self>) {
        self.commit_suggestion_prepared = None;
        self.commit_suggestion.decline();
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
        self.composer.set_active_text(message.body.clone().unwrap_or_default());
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
        let on_action = Self::bind(&cx.entity(), Self::commit_suggestion_consent_action);
        Some(ai_help_consent_dialog(
            prepared.details(),
            &self.commit_suggestion_focus,
            &on_action,
            CommitSuggestionConsentAction::Allow,
            CommitSuggestionConsentAction::NotNow,
        ))
    }
}
