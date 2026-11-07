use gpui::prelude::*;
use gpui::{ClickEvent, Context, Div, KeyDownEvent, MouseButton, MouseDownEvent, div};
use workspace_runtime::dashboard_filter::{EmptyReason, RecentScope};

use crate::atoms::{action_button, search_field, section_title};
use crate::copy;
use crate::element_ids::{
    DASHBOARD_ROWS_SELECTOR, PILL_ATTENTION_ID, PILL_ATTENTION_SELECTOR, PILL_STATUS_ISSUES_ID,
    PILL_STATUS_ISSUES_SELECTOR, SEARCH_FIELD_ID, SEARCH_FIELD_SELECTOR, SHOW_ALL_ACTION_ID,
    SHOW_ALL_ACTION_SELECTOR,
};
use crate::molecules::{empty_state, filter_pill};
use crate::organisms::{CardActionHandler, repository_card};
use crate::views::DashboardView;

fn empty_copy(reason: EmptyReason) -> &'static str {
    match reason {
        EmptyReason::Loading => copy::EMPTY_LOADING,
        EmptyReason::NoRepositories => copy::RECENT_EMPTY,
        EmptyReason::AttentionChecking => copy::EMPTY_ATTENTION_CHECKING,
        EmptyReason::StatusFilterClear => copy::EMPTY_STATUS_CLEAR,
        EmptyReason::AttentionClear => copy::EMPTY_ATTENTION_CLEAR,
        EmptyReason::AttentionPartiallyClear => copy::EMPTY_ATTENTION_PARTIAL,
        EmptyReason::AttentionUnavailable => copy::EMPTY_ATTENTION_UNAVAILABLE,
        EmptyReason::NoMatches => copy::EMPTY_NO_MATCHES,
    }
}

impl DashboardView {
    fn render_filters(&self, search_focused: bool, cx: &Context<Self>) -> Div {
        let scope = self.filter().scope;
        let search = div().debug_selector(|| SEARCH_FIELD_SELECTOR.to_owned()).child(
            search_field(
                SEARCH_FIELD_ID,
                &self.filter().query,
                copy::SEARCH_PLACEHOLDER,
                search_focused,
            )
            .track_focus(&self.search_focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    window.focus(&this.search_focus, cx)
                }),
            )
            .on_key_down(
                cx.listener(|this, event: &KeyDownEvent, _, cx| this.search_key(event, cx)),
            ),
        );
        let issues =
            div().debug_selector(|| PILL_STATUS_ISSUES_SELECTOR.to_owned()).child(filter_pill(
                PILL_STATUS_ISSUES_ID,
                copy::PILL_STATUS_ISSUES,
                scope == RecentScope::StatusIssues,
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.toggle_scope(RecentScope::StatusIssues, cx)
                }),
            ));
        let attention =
            div().debug_selector(|| PILL_ATTENTION_SELECTOR.to_owned()).child(filter_pill(
                PILL_ATTENTION_ID,
                copy::PILL_ATTENTION_ONLY,
                scope == RecentScope::AttentionOnly,
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.toggle_scope(RecentScope::AttentionOnly, cx)
                }),
            ));
        div().flex().flex_wrap().items_center().gap_2().child(search).child(issues).child(attention)
    }

    pub(super) fn render_recents(&self, search_focused: bool, cx: &Context<Self>) -> Div {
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
        let show_all = (self.model.more_available || self.filter().show_all).then(|| {
            let label = if self.filter().show_all { copy::SHOW_PREVIEW } else { copy::SHOW_ALL };
            div().debug_selector(|| SHOW_ALL_ACTION_SELECTOR.to_owned()).child(action_button(
                SHOW_ALL_ACTION_ID,
                label,
                true,
                cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_show_all(cx)),
            ))
        });
        let filters = (self.model.total_rows > 0).then(|| self.render_filters(search_focused, cx));
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(section_title(copy::RECENT_TITLE))
            .children(filters)
            .children(self.model.empty.map(|reason| empty_state(empty_copy(reason))))
            .child(
                div()
                    .debug_selector(|| DASHBOARD_ROWS_SELECTOR.to_owned())
                    .flex()
                    .flex_col()
                    .gap_3()
                    .children(cards),
            )
            .children(show_all)
    }
}
