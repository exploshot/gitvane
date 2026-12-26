use std::rc::Rc;

use gpui::{App, ClipboardItem, Context, Entity, KeyDownEvent, Pixels, Point, point, px};

use super::{RepositorySubview, RepositoryView};
use crate::atoms::{flow_leading_px, reveal_row, reveal_row_after};
use crate::model::times::epoch_seconds;
use crate::model::{
    BranchCardView, CardKey, CardMove, CommitCard, CommitCardView, DetailRow, GraphRowKey,
    RangeKey, SelectionGesture, cursor_target,
};
use crate::molecules::{HovercardActions, IssueClick, IssueHover};
use crate::theme;
use crate::views::{CardOpened, drive_hover_card, drive_scoped_hover_card};

impl RepositoryView {
    pub(super) fn commit_card_view(&self) -> Option<CommitCardView> {
        let sha = self.card.open()?;
        let (node, date) = self.graph.detail(sha)?;
        let now = epoch_seconds(std::time::SystemTime::now());
        let picture = self.graph.picture_of(&node.author.email);
        Some(CommitCardView {
            picture,
            ..CommitCardView::new(node, date, self.graph.refs_for(sha), now)
        })
    }

    pub fn pin_commit_card(&mut self, sha: String, cx: &mut Context<Self>) {
        let Some(index) = self.graph.display_index(&sha) else {
            return;
        };
        let bounds = self.graph_scroll.bounds();
        let row_bottom = px((index + 1) as f32 * theme::sized(theme::COMMIT_ROW_HEIGHT_PX));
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
        drive_scoped_hover_card(
            self,
            |view| &mut view.card,
            sha,
            (entered, pointer),
            None,
            Self::redraw_rows,
            cx,
        );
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
        drive_scoped_hover_card(
            self,
            |view| &mut view.branch_card,
            id,
            (entered, pointer),
            None,
            Self::redraw_rows,
            cx,
        );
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

    pub(super) fn hover_card(
        &mut self,
        slot: fn(&mut Self) -> &mut CommitCard,
        key: &str,
        entered: bool,
        pointer: Point<Pixels>,
        opened: Option<CardOpened<Self>>,
        cx: &mut Context<Self>,
    ) {
        if entered && opened.is_some() {
            self.card.dismiss();
        }
        drive_hover_card(self, slot, key, (entered, pointer), opened, cx);
    }

    pub(super) fn dismiss_commit_card(&mut self, cx: &mut Context<Self>) {
        let pill = self.dismiss_issue_card();
        let branch = self.branch_card.dismiss();
        if self.card.dismiss() || pill || branch {
            self.redraw_rows(cx);
        }
    }

    pub(super) fn redraw_rows(&mut self, cx: &mut Context<Self>) {
        self.history_scopes.rows.update(cx, |_, rows| rows.notify());
    }

    pub(super) fn redraw_diff(&mut self, cx: &mut Context<Self>) {
        if self.subview == RepositorySubview::History && self.shown_stash.is_none() {
            self.history_scopes.diff.update(cx, |_, diff| diff.notify());
        } else {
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

    pub(super) fn card_actions(&self, entity: &Entity<Self>) -> HovercardActions {
        let copy_entity = entity.clone();
        let open_entity = entity.clone();
        (
            Rc::new(move |text: &str, cx: &mut App| {
                copy_entity.update(cx, |view, cx| view.copy_card_text(text, cx));
            }),
            Rc::new(move |key: &str, click: IssueClick, pointer: Point<Pixels>, cx: &mut App| {
                open_entity.update(cx, |view, cx| view.open_issue(key, click, pointer, cx));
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
        steps: usize,
        current: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self.row_target(movement, steps, current) else {
            return;
        };
        let Some(key) = self.graph.row_at(target) else {
            return;
        };
        self.card.dismiss();
        self.card.set_cursor(Some(key.id().to_owned()));
        reveal_row(&self.graph_scroll, target, theme::sized(theme::COMMIT_ROW_HEIGHT_PX));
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
        if let Some(key) = RangeKey::of(&event.keystroke) {
            self.range_key(key, current, cx);
            return;
        }
        let Some(key) = CardKey::of(&event.keystroke) else {
            return;
        };
        match (key, focused) {
            (CardKey::Dismiss, _) => self.collapse_selection(cx),
            (CardKey::Open, Some(GraphRowKey::Commit(sha))) => self.pin_commit_card(sha, cx),
            (CardKey::Select, Some(GraphRowKey::Commit(sha))) => {
                self.choose_row(&sha, SelectionGesture::Replace, cx);
            }
            (CardKey::Select, Some(GraphRowKey::Worktree(path))) => {
                self.select_worktree(&path, cx);
            }
            (CardKey::Move(movement), _) => self.move_row_cursor(movement, 1, current, cx),
            (CardKey::Open | CardKey::Select, _) => {}
        }
    }

    fn row_target(
        &self,
        movement: CardMove,
        steps: usize,
        current: Option<usize>,
    ) -> Option<usize> {
        let total = self.graph.display_len();
        (0..steps).fold(current, |row, _| cursor_target(movement, row, total))
    }

    fn page_rows(&self) -> usize {
        let shown = f32::from(self.graph_scroll.bounds().size.height);
        ((shown / theme::sized(theme::COMMIT_ROW_HEIGHT_PX)) as usize).max(1)
    }

    fn choose_row(&mut self, sha: &str, gesture: SelectionGesture, cx: &mut Context<Self>) {
        if let Some((_, parents)) = self.graph.locate(sha) {
            self.choose_commit(sha, parents, gesture, cx);
        }
    }

    fn collapse_selection(&mut self, cx: &mut Context<Self>) {
        match self.graph_members.end().filter(|_| self.graph_members.len() > 1) {
            Some(end) => {
                let end = end.to_owned();
                self.choose_row(&end, SelectionGesture::Replace, cx);
            }
            None => self.dismiss_commit_card(cx),
        }
    }

    fn commit_at(&self, row: Option<usize>) -> Option<String> {
        match self.graph.row_at(row?)? {
            GraphRowKey::Commit(sha) => Some(sha),
            GraphRowKey::Worktree(_) => None,
        }
    }

    fn nearest_commit(&self, mut row: usize, direction: CardMove) -> Option<(usize, String)> {
        let total = self.graph.display_len();
        loop {
            if let Some(sha) = self.commit_at(Some(row)) {
                return Some((row, sha));
            }
            let next = cursor_target(direction, Some(row), total)?;
            if next == row {
                return None;
            }
            row = next;
        }
    }

    fn range_key(&mut self, key: RangeKey, current: Option<usize>, cx: &mut Context<Self>) {
        match key {
            RangeKey::Extend(movement) => self.extend_selection(movement, 1, current, cx),
            RangeKey::ExtendPage(movement) => {
                self.extend_selection(movement, self.page_rows(), current, cx)
            }
            RangeKey::Page(movement) => {
                self.move_row_cursor(movement, self.page_rows(), current, cx)
            }
            RangeKey::Toggle => {
                if let Some(sha) = self.commit_at(current) {
                    self.choose_row(&sha, SelectionGesture::Toggle, cx);
                }
            }
            RangeKey::Menu => {
                let (Some(row), Some(sha)) = (current, self.commit_at(current)) else {
                    return;
                };
                let scroll = &self.graph_scroll;
                let below = px((row + 1) as f32 * theme::sized(theme::COMMIT_ROW_HEIGHT_PX));
                let position = point(
                    scroll.bounds().left() + px(theme::SPACE_12_PX),
                    scroll.bounds().top() + scroll.offset().y + below,
                );
                self.open_commit_menu(&sha, position, cx);
            }
        }
    }

    fn extend_selection(
        &mut self,
        movement: CardMove,
        steps: usize,
        current: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        let (onward, back) = match movement {
            CardMove::Next | CardMove::Last => (CardMove::Next, CardMove::Previous),
            CardMove::Previous | CardMove::First => (CardMove::Previous, CardMove::Next),
        };
        let Some(target) = self.row_target(movement, steps, current) else {
            return;
        };
        let found =
            self.nearest_commit(target, onward).or_else(|| self.nearest_commit(target, back));
        let Some((row, sha)) = found else {
            return;
        };
        if self.graph_members.anchor().is_none()
            && let Some(start) = self.commit_at(current)
        {
            self.graph_members.replace(&start);
        }
        self.choose_row(&sha, SelectionGesture::Range, cx);
        reveal_row(&self.graph_scroll, row, theme::sized(theme::COMMIT_ROW_HEIGHT_PX));
    }

    pub(super) fn files_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let unmodified = !(keystroke.modifiers.alt
            || keystroke.modifiers.control
            || keystroke.modifiers.shift
            || keystroke.modifiers.platform);
        if unmodified && matches!(keystroke.key.as_str(), "left" | "right") {
            if self.detail.is_tree() && self.detail_mut().fold_cursor(keystroke.key == "left") {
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
                self.detail_mut().set_cursor(target);
                cx.notify();
            }
            None => return,
        }
        reveal_row_after(
            &self.detail_scroll,
            target,
            theme::sized(theme::COMMIT_ROW_HEIGHT_PX),
            flow_leading_px(&self.detail_scroll, theme::DETAIL_LIST_CHILD_INDEX),
        );
    }
}
