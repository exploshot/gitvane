use gpui::prelude::*;
use gpui::{ClickEvent, Context, Div, div};

use crate::atoms::{action_button, muted_text, section_title};
use crate::copy;
use crate::element_ids::{
    DASHBOARD_ROWS_SELECTOR, UNDO_REMOVE_ACTION_ID, UNDO_REMOVE_ACTION_SELECTOR,
};
use crate::organisms::{CardActionHandler, repository_card};
use crate::views::DashboardView;

impl DashboardView {
    pub(super) fn render_recents(&self, cx: &Context<Self>) -> Div {
        let cards = self
            .model
            .rows
            .iter()
            .map(|row| {
                repository_card(row, self.reopening.contains(&row.path), |action| {
                    let path = row.path.clone();
                    let handler: CardActionHandler =
                        Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.run_row_action(action, path.clone(), cx);
                        }));
                    handler
                })
            })
            .collect::<Vec<_>>();
        let empty = cards.is_empty();
        let undo = self.last_removed.is_some().then(|| {
            div().debug_selector(|| UNDO_REMOVE_ACTION_SELECTOR.to_owned()).child(action_button(
                UNDO_REMOVE_ACTION_ID,
                copy::UNDO_REMOVE,
                true,
                cx.listener(|this, _: &ClickEvent, _, cx| this.restore_last_removed(cx)),
            ))
        });
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(section_title(copy::RECENT_TITLE))
                    .children(undo),
            )
            .children(empty.then(|| muted_text(copy::RECENT_EMPTY)))
            .child(
                div()
                    .debug_selector(|| DASHBOARD_ROWS_SELECTOR.to_owned())
                    .flex()
                    .flex_col()
                    .gap_3()
                    .children(cards),
            )
    }
}
