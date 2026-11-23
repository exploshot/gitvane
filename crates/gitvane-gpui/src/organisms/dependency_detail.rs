use gpui::prelude::*;
use gpui::{Div, ElementId, SharedString, Stateful, div, px, rgb};

use super::dependency_package_facts::{dependency_package_facts, lines};
use super::dependency_policy_form::PolicyHost;
use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, IconButtonKind, IconName, TooltipExt, action_click,
    badge, button, icon_button, mono_text, muted_text, outline_chip, pressable, section_title,
};
use crate::copy;
use crate::element_ids::{
    DEPENDENCIES_ORIGIN_ID, DEPENDENCY_DETAIL_CLOSE_ID, DEPENDENCY_DETAIL_SELECTOR,
    DEPENDENCY_ONLINE_PILL_ID, DEPENDENCY_REFRESH_ID, DEPENDENCY_SCAN_ID, DEPENDENCY_SETTINGS_ID,
    DEPENDENCY_SURFACE_PANE, DEPENDENCY_SYNC_ID,
};
use crate::model::{
    DependencyAction, DependencyDeltaDetailView, DependencyDetailHeadView, DependencyDetailView,
    DependencyOriginView,
};
use crate::molecules::{dependency_entry, dependency_status_icon};
use crate::theme;

fn origin_row(origin: &DependencyOriginView, on_action: &ActionHandler<DependencyAction>) -> Div {
    let line = SharedString::from(origin.line.clone());
    let body = if origin.openable {
        pressable(
            div().text_sm().text_color(rgb(theme::palette().accent)).child(line),
            DEPENDENCIES_ORIGIN_ID,
            true,
            action_click(on_action, DependencyAction::OpenOrigin),
        )
        .into_any_element()
    } else {
        muted_text(line).into_any_element()
    };
    div().flex().flex_col().child(section_title(copy::DEPENDENCY_ORIGIN_TITLE)).child(body)
}

fn online_pill(online: bool) -> impl IntoElement {
    let (label, tone, tooltip) = if online {
        (copy::DEPENDENCY_ONLINE_ON, BadgeTone::Success, copy::DEPENDENCY_ONLINE_ENABLED_TOOLTIP)
    } else {
        (copy::DEPENDENCY_ONLINE_OFF, BadgeTone::Neutral, copy::DEPENDENCY_ONLINE_DISABLED_TOOLTIP)
    };
    div()
        .id(ElementId::from(DEPENDENCY_ONLINE_PILL_ID))
        .debug_selector(|| DEPENDENCY_ONLINE_PILL_ID.to_owned())
        .hint(tooltip)
        .child(badge(label, tone))
}

fn chip_row(head: &DependencyDetailHeadView) -> Div {
    let ecosystem = if head.ecosystem == copy::DEPENDENCY_ECOSYSTEM_NPM {
        BadgeTone::Teal
    } else {
        BadgeTone::Warning
    };
    let relation = if head.direct {
        copy::DEPENDENCY_DETAIL_DIRECT
    } else {
        copy::DEPENDENCY_DETAIL_TRANSITIVE
    };
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_1()
        .child(outline_chip(head.ecosystem, ecosystem))
        .child(outline_chip(relation, BadgeTone::Neutral))
        .child(outline_chip(SharedString::from(head.manifest.clone()), BadgeTone::Neutral))
}

fn close_button(on_action: &ActionHandler<DependencyAction>) -> impl IntoElement {
    icon_button(
        DEPENDENCY_DETAIL_CLOSE_ID,
        IconName::X,
        copy::DEPENDENCY_DETAIL_CLOSE,
        IconButtonKind::Compact { enabled: true },
        action_click(on_action, DependencyAction::CloseDetail),
    )
}

fn pane_frame() -> Stateful<Div> {
    div()
        .debug_selector(|| DEPENDENCY_DETAIL_SELECTOR.to_owned())
        .id(DEPENDENCY_DETAIL_SELECTOR)
        .flex()
        .flex_col()
        .gap_2()
        .h_full()
        .p(px(theme::PANEL_PADDING_X_PX))
        .overflow_y_scroll()
}

pub fn dependency_delta_pane(
    view: &DependencyDeltaDetailView,
    on_action: &ActionHandler<DependencyAction>,
) -> Stateful<Div> {
    let heading = div()
        .flex()
        .items_center()
        .gap_2()
        .child(div().min_w_0().truncate().child(SharedString::from(view.name.clone())))
        .child(badge(view.kind.label(), view.kind.tone()))
        .child(div().ml_auto().child(close_button(on_action)));
    pane_frame()
        .child(heading)
        .children(view.blocks.iter().map(|(title, entries)| lines(title, entries)))
}

pub fn dependency_detail_pane(
    view: &DependencyDetailView,
    host: Option<PolicyHost<'_>>,
    on_action: &ActionHandler<DependencyAction>,
) -> Stateful<Div> {
    let heading = div()
        .flex()
        .items_center()
        .gap_2()
        .child(dependency_status_icon(DEPENDENCY_SURFACE_PANE, &view.name, view.status))
        .child(div().min_w_0().truncate().child(SharedString::from(view.name.clone())))
        .children(view.head.as_ref().map(|head| {
            mono_text(SharedString::from(head.version.clone()), theme::palette().text_muted)
        }))
        .child(
            div()
                .ml_auto()
                .flex()
                .items_center()
                .gap_2()
                .child(online_pill(view.online))
                .child(icon_button(
                    DEPENDENCY_SETTINGS_ID,
                    IconName::Settings,
                    copy::DEPENDENCY_SETTINGS,
                    IconButtonKind::Compact { enabled: true },
                    action_click(on_action, DependencyAction::OpenSettings),
                ))
                .child(close_button(on_action)),
        );
    let actions = div()
        .flex()
        .items_center()
        .gap_2()
        .child(button(
            ButtonKind::Secondary,
            DEPENDENCY_REFRESH_ID,
            copy::DEPENDENCY_REFRESH,
            true,
            action_click(on_action, DependencyAction::Refresh),
        ))
        .child(button(
            ButtonKind::Secondary,
            DEPENDENCY_SCAN_ID,
            copy::DEPENDENCY_SCAN,
            view.online,
            action_click(on_action, DependencyAction::Scan),
        ))
        .child(button(
            ButtonKind::Secondary,
            DEPENDENCY_SYNC_ID,
            copy::DEPENDENCY_SYNC,
            view.online,
            action_click(on_action, DependencyAction::SyncCorpus),
        ));
    pane_frame()
        .child(heading)
        .children(view.head.as_ref().map(chip_row))
        .child(div().flex().child(badge(view.status.text, view.status.tone)))
        .child(muted_text(SharedString::from(view.summary.clone())))
        .child(actions)
        .children(view.origin.as_ref().map(|origin| origin_row(origin, on_action)))
        .children(
            view.facts
                .as_ref()
                .zip(host)
                .map(|(facts, host)| dependency_package_facts(facts, host, on_action)),
        )
        .children(view.rows.iter().map(dependency_entry))
        .child(lines(copy::DEPENDENCY_COMPARE_TITLE, &view.comparison))
        .child(lines(copy::DEPENDENCY_EVIDENCE_TITLE, &view.evidence))
        .child(lines(copy::DEPENDENCY_CORPUS_TITLE, &view.corpus))
}
