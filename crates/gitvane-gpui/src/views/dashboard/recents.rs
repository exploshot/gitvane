use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{ClickEvent, Context, Div, Stateful, div, px};
use workspace_runtime::dashboard::RowFailureSource;
use workspace_runtime::dashboard_filter::EmptyReason;

use crate::atoms::{
    ButtonKind, SurfaceVariant, button, press, press_if, scroll_column, surface, tab_reachable,
    text_action,
};
use crate::copy;
use crate::element_ids::{
    DASHBOARD_RECENTS_SCROLL_ID, DASHBOARD_ROWS_SELECTOR, RECENTS_CLONE_ID, RECENTS_EMPTY_SELECTOR,
    RECENTS_OPEN_ID, REPOSITORIES_PANEL_SELECTOR, SHOW_ALL_ACTION_ID, SORT_ACTIVITY_ID,
    SORT_NAME_ID,
};
use crate::model::RowView;
use crate::molecules::{empty_state, panel_header};
use crate::organisms::{RepositoryRowHandlers, repository_row};
use crate::theme;
use crate::views::{DashboardEvent, DashboardView};

type EmptyLine = (&'static str, Option<&'static str>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RepositorySort {
    Activity,
    Name,
}

fn empty_copy(reason: EmptyReason) -> Option<EmptyLine> {
    match reason {
        EmptyReason::Loading => None,
        EmptyReason::NoRepositories => Some((copy::RECENT_EMPTY, Some(copy::RECENT_EMPTY_DETAIL))),
        EmptyReason::NoMatches => Some((copy::EMPTY_NO_MATCHES, None)),
    }
}

impl DashboardView {
    fn render_show_all(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        (self.model.preview_truncated || self.model.preview_expanded).then(|| {
            let label = if self.model.preview_expanded {
                copy::SHOW_FEWER
            } else {
                copy::SHOW_ALL_REPOSITORIES
            };
            text_action(
                SHOW_ALL_ACTION_ID,
                label,
                press(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_show_all(cx))),
            )
        })
    }

    fn render_sort(&self, cx: &Context<Self>) -> Div {
        let toggle = |id, label, sort: RepositorySort, cx: &Context<Self>| {
            text_action(
                id,
                label,
                press_if(
                    self.repository_sort != sort,
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.repository_sort = sort;
                        cx.notify();
                    }),
                ),
            )
        };
        layout::inline(layout::NORMAL)
            .child(toggle(SORT_ACTIVITY_ID, copy::SORT_ACTIVITY, RepositorySort::Activity, cx))
            .child(toggle(SORT_NAME_ID, copy::SORT_NAME, RepositorySort::Name, cx))
    }

    fn sorted_rows(&self) -> Vec<&RowView> {
        let mut rows: Vec<&RowView> = self.model.rows.iter().collect();
        if self.repository_sort == RepositorySort::Name {
            rows.sort_by_cached_key(|row| row.title.to_lowercase());
        }
        rows.sort_by_key(|row| !self.pinned.contains(&row.path));
        rows
    }

    pub(super) fn render_recents(&self, cx: &Context<Self>) -> Div {
        let rows = self.sorted_rows().into_iter().map(|row| {
            let (action, path, removed) = (row.actions.primary, row.path.clone(), row.path.clone());
            let relocated = row.path.clone();
            let pinned_path = row.path.clone();
            repository_row(
                row,
                self.reopening.contains(&row.path),
                self.pinned.contains(&row.path),
                RepositoryRowHandlers {
                    primary: Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.run_row_action(action, path.clone(), RowFailureSource::Open, cx)
                    })),
                    toggle_pin: Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.toggle_pin(pinned_path.clone(), cx)
                    })),
                    relocate: Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.relocate_row(relocated.clone(), cx)
                    })),
                    remove: Box::new(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        window.focus(&this.queue_focus, cx);
                        this.remove_recent(removed.clone(), cx)
                    })),
                },
                (&self.row_focus, cx),
            )
        });
        let padded = |element: Div| element.px(px(theme::SPACE_16_PX)).pb_3();
        let starts = (self.model.empty == Some(EmptyReason::NoRepositories)).then(|| {
            let open = button(
                ButtonKind::Primary,
                RECENTS_OPEN_ID,
                copy::WELCOME_OPEN,
                press(cx.listener(|this, _: &ClickEvent, _, cx| this.pick_and_open(cx))),
            );
            let clone = button(
                ButtonKind::Secondary,
                RECENTS_CLONE_ID,
                copy::SOURCE_CLONE,
                press(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(DashboardEvent::OpenClone))),
            );
            layout::row(layout::NORMAL).child(tab_reachable(open)).child(tab_reachable(clone))
        });
        let empty = self.model.empty.and_then(empty_copy).map(|(line, detail)| {
            padded(div()).child(empty_state(line, detail, RECENTS_EMPTY_SELECTOR)).children(starts)
        });
        surface(SurfaceVariant::Standard)
            .debug_selector(|| REPOSITORIES_PANEL_SELECTOR.to_owned())
            .flex_1()
            .flex_grow(theme::DASHBOARD_RECENTS_GROW)
            .min_h_0()
            .child(
                panel_header(copy::REPOSITORIES_TITLE)
                    .child(self.render_sort(cx))
                    .children(self.render_show_all(cx)),
            )
            .children(empty)
            .child(
                scroll_column(DASHBOARD_RECENTS_SCROLL_ID).child(
                    div()
                        .debug_selector(|| DASHBOARD_ROWS_SELECTOR.to_owned())
                        .flex()
                        .flex_col()
                        .children(rows),
                ),
            )
    }
}
