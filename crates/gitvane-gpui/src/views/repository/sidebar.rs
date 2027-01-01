use std::rc::Rc;

use gpui::{App, AppContext, Context, Entity, KeyDownEvent, Pixels, Point, point, px};
use shared_types::DestructiveOperation;

use super::history_sidebar::{HistorySidebar, HistorySidebarEvent, SidebarProps};
use super::{RepositoryState, RepositoryView};
use crate::copy;
use crate::element_ids::SIDEBAR_FILTER_ID;
use crate::model::{
    DropPlan, HeadChip, ManagementAction, ManagementModel, ManagementRefusal, ManagementTab,
    SidebarKey, SidebarStep, SidebarStop, SidebarTarget, StashDropPrompt, StashDropStep,
    SubtreeMode, WriteAction, sidebar_stops, stash_index,
};
use crate::molecules::BranchDropWiring;
use crate::theme;

impl RepositoryView {
    pub(super) fn push_history_sidebar(&mut self, cx: &mut Context<Self>) {
        let RepositoryState::Ready(data) = &self.state else {
            return;
        };
        let Some(search) = self.searches.get(SIDEBAR_FILTER_ID) else {
            return;
        };
        let filter = search.state().clone();
        let parent = cx.entity().downgrade();
        let location = {
            let path = self.path.to_string_lossy();
            match (self.remote_host.as_deref(), self.shows_path()) {
                (Some(location), _) => Some(location.to_owned()),
                (None, true) => Some(path.into_owned()),
                (None, false) => None,
            }
        };
        let props = SidebarProps {
            name: self.repository_label.clone(),
            location,
            chip: HeadChip::of(data, self.working.unborn_branch(), self.working.change_count()),
            sections: self.sidebar_sections(data),
            selected: self.selected.clone(),
            layout: self.sidebar,
            scroll: self.sidebar_scroll.clone(),
            section_states: self.section_states.clone(),
            collapsed_folders: self.collapsed_folders.clone(),
            confirming_stash: self.confirming_stash.clone().and_then(|mut prompt| {
                prompt.row = data.stash_id_for_oid(&prompt.oid)?;
                Some(prompt)
            }),
            can_fetch: self.can_fetch_remotes(),
            kind: self.kind(),
            cursor: self.sidebar_focus.cursor().cloned(),
            focus: self.sidebar_focus_handle.clone(),
            filter,
            can_drop: Rc::new(move |source: &str, target: &str, cx: &App| {
                parent.upgrade().is_some_and(|view| view.read(cx).can_drop_branch(source, target))
            }),
        };
        match self.history_scopes.sidebar.clone() {
            Some(sidebar) => sidebar.update(cx, |sidebar, cx| sidebar.show(props, cx)),
            None => {
                let sidebar = cx.new(|_| HistorySidebar::new(props));
                cx.subscribe(&sidebar, |this, _, event: &HistorySidebarEvent, cx| {
                    this.on_history_sidebar(event, cx)
                })
                .detach();
                self.history_scopes.sidebar = Some(sidebar);
                cx.notify();
            }
        }
    }

    fn on_history_sidebar(&mut self, event: &HistorySidebarEvent, cx: &mut Context<Self>) {
        match event {
            HistorySidebarEvent::Select(id) => self.select(id, cx),
            HistorySidebarEvent::Context(id, position) => self.open_ref_menu(id, *position, cx),
            HistorySidebarEvent::ToggleSidebar => self.toggle_sidebar(cx),
            HistorySidebarEvent::NewBranch => self.open_branch_form(cx),
            HistorySidebarEvent::ToggleSection(kind) => self.toggle_section(*kind, cx),
            HistorySidebarEvent::ToggleFolder(key) => self.toggle_folder(key, cx),
            HistorySidebarEvent::FetchRemote(remote) => {
                self.fetch_remotes(vec![remote.clone()], cx)
            }
            HistorySidebarEvent::RowAction(row) => self.pull_subtree_row(row, cx),
            HistorySidebarEvent::StashDrop(step, row) => self.step_stash_drop(*step, row, cx),
            HistorySidebarEvent::OpenMenu(position) => self.open_header_menu(*position, cx),
            HistorySidebarEvent::MoveSection(dragged, target) => {
                self.move_section(*dragged, *target, cx)
            }
            HistorySidebarEvent::OpenSectionMenu(position) => {
                self.open_sections_menu(*position, cx)
            }
            HistorySidebarEvent::SectionAction(action) => self.management_action(*action, cx),
            HistorySidebarEvent::BranchDrop { source, target, position } => {
                self.drop_branch(source, target, *position, cx)
            }
            HistorySidebarEvent::Key(event) => self.sidebar_key(event, cx),
            HistorySidebarEvent::Cursor(target) => {
                self.sidebar_focus.place(target.clone());
                cx.notify();
            }
            HistorySidebarEvent::ClearFilter => {
                if !self.filter.is_empty() {
                    self.filter.clear();
                    cx.notify();
                }
            }
        }
    }

    pub(super) fn branch_drop_wiring(&self, entity: &Entity<Self>) -> BranchDropWiring {
        let validator = entity.clone();
        let dropper = entity.clone();
        BranchDropWiring {
            can_drop: Rc::new(move |source: &str, target: &str, cx: &App| {
                validator.read(cx).can_drop_branch(source, target)
            }),
            on_drop: Rc::new(
                move |source: &str, target: &str, position: Point<Pixels>, cx: &mut App| {
                    dropper.update(cx, |view, cx| view.drop_branch(source, target, position, cx))
                },
            ),
        }
    }

    fn drop_branch(
        &mut self,
        source: &str,
        target: &str,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let resolved = match &self.state {
            RepositoryState::Ready(data) => {
                data.resolve_drop(source, target, self.commands.running().is_some())
            }
            _ => Err(copy::REFUSAL_TARGET_CHANGED),
        };
        let resolved = resolved.and_then(|plan| {
            let integrates = matches!(plan, DropPlan::Integrate { .. });
            let action = integrates.then_some(WriteAction::Rebase);
            self.kind().refusal_for(action).map_or(Ok(plan), Err)
        });
        match resolved {
            Ok(DropPlan::Integrate { source, target }) => {
                self.spawn_preview(source, target, true, cx)
            }
            Ok(DropPlan::Menu(target)) => {
                self.open_context_menu(Ok(*target), position, cx);
                self.inspect_ref_target(cx);
            }
            Err(reason) => self.open_context_menu(Err(reason), position, cx),
        }
    }

    pub(super) fn can_drop_branch(&self, source: &str, target: &str) -> bool {
        match &self.state {
            RepositoryState::Ready(data) => {
                data.resolve_drop(source, target, self.commands.running().is_some()).is_ok()
            }
            _ => false,
        }
    }

    pub(super) fn can_fetch_remotes(&self) -> bool {
        match &self.state {
            RepositoryState::Ready(data) => {
                !data.remotes.is_empty() && self.commands.running().is_none()
            }
            _ => false,
        }
    }

    fn pull_subtree_row(&mut self, row: &str, cx: &mut Context<Self>) {
        self.management_action(ManagementAction::Open(ManagementTab::Subtrees), cx);
        let drafted = match &self.state {
            RepositoryState::Ready(data) => data
                .subtree_id_prefix(row)
                .ok_or(ManagementRefusal::SubtreeIndex)
                .and_then(|prefix| self.management.subtree_index(prefix))
                .and_then(|index| self.management.draft_subtree(SubtreeMode::Pull, index)),
            _ => Err(ManagementRefusal::SubtreeIndex),
        };
        match drafted {
            Ok(_) => cx.notify(),
            Err(refusal) => self.refuse_management(refusal.line(), cx),
        }
    }

    pub(super) fn step_stash_drop(
        &mut self,
        step: StashDropStep,
        row: &str,
        cx: &mut Context<Self>,
    ) {
        match step {
            StashDropStep::Ask => self.ask_stash_drop(row, cx),
            StashDropStep::Cancel => self.confirming_stash = None,
            StashDropStep::Confirm => self.confirm_stash_drop(cx),
        }
        cx.notify();
    }

    fn ask_stash_drop(&mut self, row: &str, cx: &mut Context<Self>) {
        let RepositoryState::Ready(data) = &self.state else {
            return;
        };
        let Some(stash) = stash_index(row).and_then(|index| data.stashes.get(index)) else {
            return;
        };
        let oid = stash.oid.clone();
        self.confirming_stash = Some(StashDropPrompt::checking(row, oid.clone()));
        let operation = DestructiveOperation::DropStash { oid: oid.clone() };
        let reading = self.runtime.preview_destructive(self.path.clone(), operation);
        self.spawn_tracked(copy::JOB_PREVIEWING_REMOVAL, reading, cx, move |view, outcome, cx| {
            let read = view.read_destructive_consequence(outcome, false, cx);
            if let Some(prompt) = view.confirming_stash.as_mut() {
                prompt.answer(&oid, read);
            }
            cx.notify();
        });
    }

    fn confirm_stash_drop(&mut self, cx: &mut Context<Self>) {
        let RepositoryState::Ready(data) = &self.state else {
            return;
        };
        let index = self
            .confirming_stash
            .as_ref()
            .filter(|prompt| prompt.check.confirmable)
            .and_then(|prompt| data.stashes.iter().position(|stash| stash.oid == prompt.oid));
        if let Some(index) = index {
            self.confirming_stash = None;
            self.plan_stash(index, ManagementModel::drop_stash, cx);
        }
    }

    fn toggle_folder(&mut self, key: &str, cx: &mut Context<Self>) {
        if !self.collapsed_folders.remove(key) {
            self.collapsed_folders.insert(key.to_owned());
        }
        cx.notify();
    }

    fn sidebar_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let (Some(key), RepositoryState::Ready(data)) =
            (SidebarKey::of(&event.keystroke), &self.state)
        else {
            return;
        };
        let sections = self.sidebar_sections(data);
        let stops = sidebar_stops(&sections, &self.section_states, &self.collapsed_folders);
        match self.sidebar_focus.press(key, &stops) {
            Some(SidebarStep::Moved(stop)) => self.reveal_sidebar_stop(&stop),
            Some(SidebarStep::Toggle(SidebarTarget::Section(kind))) => {
                self.toggle_section(kind, cx)
            }
            Some(SidebarStep::Toggle(SidebarTarget::Folder(folder))) => {
                self.toggle_folder(&folder, cx)
            }
            Some(SidebarStep::Open(SidebarTarget::Row(id))) => self.select(&id, cx),
            Some(SidebarStep::Toggle(SidebarTarget::Row(_)))
            | Some(SidebarStep::Open(SidebarTarget::Section(_) | SidebarTarget::Folder(_)))
            | None => {}
        }
        cx.notify();
    }

    fn reveal_sidebar_stop(&self, stop: &SidebarStop) {
        let offset = self.sidebar_scroll.offset();
        let top = stop.row as f32 * theme::sized(theme::ROW_H_PX) + f32::from(offset.y);
        let bottom = top + theme::sized(theme::ROW_H_PX);
        let below = bottom - f32::from(self.sidebar_scroll.bounds().size.height);
        let shift = if top < 0.0 { -top } else { -below.max(0.0) };
        self.sidebar_scroll.set_offset(point(offset.x, offset.y + px(shift)));
    }
}
