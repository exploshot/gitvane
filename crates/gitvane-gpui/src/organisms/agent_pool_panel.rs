use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div};

use crate::atoms::{BadgeTone, IconName, badge, muted_text, section_title};
use crate::copy;
use crate::element_ids::{AGENT_POOL_PANEL_SELECTOR, AGENT_POOL_STATE_SELECTOR};
use crate::model::{AgentEnvironmentModel, PoolRow, PoolView};
use crate::molecules::{centred_empty_state, inspector_field_row};
use crate::theme;
use gpui_base::v_flex;

fn account_row(row: &PoolRow) -> Div {
    let (label, tone) = if row.enabled {
        (copy::AGENT_POOL_ENABLED, BadgeTone::Success)
    } else {
        (copy::AGENT_POOL_DISABLED, BadgeTone::Neutral)
    };
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            v_flex()
                .min_w_0()
                .child(div().truncate().child(SharedString::from(row.label.clone())))
                .child(muted_text(SharedString::from(row.meta.clone()))),
        )
        .child(badge(label, tone))
}

fn state(icon: IconName, title: &'static str, detail: &'static str) -> Div {
    centred_empty_state(icon, title, detail, AGENT_POOL_STATE_SELECTOR)
}

pub fn agent_pool_panel(model: &AgentEnvironmentModel) -> AnyElement {
    let body = match model.pool_view() {
        PoolView::Pending => {
            state(IconName::Info, copy::AGENT_ENV_PENDING_TITLE, copy::AGENT_POOL_PENDING)
        }
        PoolView::Unreadable => {
            state(IconName::Info, copy::AGENT_POOL_UNREADABLE_TITLE, copy::AGENT_POOL_UNREADABLE)
        }
        PoolView::Empty => {
            state(IconName::Bot, copy::AGENT_POOL_EMPTY_TITLE, copy::AGENT_POOL_EMPTY)
        }
        PoolView::Ready { facts, rows } => {
            v_flex()
                .gap_2()
                .child(section_title(copy::AGENT_POOL_FACTS_TITLE))
                .children(facts.into_iter().map(|(label, value)| {
                    inspector_field_row(label, SharedString::from(value), None)
                }))
                .child(section_title(copy::AGENT_POOL_ACCOUNTS_TITLE))
                .children(rows.iter().map(account_row))
                .child(muted_text(copy::AGENT_POOL_READ_ONLY))
        }
    };
    v_flex()
        .debug_selector(|| AGENT_POOL_PANEL_SELECTOR.to_owned())
        .gap(gpui::px(theme::AGENT_INSPECTOR_GAP_PX))
        .child(body)
        .into_any_element()
}
