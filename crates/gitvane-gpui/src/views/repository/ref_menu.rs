use std::path::PathBuf;
use std::time::Duration;

use gpui::{AsyncApp, Context, KeyDownEvent, WeakEntity};

use super::{RepositoryEvent, RepositoryState, RepositoryView};
use crate::copy;
use crate::element_ids::{KEY_DOWN, KEY_END, KEY_ENTER, KEY_HOME, KEY_UP};
use crate::model::{
    BranchContext, ContextCommand, ContextEffect, ContextTarget, GraphRefAction, GraphRefView,
    HighlightStep, MenuHighlight, RefView, effect,
};
use crate::theme;

impl RepositoryView {
    pub(super) fn hover_commit(&mut self, sha: &str, entered: bool, cx: &mut Context<Self>) {
        if entered {
            self.ensure_history_reorder(cx);
            self.settle_hover(Some(sha.to_owned()), cx);
        } else if self.graph_hover_target.as_deref() == Some(sha) {
            self.settle_hover(None, cx);
        }
    }

    pub(crate) fn refresh_graph_hover(&mut self) {
        if self.graph_hover.is_some() {
            let mode = theme::palette().hover_lineage;
            self.graph_hover =
                self.graph_hover_target.as_deref().and_then(|sha| self.graph.hover_for(sha, mode));
        }
    }

    pub(super) fn settle_hover(&mut self, target: Option<String>, cx: &mut Context<Self>) {
        self.graph_hover_epoch += 1;
        let epoch = self.graph_hover_epoch;
        self.graph_hover_target = target.clone();
        if target.is_none() && self.graph_hover.is_none() {
            return;
        }
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor()
                .timer(Duration::from_millis(theme::GRAPH_HOVER_DELAY_MS))
                .await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    if view.graph_hover_epoch == epoch {
                        let mode = theme::palette().hover_lineage;
                        view.graph_hover =
                            target.as_deref().and_then(|sha| view.graph.hover_for(sha, mode));
                        view.redraw_rows(cx);
                    }
                });
            }
        })
        .detach();
    }

    pub(super) fn toggle_menu(&mut self, sha: &str, cx: &mut Context<Self>) {
        let close = self.graph_menu.as_deref() == Some(sha);
        self.graph_menu = (!close).then(|| sha.to_owned());
        self.graph_menu_highlight = MenuHighlight::default();
        self.branch_card.dismiss();
        cx.notify();
    }

    pub(super) fn focus_refs(&mut self, sha: &str, cx: &mut Context<Self>) {
        if self.graph.refs_for(sha).is_empty() {
            return;
        }
        self.toggle_menu(sha, cx);
    }

    pub(super) fn close_ref_menu(&mut self, cx: &mut Context<Self>) {
        self.graph_menu = None;
        self.graph_menu_highlight = MenuHighlight::default();
        cx.notify();
    }

    pub(super) fn ref_actions_pending(&self) -> bool {
        self.shown().mutating() || self.ref_mutations > 0 || self.management.has_pending()
    }

    pub(super) fn ref_menu_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let Some(sha) = self.graph_menu.clone() else {
            return false;
        };
        let step = match event.keystroke.key.as_str() {
            KEY_DOWN => HighlightStep::Next,
            KEY_UP => HighlightStep::Previous,
            KEY_HOME => HighlightStep::First,
            KEY_END => HighlightStep::Last,
            KEY_ENTER => return self.run_highlighted_ref(&sha, cx),
            _ => return false,
        };
        let enabled: Vec<bool> = self
            .graph
            .refs_for(&sha)
            .iter()
            .map(|entry| entry.action != GraphRefAction::None)
            .collect();
        if !enabled.contains(&true) {
            return false;
        }
        self.graph_menu_highlight.step(step, &enabled);
        cx.notify();
        true
    }

    fn run_highlighted_ref(&mut self, sha: &str, cx: &mut Context<Self>) -> bool {
        let entry = self
            .graph_menu_highlight
            .index()
            .and_then(|index| self.graph.refs_for(sha).into_iter().nth(index));
        match entry {
            Some(entry) => {
                self.ref_action(&entry, cx);
                true
            }
            None => false,
        }
    }

    pub(super) fn ref_action(&mut self, entry: &GraphRefView, cx: &mut Context<Self>) {
        if self.ref_actions_pending() {
            return;
        }
        self.close_ref_menu(cx);
        match entry.action {
            GraphRefAction::None => {}
            GraphRefAction::OpenWorktree => {
                if let Some(path) = &entry.worktree {
                    cx.emit(RepositoryEvent::Open(PathBuf::from(path)));
                }
            }
            GraphRefAction::Switch => self.switch_to_ref(&entry.id, false, cx),
        }
    }

    pub(super) fn switch_from_switcher(&mut self, entry: &GraphRefView, cx: &mut Context<Self>) {
        if entry.action != GraphRefAction::Switch || self.ref_actions_pending() {
            return self.ref_action(entry, cx);
        }
        self.close_ref_menu(cx);
        self.switch_to_ref(&entry.id, true, cx);
    }

    fn switch_to_ref(&mut self, full_name: &str, reveal: bool, cx: &mut Context<Self>) {
        let RepositoryState::Ready(data) = &self.state else {
            return;
        };
        let head = data.head_branch().cloned();
        let target = data.branches.iter().find(|branch| branch.full_name == full_name).cloned();
        match target {
            Some(branch) => {
                let reveal = reveal.then(|| branch.target_sha.clone());
                match effect(
                    &ContextTarget::Branch(
                        branch,
                        BranchContext::inspecting(None, RefView::default()),
                    ),
                    ContextCommand::Checkout,
                    head.as_ref(),
                ) {
                    Ok(ContextEffect::Plan(plan)) => {
                        self.spawn_plan_at(self.path.clone(), plan, reveal, cx)
                    }
                    Ok(effect) => self.apply_context_effect(effect, cx),
                    Err(refusal) => self.refuse_operation(refusal, cx),
                }
            }
            None => self.warn(copy::REFUSAL_TARGET_CHANGED, None, cx),
        }
    }
}
