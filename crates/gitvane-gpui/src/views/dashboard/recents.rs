use std::collections::HashSet;

use gpui::prelude::*;
use gpui::{ClickEvent, Context, Div, KeyDownEvent, MouseButton, MouseDownEvent, div, px};
use workspace_runtime::dashboard::RowFailureSource;
use workspace_runtime::dashboard_actions::RecentAction;
use workspace_runtime::dashboard_filter::{EmptyReason, RecentScope};
use workspace_runtime::dashboard_view::ViewFilter;

use crate::atoms::{BadgeTone, SurfaceVariant, badge, search_field, surface, text_action};
use crate::copy;
use crate::element_ids::{
    DASHBOARD_ROWS_SELECTOR, RECENTS_EMPTY_SELECTOR, REFRESH_ACTION_ID, REFRESH_ACTION_SELECTOR,
    SCOPE_CLEAR_ID, SCOPE_CLEAR_SELECTOR, SEARCH_FIELD_ID, SEARCH_FIELD_SELECTOR,
    SHOW_ALL_ACTION_ID, SHOW_ALL_ACTION_SELECTOR,
};
use crate::molecules::{column_labels, empty_state, panel_header};
use crate::organisms::{RepositoryRowHandlers, repository_row};
use crate::theme;
use crate::views::DashboardView;

type EmptyLine = (&'static str, Option<&'static str>);

fn empty_copy(reason: EmptyReason) -> Option<EmptyLine> {
    match reason {
        EmptyReason::Loading => None,
        EmptyReason::NoRepositories => Some((copy::RECENT_EMPTY, Some(copy::RECENT_EMPTY_DETAIL))),
        EmptyReason::StatusFilterClear => Some((copy::EMPTY_STATUS_CLEAR, None)),
        EmptyReason::ViewEmpty => Some((copy::RECENT_FILTER_EMPTY, None)),
        EmptyReason::NoMatches => Some((copy::EMPTY_NO_MATCHES, None)),
    }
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
        let (label, count) = if status_scope {
            (copy::STATUS_FILTER, self.model.status_issue_count)
        } else {
            let paths: HashSet<&str> = self
                .model
                .groups
                .iter()
                .flat_map(|group| group.items.iter().map(|item| item.path.as_str()))
                .collect();
            (copy::SUMMARY_ATTENTION, paths.len())
        };
        (status_scope || attention_view).then(|| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(badge(copy::filter_pill(label, count), BadgeTone::Warning))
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
                copy::REFRESH,
                !refreshing,
                cx.listener(|this, _: &ClickEvent, _, _| {
                    this.user_refresh = true;
                    this.runtime.refresh();
                }),
            ))
        })
    }

    fn render_show_all(&self, cx: &Context<Self>) -> Option<Div> {
        (self.model.preview_truncated || self.model.preview_expanded).then(|| {
            let label = if self.model.preview_expanded {
                copy::SHOW_FEWER_REPOSITORIES
            } else {
                copy::SHOW_ALL_REPOSITORIES
            };
            div().debug_selector(|| SHOW_ALL_ACTION_SELECTOR.to_owned()).child(text_action(
                SHOW_ALL_ACTION_ID,
                label,
                true,
                cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_show_all(cx)),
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
                this.run_row_action(action, primary_path.clone(), RowFailureSource::Open, cx)
            })),
            remove: Box::new(cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                this.remove_from_menu(remove_path.clone(), cx)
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
        surface(SurfaceVariant::Standard)
            .child(
                panel_header(copy::RECENT_TITLE)
                    .children(self.render_show_all(cx))
                    .children(self.render_refresh(cx)),
            )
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
