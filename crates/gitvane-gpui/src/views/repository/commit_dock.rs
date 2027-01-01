use gpui::KeyDownEvent;

use super::*;
use crate::atoms::focus_ring;
use crate::element_ids::{COMPOSER_RESIZE_ID, COMPOSER_STASH_MESSAGE_ID, KEY_DOWN, KEY_UP};
use crate::model::{AmendState, ComposerRefusal, DockTab, OperationKind, stash_plan};
use crate::organisms::{CommitDock, DockAction, DockFields, commit_dock};
use crate::views::bind;

impl RepositoryView {
    pub(super) fn open_commit_section(&mut self, cx: &mut Context<Self>) {
        self.composer.show_tab(DockTab::Commit);
        self.composer_focus = Some(ComposerField::Summary);
        if self.commit_dock.is_collapsed() {
            self.fold_commit_section(cx);
        }
        cx.notify();
    }

    pub(super) fn commit_shortcut(&mut self, cx: &mut Context<Self>) {
        if self.commit_dock.is_collapsed() || self.composer.tab() != DockTab::Commit {
            self.open_commit_section(cx);
        } else {
            self.submit_commit(cx);
        }
    }

    fn fold_commit_section(&mut self, cx: &mut Context<Self>) {
        self.commit_dock.toggle();
        self.diff_pane_touched = true;
        self.persist_pane_layout(cx);
        cx.notify();
    }

    pub(crate) fn chosen_author(&self) -> Option<CommitIdentity> {
        self.composer.author_editing().then(|| CommitIdentity {
            name: self.composer.author_name().to_owned(),
            email: self.composer.author_email().to_owned(),
        })
    }

    pub(crate) fn configured_author(&self) -> Option<CommitIdentity> {
        self.identity.clone()
    }

    pub(crate) fn use_commit_author(&mut self, identity: CommitIdentity, cx: &mut Context<Self>) {
        self.composer.use_author(identity);
        cx.notify();
    }

    fn save_composer_stash(&mut self, cx: &mut Context<Self>) {
        let plan = stash_plan(self.composer.stash_message(), self.composer.stash_untracked());
        let mutation = WorkingMutation {
            job: plan.job,
            failure: plan.failure,
            operations: vec![plan.operation],
            follow: None,
        };
        self.run_mutation(mutation, None, cx);
    }

    fn dock_action(&mut self, action: DockAction, cx: &mut Context<Self>) {
        let head = self.shown().head_sha().map(str::to_owned);
        match action {
            DockAction::Tab(tab) => self.composer.show_tab(tab),
            DockAction::Fold => self.fold_commit_section(cx),
            DockAction::Unfold => self.open_commit_section(cx),
            DockAction::Amend => {
                self.composer.toggle_amend(head.as_deref());
                self.refresh_amend_notices(cx);
            }
            DockAction::Retarget => {
                self.composer.retarget_amend(head.as_deref());
                self.refresh_amend_notices(cx);
            }
            DockAction::ApplyPrefix => {
                if let Some(prefix) = &self.commit_prefix {
                    self.composer.apply_prefix(prefix);
                    self.composer_focus = Some(ComposerField::Summary);
                }
            }
            DockAction::Split => self.open_split(cx),
            DockAction::Suggest(kind) => {
                self.dismiss_row_menu(cx);
                self.start_commit_suggestion(kind, cx)
            }
            DockAction::CancelSuggestion => self.cancel_commit_suggestion(cx),
            DockAction::BringBack => {
                self.dismiss_row_menu(cx);
                self.bring_back_commit_suggestion_text(cx)
            }
            DockAction::UseOffer => {
                self.dismiss_row_menu(cx);
                self.accept_commit_suggestion_offer(cx)
            }
            DockAction::DismissOffer => {
                self.dismiss_row_menu(cx);
                self.dismiss_commit_suggestion_offer(cx)
            }
            DockAction::SuggestionSettings => self.open_ai_help_settings(cx),
            DockAction::Menu(menu) => self.toggle_row_menu(menu, cx),
            DockAction::CloseMenu => self.dismiss_row_menu(cx),
            DockAction::PushAfter => self.composer.toggle_push_after(),
            DockAction::SkipHooks => self.composer.toggle_skip_hooks(),
            DockAction::StashUntracked => self.composer.toggle_stash_untracked(),
            DockAction::ConfiguredAuthor => self.composer.use_configured_author(),
            DockAction::Commit => self.submit_commit(cx),
            DockAction::Stash => self.save_composer_stash(cx),
        }
        cx.notify();
    }

    fn commit_resize_handle(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let handle = self.split_handle(COMPOSER_RESIZE_ID, SplitSide::CommitDock, cx).on_key_down(
            cx.listener(|this, event: &KeyDownEvent, _, cx| {
                let grow_by = match event.keystroke.key.as_str() {
                    KEY_UP => theme::COMMIT_DOCK_KEY_STEP_PX,
                    KEY_DOWN => -theme::COMMIT_DOCK_KEY_STEP_PX,
                    _ => return,
                };
                this.commit_dock.nudge(SplitSide::CommitDock, grow_by);
                this.diff_pane_touched = true;
                this.persist_pane_layout(cx);
                cx.stop_propagation();
                cx.notify();
            }),
        );
        focus_ring(handle, &self.toolbar_focus.handle(&COMPOSER_RESIZE_ID.into(), cx))
    }

    fn composer_field(&self, field: ComposerField, cx: &mut Context<Self>) -> TextInput {
        let (id, text, placeholder, lines, multiline) = match field {
            ComposerField::Summary => (
                COMPOSER_SUMMARY_ID,
                self.composer.summary(),
                copy::COMMON_SUMMARY,
                theme::COMPOSER_SUMMARY_MIN_HEIGHT_PX,
                false,
            ),
            ComposerField::Description => (
                COMPOSER_DESCRIPTION_ID,
                self.composer.description(),
                copy::COMMON_DESCRIPTION,
                theme::COMPOSER_DESCRIPTION_MIN_HEIGHT_PX,
                true,
            ),
            ComposerField::StashMessage => (
                COMPOSER_STASH_MESSAGE_ID,
                self.composer.stash_message(),
                copy::COMMON_SUMMARY,
                theme::COMPOSER_DESCRIPTION_MIN_HEIGHT_PX,
                true,
            ),
        };
        let entity = cx.entity();
        let on_focus: ActionHandler<ComposerField> = {
            let entity = entity.clone();
            Rc::new(move |field, cx: &mut App| {
                entity.update(cx, |this, cx| {
                    this.composer.focus(field);
                    cx.notify();
                })
            })
        };
        let input = text_input(id, text, placeholder, move |text, _, cx| {
            entity.update(cx, |this, cx| {
                this.composer.focus(field);
                this.composer.set_active_text(text);
                if field == ComposerField::Summary {
                    this.load_commit_prefix(cx);
                }
                cx.notify();
            })
        })
        .multiline_when(multiline, lines)
        .focus_now(self.composer_focus == Some(field))
        .on_focus_action(&on_focus, field)
        .tab_navigates()
        .selector(id);
        match field {
            ComposerField::Summary => input.embedded(),
            ComposerField::Description | ComposerField::StashMessage => input.embedded().stretch(),
        }
    }

    fn step_field(&self, step: RebaseStepMessage, cx: &mut Context<Self>) -> TextInput {
        let entity = cx.entity();
        let RebaseStepMessage { commit, message } = step;
        text_input(
            COMPOSER_STEP_MESSAGE_ID,
            &message,
            copy::COMMON_DESCRIPTION,
            move |text, _, cx| {
                let commit = commit.clone();
                entity.update(cx, |this, cx| {
                    this.step_edit = Some(RebaseStepMessage { commit, message: text });
                    cx.notify();
                })
            },
        )
        .multiline_when(true, theme::COMPOSER_DESCRIPTION_MIN_HEIGHT_PX)
        .embedded()
        .stretch()
        .selector(COMPOSER_STEP_MESSAGE_ID)
    }

    pub(super) fn commit_section(&self, cx: &mut Context<Self>) -> Div {
        let head = self.shown().head_sha();
        let staged = self.shown().staged_count();
        let mutating = self.shown().mutating();
        let stored = self.shown().stored_at().is_some();
        let refusal = self.composer.checked(staged, self.identity.as_ref(), head).err();
        let step = self.step_message().map(|step| self.step_field(step, cx));
        let unfinished = self.unfinished_operation().map(|kind| {
            SharedString::from(copy::composer_unfinished_line(
                kind.job_label(),
                kind == OperationKind::Merge || step.is_some(),
            ))
        });
        let refused = self.kind().refusal(WriteAction::Commit);
        let blocking = refusal.filter(|_| unfinished.is_none());
        let stash_refused = self.kind().refusal(WriteAction::Stash);
        let amend = self.composer.amend();
        let lore = self.kind().is_lore();
        let split_available = unfinished.is_none()
            && self.shown().has_changes()
            && !(stored || mutating || amend || lore);
        let split_hint = match (lore, amend) {
            (true, _) => copy::LORE_REFUSAL,
            (false, true) => copy::SPLIT_NOT_WHILE_AMENDING,
            (false, false) => copy::SPLIT_OPEN,
        };
        let chosen = self.composer.author_editing();
        let identity = if chosen {
            Some((self.composer.author_name(), self.composer.author_email()))
        } else {
            self.identity.as_ref().map(|identity| (&*identity.name, &*identity.email))
        };
        let identity =
            identity.map(|(name, email)| (name.to_owned().into(), email.to_owned().into()));
        let fields = DockFields {
            summary: self.composer_field(ComposerField::Summary, cx),
            description: self.composer_field(ComposerField::Description, cx),
            step,
            stash_message: self.composer_field(ComposerField::StashMessage, cx),
        };
        let props = CommitDock {
            height: self.commit_dock.width,
            folded: self.commit_dock.is_collapsed(),
            tab: self.composer.tab(),
            menu: self.open_row_menu,
            staged,
            remaining: self.composer.summary_remaining(self.subject_limit),
            committing: self.shown().committing(),
            jujutsu: self.kind() == RepositoryKind::Jujutsu,
            commits_edits: lore,
            amend,
            amend_available: head.is_some() && self.kind().refusal(WriteAction::Amend).is_none(),
            amend_moved: self.composer.amend_state(head) == AmendState::Moved,
            remote_warning: self
                .noticed
                .remote_rewrite
                .as_ref()
                .and_then(crate::model::RemoteRewriteNote::of),
            unfinished,
            prefix: self
                .commit_prefix
                .as_deref()
                .filter(|prefix| !self.composer.commit_summary().starts_with(prefix))
                .map(|prefix| SharedString::from(copy::composer_suggestion_line(prefix))),
            suggestion: self.commit_suggestion_ui(),
            split_available,
            split_hint: split_hint.into(),
            identity,
            author_chosen: chosen && self.identity.is_some(),
            options: !lore,
            push_after: self.composer.push_after() && !lore,
            skip_hooks: self.composer.skip_hooks(),
            commit_blocked: refused.is_some() || mutating || stored || blocking.is_some(),
            commit_hint: refused
                .or_else(|| blocking.map(ComposerRefusal::line))
                .map(SharedString::from),
            stash_untracked: self.composer.stash_untracked(),
            stash_blocked: stash_refused.is_some()
                || mutating
                || stored
                || !self.shown().has_changes(),
            stash_hint: stash_refused.map(SharedString::from),
        };
        let on = bind(&cx.entity(), Self::dock_action);
        v_flex()
            .min_h_0()
            .child(self.commit_resize_handle(cx))
            .child(commit_dock(fields, &props, &on).min_h_0())
    }
}
