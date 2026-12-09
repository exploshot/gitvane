use gpui::prelude::*;
use gpui::{Div, Role, SharedString, div};

use crate::atoms::{
    ActionHandler, BadgeTone, IconButtonKind, IconName, TooltipExt, action_click, badge, icon,
    icon_button, muted_text, named, press,
};
use crate::copy;
use crate::element_ids::{
    DEPENDENCY_BANNER_ONLINE_ID, DEPENDENCY_BANNER_SCAN_ID, DEPENDENCY_BANNER_SELECTOR,
    DEPENDENCY_BANNER_SETTINGS_ID, DEPENDENCY_BANNER_TAG_ID,
};
use crate::model::{DependencyAction, DependencyBannerView};
use crate::molecules::banner_strip;

fn online_pill(online: bool) -> impl IntoElement {
    let (label, tone, hint) = if online {
        (copy::DEPENDENCY_ONLINE_ON, BadgeTone::Success, copy::DEPENDENCY_ONLINE_ENABLED_HINT)
    } else {
        (copy::DEPENDENCY_ONLINE_OFF, BadgeTone::Neutral, copy::DEPENDENCY_ONLINE_DISABLED_HINT)
    };
    named(div().id(DEPENDENCY_BANNER_ONLINE_ID), Role::Group, label)
        .hint(hint)
        .child(badge(label, tone))
}

pub fn dependency_banner(
    view: &DependencyBannerView,
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    let (tag, hint) = view.surface.tag();
    let scan = (view.online && view.surface.scannable()).then(|| {
        icon_button(
            DEPENDENCY_BANNER_SCAN_ID,
            IconName::ScanSearch,
            copy::DEPENDENCY_SCAN,
            IconButtonKind::Compact,
            press(action_click(on_action, DependencyAction::Scan)),
        )
    });
    banner_strip(DEPENDENCY_BANNER_SELECTOR)
        .child(div().flex_none().child(icon(view.status.icon, view.status.tone.color())))
        .child(
            div().min_w_0().truncate().child(muted_text(SharedString::from(view.summary.clone()))),
        )
        .child(
            named(div().id(DEPENDENCY_BANNER_TAG_ID), Role::Group, tag)
                .hint(hint)
                .child(badge(tag, BadgeTone::Neutral)),
        )
        .child(
            div()
                .ml_auto()
                .flex()
                .items_center()
                .gap_1()
                .child(online_pill(view.online))
                .children(scan)
                .child(icon_button(
                    DEPENDENCY_BANNER_SETTINGS_ID,
                    IconName::Settings,
                    copy::DEPENDENCY_SETTINGS,
                    IconButtonKind::Compact,
                    press(action_click(on_action, DependencyAction::OpenSettings)),
                )),
        )
}
