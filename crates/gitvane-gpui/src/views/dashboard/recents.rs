use gpui::prelude::*;
use gpui::{ClickEvent, Context, Div, KeyDownEvent, MouseButton, MouseDownEvent, div, px};
use workspace_runtime::dashboard_actions::RecentAction;
use workspace_runtime::dashboard_filter::{EmptyReason, RecentScope};
use workspace_runtime::dashboard_view::ViewFilter;

use crate::atoms::{muted_text, panel, search_field, text_action};
use crate::copy;
use crate::element_ids::{
    DASHBOARD_ROWS_SELECTOR, RECENTS_EMPTY_SELECTOR, REFRESH_ACTION_ID, REFRESH_ACTION_SELECTOR,
    SCOPE_CLEAR_ID, SCOPE_CLEAR_SELECTOR, SEARCH_FIELD_ID, SEARCH_FIELD_SELECTOR,
};
use crate::molecules::{column_labels, empty_state, panel_header};
use crate::organisms::{RepositoryRowHandlers, repository_row};
use crate::theme;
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
        EmptyReason::ViewEmpty => (copy::RECENT_FILTER_EMPTY, None),
        EmptyReason::NoMatches => (copy::EMPTY_NO_MATCHES, None),
    };
    Some(line)
}

impl DashboardView {
    fn render_search(&self, search_focused: bool, cx: &Context<Self>) -> Div {
        div().debug_selector(|| SEARCH_FIELD_SELECTOR.to_owned()).child(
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
        )
    }

    fn render_scope_strip(&self, cx: &Context<Self>) -> Option<Div> {
        let status_scope = self.filter().scope == RecentScope::StatusIssues;
        let attention_view = self.filter().view == ViewFilter::Attention;
        (status_scope || attention_view).then(|| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(muted_text(copy::STATUS_FILTER))
                .child(div().debug_selector(|| SCOPE_CLEAR_SELECTOR.to_owned()).child(text_action(
                    SCOPE_CLEAR_ID,
                    copy::CLEAR_STATUS_FILTER,
                    true,
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if status_scope {
                            this.toggle_scope(RecentScope::StatusIssues, cx);
                        } else {
                            this.select_filter(ViewFilter::Repositories, cx);
                        }
                    }),
                )))
        })
    }

    fn render_refresh(&self, cx: &Context<Self>) -> Option<Div> {
        let refreshing = self.model.refreshing;
        (self.model.total_rows > 0).then(|| {
            div().debug_selector(|| REFRESH_ACTION_SELECTOR.to_owned()).child(text_action(
                REFRESH_ACTION_ID,
                if refreshing { copy::REFRESHING } else { copy::REFRESH },
                !refreshing,
                cx.listener(|this, _: &ClickEvent, _, _| this.runtime.refresh()),
            ))
        })
    }

    fn row_handlers(
        &self,
        action: RecentAction,
        path: &str,
        cx: &Context<Self>,
    ) -> RepositoryRowHandlers {
        let (primary_path, remove_path, toggle_path) =
            (path.to_owned(), path.to_owned(), path.to_owned());
        RepositoryRowHandlers {
            primary: Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.run_row_action(action, primary_path.clone(), cx)
            })),
            remove: Box::new(cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                this.run_row_action(RecentAction::Remove, remove_path.clone(), cx)
            })),
            toggle_menu: Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.toggle_menu(toggle_path.clone(), cx)
            })),
            dismiss_menu: Box::new(
                cx.listener(|this, _: &MouseDownEvent, _, cx| this.close_menu(cx)),
            ),
        }
    }

    pub(super) fn render_recents(&self, search_focused: bool, cx: &Context<Self>) -> Div {
        let rows = self.model.rows.iter().map(|row| {
            repository_row(
                row,
                self.reopening.contains(&row.path),
                self.menu_open.as_deref() == Some(row.path.as_str()),
                self.row_handlers(row.actions.primary, &row.path, cx),
            )
        });
        let padded = |element: Div| element.px(px(theme::PANEL_PADDING_X_PX)).pb_3();
        let search = (self.model.total_rows > 0)
            .then(|| padded(div()).child(self.render_search(search_focused, cx)));
        let strip = self.render_scope_strip(cx).map(padded);
        let empty = self.model.empty.and_then(empty_copy).map(|(line, detail)| {
            padded(div()).child(empty_state(line, detail, RECENTS_EMPTY_SELECTOR))
        });
        panel()
            .child(panel_header(copy::RECENT_TITLE).children(self.render_refresh(cx)))
            .children(search)
            .children(strip)
            .children(empty)
            .children((!self.model.rows.is_empty()).then(column_labels))
            .child(
                div()
                    .debug_selector(|| DASHBOARD_ROWS_SELECTOR.to_owned())
                    .flex()
                    .flex_col()
                    .children(rows),
            )
    }
}
