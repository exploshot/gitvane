use super::*;

use crate::views::bind;

impl RepositoryView {
    pub(super) fn stashes(&self) -> &[StashEntry] {
        match &self.state {
            RepositoryState::Ready(data) => data.stashes.as_slice(),
            _ => &[],
        }
    }

    pub(super) fn sync_shown_stash(&mut self, data: &RepositoryData, cx: &mut Context<Self>) {
        let Some(oid) = self.shown_stash.as_ref().map(|preview| preview.oid().to_owned()) else {
            return;
        };
        match data.stash_id_for_oid(&oid) {
            Some(id) => self.selected = Some(id),
            None => {
                self.leave_stash();
                self.refuse_management(copy::REFUSAL_STASH_GONE.as_str(), cx);
            }
        }
    }

    pub(super) fn release_shown_stash(&mut self, operations: &[MutationOperation]) {
        let Some(shown) = self.shown_stash.as_ref().map(StashPreview::oid) else {
            return;
        };
        let removes_shown = operations.iter().any(|operation| match operation {
            MutationOperation::PopStash { request } => request.oid == shown,
            MutationOperation::DropStash { request } => request.oid == shown,
            _ => false,
        });
        if removes_shown {
            self.leave_stash();
        }
    }

    pub(super) fn show_stash(
        &mut self,
        id: &str,
        stash: Option<StashEntry>,
        cx: &mut Context<Self>,
    ) {
        let Some(stash) = stash else {
            self.refuse_management(copy::REFUSAL_TARGET_CHANGED.as_str(), cx);
            return;
        };
        if !self.release_source(cx) {
            return;
        }
        self.supersede_reveal();
        self.close_inspection();
        self.clear_selection();
        self.selected = Some(id.to_owned());
        self.shown_stash = Some(StashPreview::new(stash));
        self.load_stash_part(cx);
        self.open_diff(cx);
    }

    fn load_stash_part(&mut self, cx: &mut Context<Self>) {
        let Some(preview) = &self.shown_stash else {
            return;
        };
        let subject = stash_label(preview.stash());
        self.compare_files_scroll.set_offset(gpui::point(px(0.0), px(0.0)));
        self.compare_file = None;
        let reading = DiffReading::new(self.path.clone(), |path| {
            self.runtime.working_diff(path, preview.target())
        });
        self.load_diff_with(&subject, reading, DiffSlot::History, cx);
    }

    pub(super) fn show_untracked_when_tracked_empty(&mut self, cx: &mut Context<Self>) {
        let tracked_shown =
            self.shown_stash.as_ref().is_some_and(|preview| preview.part() == StashPart::Tracked);
        if tracked_shown && self.diff.is_empty() {
            self.select_stash_part(StashPart::Untracked, cx);
        }
    }

    fn select_stash_part(&mut self, part: StashPart, cx: &mut Context<Self>) {
        let changed = self.shown_stash.as_mut().is_some_and(|preview| preview.select(part));
        if changed {
            self.load_stash_part(cx);
        }
    }

    fn stash_part_tabs(&self, preview: &StashPreview, cx: &mut Context<Self>) -> Div {
        let loaded =
            (self.diff.status() == DiffStatus::Ready).then(|| self.diff.file_titles().count());
        let tabs = preview
            .tabs()
            .into_iter()
            .map(|part| {
                let selected = preview.part() == part;
                centre_tab(
                    &CentreTabView {
                        id: part.id(),
                        label: part.label().into(),
                        count: loaded.filter(|_| selected),
                        tone: None,
                        selected,
                    },
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.select_stash_part(part, cx)
                    }),
                )
                .into_any_element()
            })
            .collect();
        centre_bar(vec![tab_track(tabs).into_any_element()], Vec::new())
    }

    fn stash_command(&mut self, command: StashCommand, cx: &mut Context<Self>) {
        let Some(stash) = self.shown_stash.as_ref().map(|preview| preview.stash().clone()) else {
            return;
        };
        let Some(row) = self.selected.clone() else {
            return;
        };
        match command {
            StashCommand::Apply => {
                self.management_action(ManagementAction::ApplyStash(stash.index), cx)
            }
            StashCommand::Pop => {
                self.management_action(ManagementAction::PopStash(stash.index), cx)
            }
            StashCommand::CopyPatch => self.copy_stash_patch(&stash, cx),
            StashCommand::AskDrop => self.step_stash_drop(StashDropStep::Ask, &row, cx),
            StashCommand::ConfirmDrop => self.step_stash_drop(StashDropStep::Confirm, &row, cx),
            StashCommand::CancelDrop => self.step_stash_drop(StashDropStep::Cancel, &row, cx),
            StashCommand::ShowBase => {
                self.leave_stash();
                self.reveal_commit(&stash.parent_oid, cx);
                cx.notify();
            }
        }
    }

    pub(super) fn stash_centre(&self, preview: &StashPreview, cx: &mut Context<Self>) -> Div {
        let on_command: ActionHandler<StashCommand> = bind(&cx.entity(), Self::stash_command);
        let files = (self.diff.status() == DiffStatus::Ready).then(|| {
            self.diff_file_list(cx).flex_none().w(px(theme::STASH_FILES_WIDTH_PX)).h_full()
        });
        let reference = preview.reference();
        let meta = preview.meta(chrono::Utc::now().timestamp());
        let base = short_oid(&preview.stash().parent_oid);
        let drop_prompt =
            self.confirming_stash.as_ref().filter(|prompt| prompt.oid == preview.stash().oid);
        stash_page(
            &StashPage {
                reference: &reference,
                message: &preview.stash().message,
                meta: &meta,
                base: &base,
                drop_prompt,
                refused: self.refused(WriteAction::Stash),
            },
            &on_command,
            self.stash_part_tabs(preview, cx),
            files,
            self.diff_surface(cx),
        )
    }
}
