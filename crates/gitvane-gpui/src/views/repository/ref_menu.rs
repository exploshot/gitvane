use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui::{AsyncApp, Context, KeyDownEvent, WeakEntity};

use super::{RepositoryEvent, RepositoryState, RepositoryView};
use crate::copy;
use crate::element_ids::{KEY_DOWN, KEY_END, KEY_ENTER, KEY_HOME, KEY_UP};
use crate::messages::MessageSeverity;
use crate::model::{
    ContextCommand, ContextTarget, GraphRefAction, GraphRefView, HighlightStep, MenuHighlight,
    effect,
};
use crate::theme;

impl RepositoryView {
    pub(super) fn hover_commit(&mut self, sha: &str, entered: bool, cx: &mut Context<Self>) {
        self.graph_hover_epoch += 1;
        let epoch = self.graph_hover_epoch;
        if self.graph_hover.take().is_some() {
            cx.notify();
        }
        if !entered {
            return;
        }
        let sha = sha.to_owned();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor()
                .timer(Duration::from_millis(theme::GRAPH_HOVER_DELAY_MS))
                .await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    if view.graph_hover_epoch == epoch {
                        view.graph_hover = view.graph.hover_for(&sha, Instant::now());
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    pub(super) fn toggle_menu(&mut self, sha: &str, cx: &mut Context<Self>) {
        self.graph_menu_epoch += 1;
        let close = self.graph_menu.as_deref() == Some(sha) && self.graph_menu_pinned;
        self.graph_menu = (!close).then(|| sha.to_owned());
        self.graph_menu_highlight = MenuHighlight::default();
        self.graph_menu_pinned = !close;
        cx.notify();
    }

    pub(super) fn focus_refs(&mut self, sha: &str, cx: &mut Context<Self>) {
        if self.graph.refs_for(sha).is_empty() {
            return;
        }
        self.toggle_menu(sha, cx);
    }

    pub(super) fn close_ref_menu(&mut self, cx: &mut Context<Self>) {
        self.graph_menu_epoch += 1;
        self.graph_menu = None;
        self.graph_menu_pinned = false;
        self.graph_menu_highlight = MenuHighlight::default();
        cx.notify();
    }

    pub(super) fn hover_ref_menu(&mut self, sha: &str, entered: bool, cx: &mut Context<Self>) {
        self.graph_menu_epoch += 1;
        let epoch = self.graph_menu_epoch;
        let open = self.graph_menu.as_deref() == Some(sha);
        if entered && open {
            return;
        }
        if !entered && (!open || self.graph_menu_pinned) {
            return;
        }
        let delay = if entered {
            theme::GRAPH_MENU_OPEN_DELAY_MS
        } else {
            theme::GRAPH_MENU_CLOSE_DELAY_MS
        };
        let sha = sha.to_owned();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(Duration::from_millis(delay)).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    if view.graph_menu_epoch != epoch {
                        return;
                    }
                    view.graph_menu = entered.then_some(sha);
                    view.graph_menu_highlight = MenuHighlight::default();
                    view.graph_menu_pinned = false;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn ref_actions_pending(&self) -> bool {
        self.shown().mutating() || self.checkout_pending
    }

    pub(super) fn ref_menu_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let Some(sha) = self.graph_menu.clone().filter(|_| self.graph_menu_pinned) else {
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
            GraphRefAction::Switch => self.switch_to_ref(&entry.id, cx),
        }
    }

    pub(super) fn switch_to_ref(&mut self, full_name: &str, cx: &mut Context<Self>) {
        let RepositoryState::Ready(data) = &self.state else {
            return;
        };
        let head = data.head_branch().cloned();
        let target = data.branches.iter().find(|branch| branch.full_name == full_name).cloned();
        match target {
            Some(branch) => {
                match effect(
                    &ContextTarget::Branch(branch),
                    ContextCommand::Checkout,
                    head.as_ref(),
                ) {
                    Ok(effect) => self.apply_context_effect(effect, cx),
                    Err(refusal) => self.refuse_operation(refusal, cx),
                }
            }
            None => self.messages.update(cx, |messages, cx| {
                messages.push_severity(
                    MessageSeverity::Warning,
                    copy::REFUSAL_TARGET_CHANGED,
                    None,
                    None,
                    cx,
                )
            }),
        }
    }
}
