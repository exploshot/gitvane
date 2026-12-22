use gpui::prelude::*;
use gpui::{Div, SharedString, WebViewHandle, WebViewNavigation, div, px, web_view};

use shared_types::preview::MAX_PREVIEW_ADAPTER_INSTANCES;

use super::preview_comparison_panel::{comparison_controls, preview_comparison_panel};
use super::provider_review::pane;
use super::pull_request_preview_panel::{pr_preview_panel, preview_controls};
use crate::atoms::{
    IconButtonKind, IconName, ScrollRegion, action_click, icon_button, muted_text, press,
};
use crate::copy;
use crate::element_ids::{
    REVIEW_PREVIEW_BACK_ID, REVIEW_PREVIEW_DETAILS_ID, REVIEW_PREVIEW_DOCK_SELECTOR,
    REVIEW_PREVIEW_FILE_NEXT_ID, REVIEW_PREVIEW_FILE_PREVIOUS_ID, REVIEW_PREVIEW_FORWARD_ID,
    REVIEW_PREVIEW_PAGE_SELECTOR, REVIEW_PREVIEW_RELOAD_ID, REVIEW_PREVIEW_SIDE_PREFIX,
};
use crate::model::{
    ComparisonView, PreviewAction, PreviewFileView, PreviewPanelView, PreviewSide, PreviewStep,
    RepositoryPullRequestsAction,
};
use crate::molecules::{
    HunkStep, HunkStepper, choice_segments, content_layout as layout, hunk_stepper,
    untitled_panel_header,
};
use crate::organisms::RepositoryPullRequestsHandler;
use crate::theme;

pub struct PreviewDock {
    pub side: PreviewSide,
    pub panel: PreviewPanelView,
    pub compared: bool,
    pub comparison: Option<ComparisonView>,
    pub page: Option<WebViewHandle>,
    pub file: Option<PreviewFileView>,
}

fn side_label(side: PreviewSide) -> &'static str {
    match side {
        PreviewSide::Base => copy::PREVIEW_BEFORE,
        PreviewSide::Head => copy::PREVIEW_AFTER,
    }
}

fn toolbar(dock: &PreviewDock, on_action: &RepositoryPullRequestsHandler) -> Div {
    let step = |id: &'static str, icon: IconName, label: &'static str, to: WebViewNavigation| {
        let action = RepositoryPullRequestsAction::Preview(dock.side, PreviewAction::Navigate(to));
        icon_button(
            id,
            icon,
            label,
            IconButtonKind::Compact,
            press(action_click(on_action, action)),
        )
    };
    let navigation = dock.page.is_some().then(|| {
        layout::inline(layout::COMPACT)
            .child(step(
                REVIEW_PREVIEW_BACK_ID,
                IconName::ChevronLeft,
                copy::PREVIEW_BACK,
                WebViewNavigation::Back,
            ))
            .child(step(
                REVIEW_PREVIEW_FORWARD_ID,
                IconName::ChevronRight,
                copy::PREVIEW_FORWARD,
                WebViewNavigation::Forward,
            ))
            .child(step(
                REVIEW_PREVIEW_RELOAD_ID,
                IconName::RefreshCw,
                copy::PREVIEW_RELOAD,
                WebViewNavigation::Reload,
            ))
    });
    let sides = dock.compared.then(|| {
        choice_segments(
            [PreviewSide::Base, PreviewSide::Head],
            dock.side,
            |index| SharedString::from(format!("{REVIEW_PREVIEW_SIDE_PREFIX}{index}")),
            side_label,
            |side| RepositoryPullRequestsAction::Preview(side, PreviewAction::Show),
            on_action,
        )
    });
    untitled_panel_header().children(sides).children(navigation)
}

fn file_places(
    file: &PreviewFileView,
    side: PreviewSide,
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    let locate = |step: PreviewStep| {
        let action = RepositoryPullRequestsAction::Preview(side, PreviewAction::Locate(step));
        press(action_click(on_action, action))
    };
    let limited = file
        .limited
        .then(|| muted_text(copy::preview_components_limited(MAX_PREVIEW_ADAPTER_INSTANCES)));
    layout::column(layout::COMPACT)
        .child(muted_text(file.path.clone()).min_w_0().truncate())
        .children(file.position.map(|(position, total)| {
            hunk_stepper(
                HunkStepper {
                    previous: HunkStep {
                        id: REVIEW_PREVIEW_FILE_PREVIOUS_ID,
                        label: copy::PREVIEW_FILE_PREVIOUS,
                    },
                    next: HunkStep {
                        id: REVIEW_PREVIEW_FILE_NEXT_ID,
                        label: copy::PREVIEW_FILE_NEXT,
                    },
                    position: copy::preview_file_position(position, total).into(),
                },
                (locate(PreviewStep::Previous), locate(PreviewStep::Next)),
            )
        }))
        .children(file.line.map(muted_text))
        .children(limited)
}

pub fn review_preview_dock(
    dock: &PreviewDock,
    width: f32,
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    let frame = pane(width).debug_selector(|| REVIEW_PREVIEW_DOCK_SELECTOR.to_owned());
    let frame = if dock.compared || dock.page.is_some() {
        frame.child(toolbar(dock, on_action))
    } else {
        frame
    };
    let comparison = dock.comparison.as_ref();
    let body = layout::column(layout::LOOSE).flex_1().min_h_0().p(px(theme::SPACE_16_PX));
    match &dock.page {
        Some(page) => frame.child(
            body.child(preview_controls(&dock.panel, dock.side, on_action))
                .children(comparison.map(|comparison| comparison_controls(comparison, on_action)))
                .children(dock.file.as_ref().map(|file| file_places(file, dock.side, on_action)))
                .child(
                    div()
                        .debug_selector(|| REVIEW_PREVIEW_PAGE_SELECTOR.to_owned())
                        .flex_1()
                        .min_h_0()
                        .child(web_view(page).size_full()),
                ),
        ),
        None => frame.child(
            body.child(pr_preview_panel(&dock.panel, dock.side, on_action))
                .children(
                    comparison.map(|comparison| preview_comparison_panel(comparison, on_action)),
                )
                .scroll_y(REVIEW_PREVIEW_DETAILS_ID),
        ),
    }
}
