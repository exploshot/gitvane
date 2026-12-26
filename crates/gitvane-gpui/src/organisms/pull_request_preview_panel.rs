use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, ElementId, SharedString, div, rgb};
use shared_types::preview::PreviewApproval;

use crate::atoms::{
    ButtonKind, IconButtonKind, IconName, action_click, button, icon_button, muted_text, press,
    secondary_button, section_title,
};
use crate::copy;
use crate::element_ids::{
    PR_PREVIEW_ALLOW_HOSTS_ID, PR_PREVIEW_APPROVE_ID, PR_PREVIEW_BASE_PANEL_SELECTOR,
    PR_PREVIEW_BASE_SUFFIX, PR_PREVIEW_BROWSER_ID, PR_PREVIEW_CHECKOUT_ID, PR_PREVIEW_CLOSE_ID,
    PR_PREVIEW_CONFIGURE_ID, PR_PREVIEW_EXPORT_ID, PR_PREVIEW_INSTALL_ID, PR_PREVIEW_OPEN_ID,
    PR_PREVIEW_PANEL_SELECTOR, PR_PREVIEW_REFRESH_ID, PR_PREVIEW_SHOW_ID, PR_PREVIEW_START_ID,
    PR_PREVIEW_STOP_ID,
};
use crate::model::{PreviewAction, PreviewPanelView, PreviewSide, RepositoryPullRequestsAction};
use crate::molecules::ruled_section;
use crate::organisms::RepositoryPullRequestsHandler;
use crate::theme;

pub(super) fn lines(rows: &[String]) -> impl Iterator<Item = Div> {
    rows.iter().map(|row| div().child(muted_text(SharedString::from(row.clone()))))
}

pub(super) fn preview_controls(
    view: &PreviewPanelView,
    side: PreviewSide,
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    let start_label = match (view.timed_out, view.retry) {
        (true, _) => copy::PREVIEW_START_AGAIN,
        (false, true) => copy::MANAGED_RETRY,
        (false, false) => copy::PREVIEW_START,
    };
    let (title_prefix, selector) = match side {
        PreviewSide::Head => (copy::PREVIEW_TITLE_PREFIX, PR_PREVIEW_PANEL_SELECTOR),
        PreviewSide::Base => (copy::PREVIEW_BASE_TITLE_PREFIX, PR_PREVIEW_BASE_PANEL_SELECTOR),
    };
    let title = SharedString::from(format!("{title_prefix}{}", view.number));
    let control = |id: &'static str, label: &'static str, action: PreviewAction| {
        let id = match side {
            PreviewSide::Head => ElementId::from(id),
            PreviewSide::Base => ElementId::from((ElementId::from(id), PR_PREVIEW_BASE_SUFFIX)),
        };
        let action = RepositoryPullRequestsAction::Preview(side, action);
        secondary_button(id, label, action_click(on_action, action))
    };
    let approval = || {
        view.approval.map(|approval| {
            let (id, label) = match approval {
                PreviewApproval::Configuration => (PR_PREVIEW_APPROVE_ID, copy::PREVIEW_APPROVE),
                PreviewApproval::Hosts => (PR_PREVIEW_ALLOW_HOSTS_ID, copy::PREVIEW_ALLOW_HOSTS),
            };
            control(id, label, PreviewAction::Approve(approval))
        })
    };
    let controls = [
        (
            view.can_configure,
            PR_PREVIEW_CONFIGURE_ID,
            copy::PREVIEW_CONFIGURE,
            PreviewAction::Configure,
        ),
        (view.can_export, PR_PREVIEW_EXPORT_ID, copy::PREVIEW_EXPORT, PreviewAction::Export),
        (
            view.can_use_checkout,
            PR_PREVIEW_CHECKOUT_ID,
            copy::PREVIEW_USE_CHECKOUT,
            PreviewAction::UseCheckoutFile,
        ),
        (
            view.can_browse,
            PR_PREVIEW_BROWSER_ID,
            copy::PREVIEW_OPEN_BROWSER,
            PreviewAction::OpenBrowser,
        ),
        (view.can_show, PR_PREVIEW_SHOW_ID, copy::PREVIEW_SHOW, PreviewAction::Refresh),
        (view.can_start, PR_PREVIEW_START_ID, start_label, PreviewAction::Start),
        (view.can_stop, PR_PREVIEW_STOP_ID, copy::PREVIEW_STOP, PreviewAction::Stop),
        (view.can_clean, PR_PREVIEW_STOP_ID, copy::PREVIEW_CLEAN, PreviewAction::Stop),
        (view.can_refresh, PR_PREVIEW_REFRESH_ID, copy::PREVIEW_REFRESH, PreviewAction::Refresh),
        (view.can_close, PR_PREVIEW_CLOSE_ID, copy::PREVIEW_CLOSE, PreviewAction::Close),
    ];
    ruled_section(selector)
        .child(section_title(title))
        .child(
            layout::inline(layout::NORMAL)
                .children(view.can_open.then(|| {
                    control(
                        PR_PREVIEW_OPEN_ID,
                        copy::PREVIEW_OPEN,
                        PreviewAction::Open(view.number),
                    )
                }))
                .children(approval())
                .children(
                    controls
                        .into_iter()
                        .filter(|(visible, ..)| *visible)
                        .map(|(_, id, label, action)| control(id, label, action)),
                ),
        )
        .children(view.blocked.iter().copied().map(muted_text))
        .children(view.can_install.then(|| {
            let install = if view.installing {
                let label = copy::REVIEW_PREVIEW_RUNTIME_INSTALLING;
                button(ButtonKind::Secondary, PR_PREVIEW_INSTALL_ID, label, None)
            } else {
                let action = PreviewAction::AskInstallRuntime;
                control(PR_PREVIEW_INSTALL_ID, copy::REVIEW_PREVIEW_INSTALL, action)
            };
            layout::inline(layout::NORMAL).child(install)
        }))
        .children(view.notice.map(muted_text))
        .children(view.phase.map(muted_text))
}

pub fn pr_preview_panel(
    view: &PreviewPanelView,
    side: PreviewSide,
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    let dropped = (view.dropped_log_bytes > 0)
        .then(|| format!("{}{}", copy::PREVIEW_DROPPED_LOG_PREFIX, view.dropped_log_bytes));
    preview_controls(view, side, on_action)
        .children(view.endpoint.clone().map(|endpoint| {
            muted_text(SharedString::from(format!("{}{}", copy::PREVIEW_ENDPOINT_PREFIX, endpoint)))
        }))
        .children(lines(&view.commands))
        .children((!view.unlisted_hosts.is_empty()).then(|| {
            muted_text(copy::PREVIEW_UNLISTED_HOSTS_WARNING)
                .text_color(rgb(theme::palette().warning))
        }))
        .children(lines(&view.unlisted_hosts))
        .children(lines(&view.logs))
        .children(dropped.map(|line| muted_text(SharedString::from(line))))
}

pub fn pull_request_preview_modal(
    preview: Option<&PreviewPanelView>,
    comparison: Option<&crate::model::ComparisonView>,
    focus: &gpui::FocusHandle,
    on_action: &RepositoryPullRequestsHandler,
) -> gpui::AnyElement {
    use crate::atoms::ScrollRegion;
    use crate::organisms::{
        ModalSections, ModalShell, modal_bar, modal_shell, preview_comparison_panel,
    };
    let close = RepositoryPullRequestsAction::Preview(PreviewSide::Head, PreviewAction::Dismiss);
    let escape = std::rc::Rc::clone(on_action);
    modal_shell(
        &ModalShell {
            selector: crate::element_ids::PR_PREVIEW_MODAL_ID,
            width_px: theme::PR_PREVIEW_MODAL_WIDTH_PX,
            height_px: theme::PR_PREVIEW_MODAL_HEIGHT_PX,
            focus,
        },
        ModalSections {
            header: modal_bar()
                .child(section_title(copy::PREVIEW_MODAL_TITLE))
                .child(div().flex_1())
                .child(icon_button(
                    crate::element_ids::PR_PREVIEW_MODAL_CLOSE_ID,
                    IconName::X,
                    copy::PREVIEW_DISMISS,
                    IconButtonKind::Chrome,
                    press(action_click(on_action, close.clone())),
                )),
            toolbar: div(),
            body: div().flex().flex_1().min_h_0().gap_4().p_3().children(
                [
                    (
                        crate::element_ids::PR_PREVIEW_MODAL_SCROLL_ID,
                        preview
                            .map(|preview| pr_preview_panel(preview, PreviewSide::Head, on_action)),
                    ),
                    (
                        crate::element_ids::PR_PREVIEW_COMPARISON_SCROLL_ID,
                        comparison
                            .map(|comparison| preview_comparison_panel(comparison, on_action)),
                    ),
                ]
                .into_iter()
                .map(|(id, panel)| {
                    div().flex().flex_col().flex_1().min_w_0().min_h_0().child(
                        layout::column(layout::NORMAL)
                            .flex_1()
                            .min_h_0()
                            .children(panel)
                            .scroll_y(id),
                    )
                }),
            ),
            footer: div(),
        },
        move |_, _, cx| escape(close.clone(), cx),
    )
}
