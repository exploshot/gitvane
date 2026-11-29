use gpui::prelude::*;
use gpui::{ClickEvent, Context, Div, KeyDownEvent, SharedString, Stateful, Window, div, px, rgb};

use super::{DashboardEvent, DashboardView};
use crate::atoms::{
    ButtonKind, SurfaceVariant, badge, button, count_badge, icon, meta_text, surface, tab_pill,
    text_action,
};
use crate::copy;
use crate::element_ids::{
    KEY_ENTER, KEY_J, KEY_K, QUEUE_EMPTY_SELECTOR, QUEUE_FOOTER_ID, QUEUE_FOOTER_SELECTOR,
    QUEUE_SELECTOR, queue_action_selector, queue_filter_selector, queue_row_selector,
};
use crate::model::{
    MultiplanChoice, PullRequestSummaryState, QueueGroup, QueueItem, SourceState, agent_items,
    check_items, plan_items, review_item,
};
use crate::molecules::{empty_state, panel_header};
use crate::theme;

impl DashboardView {
    fn pull_request_state(&self, cx: &gpui::App) -> Option<PullRequestSummaryState> {
        self.pull_requests.as_ref()?.read(cx).summary_state()
    }

    pub(super) fn programme_state(&self, cx: &gpui::App) -> SourceState<Vec<MultiplanChoice>> {
        match &self.pull_requests {
            Some(panel) => panel.read(cx).programme_choices(),
            None => SourceState::Idle,
        }
    }

    fn queue_items(&self, cx: &gpui::App) -> Vec<QueueItem> {
        let review = match self.pull_request_state(cx) {
            Some(PullRequestSummaryState::Ready(counts)) => {
                review_item(counts.review_requested as usize)
            }
            Some(PullRequestSummaryState::Loading) | None => None,
        };
        let checks = match self.pull_requests.as_ref().and_then(|panel| panel.read(cx).loaded()) {
            Some(loaded) => check_items(loaded),
            None => Vec::new(),
        };
        let plans = match self.programme_state(cx) {
            SourceState::Ready(choices) => plan_items(&choices),
            SourceState::Idle | SourceState::Loading | SourceState::Failed => Vec::new(),
        };
        let agents = match &self.agent_runs {
            SourceState::Ready(runs) => agent_items(runs),
            SourceState::Idle | SourceState::Loading | SourceState::Failed => Vec::new(),
        };
        let mut items: Vec<QueueItem> = self
            .model
            .queue
            .iter()
            .cloned()
            .chain(review)
            .chain(checks)
            .chain(plans)
            .chain(agents)
            .collect();
        items.sort_by_key(|item| item.kind);
        items
    }

    fn visible_queue(&self, cx: &gpui::App) -> Vec<QueueItem> {
        let group = self.queue_group;
        self.queue_items(cx).into_iter().filter(|item| group.admits(item.kind)).collect()
    }

    pub(super) fn queue_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.search_focused(window, cx) {
            return;
        }
        let items = self.visible_queue(cx);
        let last = items.len().saturating_sub(1);
        let selected = self.queue_selected.min(last);
        match event.keystroke.key.as_str() {
            KEY_J => self.queue_selected = (selected + 1).min(last),
            KEY_K => self.queue_selected = selected.saturating_sub(1),
            KEY_ENTER if self.queue_focus.is_focused(window) => {
                if let Some(item) = items.get(selected) {
                    self.run_queue_target(item.target.clone(), cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn render_queue_filters(&self, items: &[QueueItem], cx: &Context<Self>) -> Div {
        let chips = QueueGroup::ORDERED.into_iter().enumerate().map(|(index, group)| {
            let count = items.iter().filter(|item| group.admits(item.kind)).count();
            let chip: Stateful<Div> = div()
                .id(SharedString::from(queue_filter_selector(index)))
                .debug_selector(move || queue_filter_selector(index))
                .flex()
                .items_center()
                .gap_2()
                .cursor_pointer()
                .text_sm()
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.queue_group = group;
                    this.queue_selected = 0;
                    cx.notify();
                }))
                .child(group.label())
                .child(count_badge(SharedString::from(count.to_string())));
            tab_pill(chip, self.queue_group == group)
        });
        div().flex().flex_wrap().gap_2().px(px(theme::PANEL_PADDING_X_PX)).pb_3().children(chips)
    }

    fn render_queue_row(
        &self,
        index: usize,
        item: &QueueItem,
        selected: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let target = item.target.clone();
        let palette = theme::palette();
        let row_selector = queue_row_selector(index);
        let action_selector = queue_action_selector(index);
        let meta = copy::queue_meta(&item.source, item.age.as_deref());
        div()
            .id(SharedString::from(row_selector.clone()))
            .debug_selector(move || row_selector)
            .flex()
            .items_center()
            .gap_3()
            .px(px(theme::PANEL_PADDING_X_PX))
            .py(px(palette.row_padding_y_px))
            .border_t_1()
            .border_color(rgb(palette.panel_border))
            .when(selected, |row| row.shadow(vec![theme::focus_ring_shadow()]))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(theme::QUEUE_ROW_ICON_PX))
                    .rounded_md()
                    .bg(rgb(palette.surface))
                    .child(icon(item.kind.icon(), item.kind.tone().color())),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(badge(item.kind.label(), item.kind.tone()))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_sm()
                                    .child(SharedString::from(item.text.clone())),
                            ),
                    )
                    .child(meta_text(SharedString::from(meta))),
            )
            .child(button(
                ButtonKind::Secondary,
                SharedString::from(action_selector),
                SharedString::from(item.action.clone()),
                true,
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.run_queue_target(target.clone(), cx)
                }),
            ))
    }

    fn render_queue_footer(&self, cx: &Context<Self>) -> Div {
        let line = match self.pull_request_state(cx) {
            Some(PullRequestSummaryState::Ready(counts)) => SharedString::from(copy::queue_footer(
                counts.review_requested as usize,
                counts.authored as usize,
            )),
            Some(PullRequestSummaryState::Loading) => copy::QUEUE_FOOTER_LOADING.into(),
            None => copy::QUEUE_FOOTER_UNAVAILABLE.into(),
        };
        div()
            .debug_selector(|| QUEUE_FOOTER_SELECTOR.to_owned())
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .px(px(theme::PANEL_PADDING_X_PX))
            .py_2()
            .border_t_1()
            .border_color(rgb(theme::palette().panel_border))
            .child(meta_text(line))
            .child(text_action(
                QUEUE_FOOTER_ID,
                copy::QUEUE_ACTION_INBOX,
                true,
                cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(DashboardEvent::ShowPullRequests)),
            ))
    }

    pub(super) fn render_queue(&self, focused: bool, cx: &Context<Self>) -> Div {
        let all_items = self.queue_items(cx);
        let group = self.queue_group;
        let items: Vec<&QueueItem> =
            all_items.iter().filter(|item| group.admits(item.kind)).collect();
        let selected = self.queue_selected.min(items.len().saturating_sub(1));
        let body = if !self.model.queue_settled {
            div().px(px(theme::PANEL_PADDING_X_PX)).pb_3().child(meta_text(copy::QUEUE_LOADING))
        } else if items.is_empty() {
            let line = if self.queue_group == QueueGroup::All {
                copy::QUEUE_EMPTY
            } else {
                copy::QUEUE_EMPTY_GROUP
            };
            div().px(px(theme::PANEL_PADDING_X_PX)).child(empty_state(
                line,
                None,
                QUEUE_EMPTY_SELECTOR,
            ))
        } else {
            div().flex().flex_col().children(items.iter().copied().enumerate().map(
                |(index, item)| {
                    self.render_queue_row(index, item, focused && index == selected, cx)
                },
            ))
        };
        surface(SurfaceVariant::Standard)
            .debug_selector(|| QUEUE_SELECTOR.to_owned())
            .child(panel_header(copy::QUEUE_TITLE))
            .child(self.render_queue_filters(&all_items, cx))
            .child(body)
            .child(self.render_queue_footer(cx))
    }
}
