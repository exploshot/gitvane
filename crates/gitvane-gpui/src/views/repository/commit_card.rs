use std::time::Duration;

use gpui::{AsyncApp, ClipboardItem, Context, KeyDownEvent, Pixels, Point, WeakEntity, point, px};

use super::RepositoryView;
use crate::model::times::epoch_seconds;
use crate::model::{
    CardKey, CardTimer, CommitCard, CommitCardView, SelectionGesture, cursor_target,
    scroll_into_view,
};
use crate::theme;

impl RepositoryView {
    pub(super) fn commit_card_view(&self) -> Option<CommitCardView> {
        let sha = self.card.open()?;
        let (node, date) = self.graph.detail(sha)?;
        let now = epoch_seconds(std::time::SystemTime::now());
        Some(CommitCardView::new(node, date, self.graph.refs_for(sha), now))
    }

    pub fn pin_commit_card(&mut self, sha: String, cx: &mut Context<Self>) {
        let Some(index) = self.graph.display_index(&sha, &self.graph_query) else {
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
        if entered {
            self.card.track_pointer(pointer);
        }
        let Some(timer) = self.card.hover(sha, entered) else {
            return;
        };
        self.spawn_card_timer(|view| &mut view.card, timer, sha.to_owned(), cx);
    }

    pub(super) fn hover_issue_card(
        &mut self,
        issue_id: &str,
        entered: bool,
        pointer: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if entered {
            self.issue_card.track_pointer(pointer);
        }
        let Some(timer) = self.issue_card.hover(issue_id, entered) else {
            return;
        };
        self.spawn_card_timer(|view| &mut view.issue_card, timer, issue_id.to_owned(), cx);
    }

    fn spawn_card_timer(
        &mut self,
        slot: fn(&mut Self) -> &mut CommitCard,
        timer: CardTimer,
        sha: String,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(Duration::from_millis(timer.delay_ms)).await;
            let Some(view) = this.upgrade() else {
                return;
            };
            view.update(cx, |view, cx| {
                slot(view).settle(timer, sha);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn dismiss_commit_card(&mut self, cx: &mut Context<Self>) {
        if self.card.dismiss() {
            cx.notify();
        }
    }

    pub(super) fn copy_card_text(&mut self, text: &str, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
        self.card.mark_copied();
        cx.notify();
    }

    fn cursor_index(&self) -> Option<usize> {
        let sha = self.card.cursor().or(self.graph_selected.as_deref())?;
        self.graph.commit_rank(sha, &self.graph_query)
    }

    pub(super) fn graph_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(key) = CardKey::of(&event.keystroke) else {
            return;
        };
        let current = self.cursor_index();
        let focused = current.and_then(|index| self.graph.sha_ranked(index, &self.graph_query));
        let focused = focused.map(str::to_owned);
        match (key, focused) {
            (CardKey::Dismiss, _) => self.dismiss_commit_card(cx),
            (CardKey::Open, Some(sha)) => {
                self.pin_commit_card(sha, cx);
            }
            (CardKey::Select, Some(sha)) => {
                if let Some((_, parents)) = self.graph.locate(&sha) {
                    self.choose_commit(&sha, parents, SelectionGesture::Replace, cx);
                }
            }
            (CardKey::Move(movement), _) => {
                let total = self.graph.commit_count(&self.graph_query);
                let Some(target) = cursor_target(movement, current, total) else {
                    return;
                };
                let Some(sha) = self.graph.sha_ranked(target, &self.graph_query).map(str::to_owned)
                else {
                    return;
                };
                let Some(row) = self.graph.display_index(&sha, &self.graph_query) else {
                    return;
                };
                self.card.dismiss();
                self.card.set_cursor(Some(sha));
                let viewport = f32::from(self.graph_scroll.bounds().size.height);
                let offset = -f32::from(self.graph_scroll.offset().y);
                let target_offset =
                    scroll_into_view(row, theme::COMMIT_ROW_HEIGHT_PX, viewport, offset);
                self.graph_scroll.set_offset(gpui::point(gpui::px(0.0), gpui::px(-target_offset)));
                cx.notify();
            }
            (CardKey::Open | CardKey::Select, None) => {}
        }
    }
}
