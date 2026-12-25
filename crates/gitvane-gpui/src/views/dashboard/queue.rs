use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{ClickEvent, Context, Div, KeyDownEvent, SharedString, Stateful, Window, div, px, rgb};

use super::{DashboardEvent, DashboardView};
use crate::atoms::{
    ButtonKind, SurfaceVariant, TooltipExt, badge, button, count_badge, icon, meta_text,
    muted_text, press, press_if, scroll_column, secondary_button, surface, tab_pill, tab_reachable,
    text_action,
};
use crate::copy;
use crate::element_ids::{
    DASHBOARD_QUEUE_SCROLL_ID, QUEUE_CONNECT_ID, QUEUE_EMPTY_SELECTOR, QUEUE_FOOTER_ID,
    QUEUE_FOOTER_SELECTOR, QUEUE_RELEASE_OFFLINE_ID, QUEUE_SELECTOR, QUEUE_TAKE_OFFLINE_ID,
    queue_action_selector, queue_filter_selector, queue_row_selector,
};
use crate::model::{
    MultiplanChoice, PullRequestKey, PullRequestSummaryState, QueueGroup, QueueItem, SourceState,
    agent_items, cursor_target, plan_items, review_item,
};
use crate::molecules::{empty_state, offline_actions, panel_header};
use crate::theme::{self, ThemeStyle};
use crate::views::PullRequestPanel;
use gpui_base::v_flex;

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
            Some(PullRequestSummaryState::Ready(counts)) => review_item(counts.review_requested),
            Some(PullRequestSummaryState::Loading | PullRequestSummaryState::NotConnected)
            | None => None,
        };
        let checks =
            self.pull_requests.as_ref().map_or_else(Vec::new, |panel| panel.read(cx).check_items());
        let plans = plan_items(&self.programme_state(cx));
        let agents = agent_items(&self.agent_runs);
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

    fn has_review_targets(&self, cx: &gpui::App) -> bool {
        self.pull_requests.as_ref().is_some_and(|panel| panel.read(cx).has_review_targets())
    }

    fn update_review_queue(
        &self,
        cx: &mut Context<Self>,
        act: fn(&mut PullRequestPanel, &mut Context<PullRequestPanel>),
    ) {
        if let Some(panel) = &self.pull_requests {
            panel.update(cx, act);
        }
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
            self.list_keys.reset();
            return;
        }
        let Some(key) = self.list_keys.resolve(&event.keystroke) else {
            return;
        };
        let items = self.visible_queue(cx);
        let selected = self.queue_selected.min(items.len().saturating_sub(1));
        match key {
            PullRequestKey::Move(movement) => {
                if let Some(target) = cursor_target(movement, Some(selected), items.len()) {
                    self.queue_selected = target;
                }
            }
            PullRequestKey::Open if self.queue_focus.is_focused(window) => {
                if let Some(item) = items.get(selected) {
                    self.run_queue_target(item.target.clone(), cx);
                }
            }
            PullRequestKey::FocusSearch => self.focus_search(window, cx),
            PullRequestKey::Open | PullRequestKey::Escape => return,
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
                .gap_2()
                .cursor_pointer()
                .type_primary()
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.queue_group = group;
                    this.queue_selected = 0;
                    cx.notify();
                }))
                .child(group.label())
                .child(count_badge(SharedString::from(count.to_string())));
            tab_pill(chip, self.queue_group == group)
        });
        layout::wrap(layout::NORMAL).px(px(theme::SPACE_16_PX)).pb_3().children(chips)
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
            .px(px(theme::SPACE_16_PX))
            .py(px(palette.row_padding_y_px))
            .when(selected, |row| row.shadow(vec![theme::focus_ring_shadow()]))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(theme::QUEUE_ROW_ICON_PX))
                    .child(icon(item.kind.icon(), item.kind.tone().color())),
            )
            .child(
                layout::flexible()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        layout::inline(layout::NORMAL)
                            .child(badge(item.kind.label(), item.kind.tone()))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .type_primary()
                                    .child(SharedString::from(item.text.clone())),
                            ),
                    )
                    .child(meta_text(SharedString::from(meta))),
            )
            .child(secondary_button(
                SharedString::from(action_selector),
                SharedString::from(item.action.clone()),
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.run_queue_target(target.clone(), cx)
                }),
            ))
    }

    fn render_queue_connect(&self, cx: &Context<Self>) -> Option<Div> {
        let state = self.pull_request_state(cx);
        matches!(state, Some(PullRequestSummaryState::NotConnected)).then(|| {
            let connect = button(
                ButtonKind::Primary,
                QUEUE_CONNECT_ID,
                copy::FORGE_CONNECT,
                press(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.update_review_queue(cx, PullRequestPanel::request_accounts_settings)
                })),
            );
            layout::column(layout::NORMAL)
                .items_start()
                .px(px(theme::SPACE_16_PX))
                .pb_3()
                .child(muted_text(copy::QUEUE_CONNECT_LINE))
                .child(tab_reachable(connect))
        })
    }

    fn render_queue_footer(&self, cx: &Context<Self>) -> Div {
        let state = self.pull_request_state(cx);
        let unconnected = matches!(state, Some(PullRequestSummaryState::NotConnected));
        let line = match state {
            Some(PullRequestSummaryState::Ready(counts)) => meta_text(SharedString::from(
                copy::queue_footer(counts.review_requested, counts.authored),
            ))
            .into_any_element(),
            Some(PullRequestSummaryState::Loading) => {
                meta_text(copy::QUEUE_FOOTER_LOADING).into_any_element()
            }
            Some(PullRequestSummaryState::NotConnected) => div().into_any_element(),
            None => meta_text(copy::QUEUE_FOOTER_UNAVAILABLE).into_any_element(),
        };
        let inbox_empty = unconnected && self.without_repositories();
        div()
            .debug_selector(|| QUEUE_FOOTER_SELECTOR.to_owned())
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .px(px(theme::SPACE_16_PX))
            .py_2()
            .border_t_1()
            .border_color(rgb(theme::palette().panel_border))
            .child(line)
            .children(self.has_review_targets(cx).then(|| {
                offline_actions(
                    QUEUE_TAKE_OFFLINE_ID,
                    QUEUE_RELEASE_OFFLINE_ID,
                    press(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.update_review_queue(cx, PullRequestPanel::take_review_queue_offline)
                    })),
                    press(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.update_review_queue(cx, PullRequestPanel::release_review_queue_offline)
                    })),
                )
            }))
            .child(
                text_action(
                    QUEUE_FOOTER_ID,
                    copy::QUEUE_ACTION_INBOX,
                    press_if(
                        !inbox_empty,
                        cx.listener(|_, _: &ClickEvent, _, cx| {
                            cx.emit(DashboardEvent::ShowPullRequests)
                        }),
                    ),
                )
                .when(inbox_empty, |inbox| inbox.hint(copy::INBOX_EMPTY_REASON)),
            )
    }

    pub(super) fn render_queue(&self, focused: bool, cx: &Context<Self>) -> Div {
        let all_items = self.queue_items(cx);
        let group = self.queue_group;
        let items: Vec<&QueueItem> =
            all_items.iter().filter(|item| group.admits(item.kind)).collect();
        let selected = self.queue_selected.min(items.len().saturating_sub(1));
        let body = if !self.model.queue_settled {
            div().px(px(theme::SPACE_16_PX)).pb_3().child(meta_text(copy::QUEUE_LOADING))
        } else if items.is_empty() {
            let line = if self.queue_group == QueueGroup::All {
                copy::QUEUE_EMPTY
            } else {
                copy::QUEUE_EMPTY_GROUP
            };
            div().px(px(theme::SPACE_16_PX)).child(empty_state(line, None, QUEUE_EMPTY_SELECTOR))
        } else {
            v_flex().children(items.iter().copied().enumerate().map(|(index, item)| {
                self.render_queue_row(index, item, focused && index == selected, cx)
            }))
        };
        surface(SurfaceVariant::Standard)
            .debug_selector(|| QUEUE_SELECTOR.to_owned())
            .flex_1()
            .min_h_0()
            .child(panel_header(copy::QUEUE_TITLE))
            .child(self.render_queue_filters(&all_items, cx))
            .child(
                scroll_column(DASHBOARD_QUEUE_SCROLL_ID)
                    .child(body)
                    .children(self.render_queue_connect(cx)),
            )
            .child(self.render_queue_footer(cx))
    }
}
