use gpui::prelude::*;
use gpui::{ClickEvent, Context, Div, KeyDownEvent, MouseButton, MouseDownEvent, div};
use workspace_runtime::dashboard_filter::{EmptyReason, RecentScope};

use crate::atoms::{search_field, section_title};
use crate::copy;
use crate::element_ids::{
    DASHBOARD_ROWS_SELECTOR, PILL_ATTENTION_ID, PILL_ATTENTION_SELECTOR, PILL_STATUS_ISSUES_ID,
    PILL_STATUS_ISSUES_SELECTOR, RECENTS_EMPTY_SELECTOR, SEARCH_FIELD_ID, SEARCH_FIELD_SELECTOR,
};
use crate::molecules::{empty_state, filter_pill};
use crate::organisms::{CardActionHandler, repository_card};
use crate::views::DashboardView;

type EmptyLine = (&'static str, Option<&'static str>);

fn empty_copy(reason: EmptyReason) -> Option<EmptyLine> {
    let line = match reason {
        EmptyReason::Loading => (copy::CHECKING, None),
        EmptyReason::NoRepositories => (copy::RECENT_EMPTY, Some(copy::RECENT_EMPTY_DETAIL)),
        EmptyReason::AttentionChecking => return None,
        EmptyReason::StatusFilterClear => (copy::EMPTY_STATUS_CLEAR, None),
        EmptyReason::AttentionClear => (copy::EMPTY_ATTENTION_CLEAR, None),
        EmptyReason::AttentionPartiallyClear => (copy::EMPTY_ATTENTION_PARTIAL, None),
        EmptyReason::AttentionUnavailable => (copy::EMPTY_ATTENTION_UNAVAILABLE, None),
        EmptyReason::NoMatches => (copy::EMPTY_NO_MATCHES, None),
    };
    Some(line)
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
                copy::pill_label(copy::PILL_STATUS_ISSUES, self.model.status_issue_count),
                scope == RecentScope::StatusIssues,
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.toggle_scope(RecentScope::StatusIssues, cx)
                }),
            ));
        let attention =
            div().debug_selector(|| PILL_ATTENTION_SELECTOR.to_owned()).child(filter_pill(
                PILL_ATTENTION_ID,
                copy::pill_label(copy::PILL_ATTENTION_ONLY, self.model.attention_count),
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
        let filters = (self.model.total_rows > 0).then(|| self.render_filters(search_focused, cx));
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(section_title(copy::RECENT_TITLE))
            .children(filters)
            .children(
                self.model
                    .empty
                    .map(|reason| match empty_copy(reason) {
                        Some((line, detail)) => empty_state(line, detail, RECENTS_EMPTY_SELECTOR),
                        None => div(),
                    }),
            )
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
