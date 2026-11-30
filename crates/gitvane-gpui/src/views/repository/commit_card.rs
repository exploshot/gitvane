use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, AsyncApp, ClipboardItem, Context, Entity, KeyDownEvent, Pixels, Point, WeakEntity, point,
    px,
};

use super::RepositoryView;
use crate::model::times::epoch_seconds;
use crate::model::{
    BranchCardView, CardKey, CardMove, CardTimer, CommitCard, CommitCardView, DetailRow,
    GraphRowKey, SelectionGesture, TokenPointer, cursor_target, scroll_into_view,
};
use crate::molecules::{HashAction, IssueHover, IssueOpen};
use crate::theme;

pub(super) type CardOpened = fn(&mut RepositoryView, &str, &mut Context<RepositoryView>);

impl RepositoryView {
    pub(super) fn commit_card_view(&self) -> Option<CommitCardView> {
        let sha = self.card.open()?;
        let (node, date) = self.graph.detail(sha)?;
        let now = epoch_seconds(std::time::SystemTime::now());
        Some(CommitCardView::new(node, date, self.graph.refs_for(sha), now))
    }

    pub fn pin_commit_card(&mut self, sha: String, cx: &mut Context<Self>) {
        let Some(index) = self.graph.display_index(&sha) else {
            return;
        };
        let bounds = self.graph_scroll.bounds();
        let row_bottom = px((index + 1) as f32 * theme::COMMIT_ROW_HEIGHT_PX);
        let offset = self.graph_scroll.offset().y;
        self.card.track_pointer(point(bounds.left(), bounds.top() + row_bottom + offset));
        self.card.open_pinned(sha);
        cx.notify();
    }

    pub(super) fn hover_commit_card(
        &mut self,
        sha: &str,
        entered: bool,
        pointer: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let branch = &self.branch_card;
        if entered
            && (self.pill_card.open().is_some() || branch.open().is_some() || branch.hovering())
        {
            return;
        }
        if !entered {
            self.release_issue_card(pointer, cx);
        }
        self.hover_card(|view| &mut view.card, sha, entered, pointer, None, cx);
    }

    pub(super) fn branch_card_view(&self) -> Option<BranchCardView> {
        self.graph.branch_card(self.branch_card.open()?)
    }

    pub(super) fn hover_branch_card(
        &mut self,
        id: &str,
        entered: bool,
        pointer: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if entered && self.graph_menu.is_some() {
            return;
        }
        if entered {
            self.card.dismiss();
        }
        self.hover_card(|view| &mut view.branch_card, id, entered, pointer, None, cx);
    }

    pub(super) fn hover_issue_card(
        &mut self,
        key: &str,
        entered: bool,
        pointer: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.hover_card(|view| &mut view.issue_card, key, entered, pointer, None, cx);
    }

    pub(super) fn hover_dependency_token(
        &mut self,
        token: TokenPointer,
        pointer: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some((key, entered)) = self.dependencies_mut(self.shown_slot()).pointer(token) else {
            return;
        };
        self.hover_card(|view| &mut view.dependency_card, &key, entered, pointer, None, cx);
    }

    pub(super) fn hover_card(
        &mut self,
        slot: fn(&mut Self) -> &mut CommitCard,
        key: &str,
        entered: bool,
        pointer: Point<Pixels>,
        opened: Option<CardOpened>,
        cx: &mut Context<Self>,
    ) {
        let card = slot(self);
        if entered {
            card.track_pointer(pointer);
        }
        let Some(timer) = card.hover(key, entered) else {
            return;
        };
        let timer = card.widen_close(timer, pointer);
        if entered && opened.is_some() {
            self.card.dismiss();
        }
        self.spawn_card_timer(slot, timer, key.to_owned(), opened, cx);
    }

    fn spawn_card_timer(
        &mut self,
        slot: fn(&mut Self) -> &mut CommitCard,
        timer: CardTimer,
        sha: String,
        opened: Option<CardOpened>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut wait = Duration::from_millis(timer.delay_ms);
            loop {
                cx.background_executor().timer(wait).await;
                let Some(view) = this.upgrade() else {
                    return;
                };
                let rest = view.update(cx, |view, cx| {
                    let card = slot(view);
                    if !card.confirms(timer) {
                        return None;
                    }
                    let rest = card.rest_remaining(timer);
                    if rest.is_none() {
                        card.settle(timer, sha.clone());
                        if let Some(opened) = opened.filter(|_| timer.show) {
                            opened(view, &sha, cx);
                        }
                        cx.notify();
                    }
                    rest
                });
                match rest {
                    Some(left) => wait = left,
                    None => return,
                }
            }
        })
        .detach();
    }

    pub(super) fn dismiss_commit_card(&mut self, cx: &mut Context<Self>) {
        let pill = self.dismiss_issue_card();
        let branch = self.branch_card.dismiss();
        if self.card.dismiss() || pill || branch {
            cx.notify();
        }
    }

    pub(super) fn hover_action(
        entity: &Entity<Self>,
        hover: fn(&mut Self, &str, bool, Point<Pixels>, &mut Context<Self>),
    ) -> IssueHover {
        let entity = entity.clone();
        Rc::new(move |key: &str, entered: bool, pointer: Point<Pixels>, cx: &mut App| {
            entity.update(cx, |view, cx| hover(view, key, entered, pointer, cx));
        })
    }

    pub(super) fn card_actions(
        &self,
        entity: &Entity<Self>,
    ) -> (HashAction, IssueOpen, IssueHover) {
        let copy_entity = entity.clone();
        let open_entity = entity.clone();
        (
            Rc::new(move |text: &str, cx: &mut App| {
                copy_entity.update(cx, |view, cx| view.copy_card_text(text, cx));
            }),
            Rc::new(move |key: &str, pointer: Point<Pixels>, cx: &mut App| {
                open_entity.update(cx, |view, cx| view.open_issue_card(key, pointer, cx));
            }),
            Self::hover_action(entity, Self::hover_pill_card),
        )
    }

    pub(super) fn copy_card_text(&mut self, text: &str, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
        self.card.mark_copied();
        cx.notify();
    }

    fn cursor_row(&self) -> Option<usize> {
        let id = self
            .card
            .cursor()
            .or(self.graph_selected.as_deref())
            .or_else(|| self.selected_worktree())?;
        self.graph.row_display(id)
    }

    fn move_row_cursor(
        &mut self,
        movement: CardMove,
        current: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        let total = self.graph.display_len();
        let Some(target) = cursor_target(movement, current, total) else {
            return;
        };
        let Some(key) = self.graph.row_at(target) else {
            return;
        };
        self.card.dismiss();
        self.card.set_cursor(Some(key.id().to_owned()));
        let viewport = f32::from(self.graph_scroll.bounds().size.height);
        let offset = -f32::from(self.graph_scroll.offset().y);
        let target_offset = scroll_into_view(target, theme::COMMIT_ROW_HEIGHT_PX, viewport, offset);
        self.graph_scroll.set_offset(gpui::point(gpui::px(0.0), gpui::px(-target_offset)));
        cx.notify();
    }

    pub(super) fn graph_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if self.switcher_menu.is_some() || self.ref_menu_key(event, cx) {
            return;
        }
        let current = self.cursor_row();
        let focused = current.and_then(|row| self.graph.row_at(row));
        if CardKey::focuses_refs(&event.keystroke) {
            if let Some(GraphRowKey::Commit(sha)) = focused {
                self.focus_refs(&sha, cx);
            }
            return;
        }
        let Some(key) = CardKey::of(&event.keystroke) else {
            return;
        };
        match (key, focused) {
            (CardKey::Dismiss, _) => self.dismiss_commit_card(cx),
            (CardKey::Open, Some(GraphRowKey::Commit(sha))) => self.pin_commit_card(sha, cx),
            (CardKey::Select, Some(GraphRowKey::Commit(sha))) => {
                if let Some((_, parents)) = self.graph.locate(&sha) {
                    self.choose_commit(&sha, parents, SelectionGesture::Replace, cx);
                }
            }
            (CardKey::Select, Some(GraphRowKey::Worktree(path))) => {
                self.select_worktree(&path, cx);
            }
            (CardKey::Move(movement), _) => self.move_row_cursor(movement, current, cx),
            (CardKey::Open | CardKey::Select, _) => {}
        }
    }

    pub(super) fn files_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let unmodified = !(keystroke.modifiers.alt
            || keystroke.modifiers.control
            || keystroke.modifiers.shift
            || keystroke.modifiers.platform);
        if unmodified && matches!(keystroke.key.as_str(), "left" | "right") {
            if self.detail.is_tree() && self.detail.fold_cursor(keystroke.key == "left") {
                cx.notify();
            }
            return;
        }
        let Some(CardKey::Move(movement)) = CardKey::of(keystroke) else {
            return;
        };
        let Some(target) = cursor_target(movement, self.detail.cursor(), self.detail.row_count())
        else {
            return;
        };
        match self.detail.row(target) {
            Some(DetailRow::File { index, .. }) => self.select_file(index, cx),
            Some(DetailRow::Directory { .. }) => {
                self.detail.set_cursor(target);
                cx.notify();
            }
            None => return,
        }
        let viewport = f32::from(self.detail_scroll.bounds().size.height);
        let offset = -f32::from(self.detail_scroll.offset().y);
        let target_offset = scroll_into_view(target, theme::COMMIT_ROW_HEIGHT_PX, viewport, offset);
        self.detail_scroll.set_offset(point(px(0.0), px(-target_offset)));
    }
}
