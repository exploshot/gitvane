use crate::molecules::content_layout as layout;
use crate::molecules::open_on_arrows;
use std::rc::Rc;
use texts::Caption;

use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div, px, rgb};

use super::menu_row::{menu_row, menu_separator, reason_menu_row};
use super::popover::{DropdownAlign, dropdown_host};
use super::split_button::split_button;
use crate::atoms::{
    ActionHandler, ButtonKind, IconButtonKind, IconName, TooltipExt, action_click, action_press,
    action_press_if, button, icon, icon_button, muted_text, pressable,
};
use crate::copy;
use crate::element_ids::{
    REPO_PR_ACTION_PREFIX, REPO_PR_MERGE_METHODS_ID, REPO_PR_MORE_ID, REPO_PR_OPEN_REVIEW_ID,
    choice_id, verdict_id,
};
use crate::model::{
    MERGE_METHODS, PullRequestBarAction, PullRequestBarView, PullRequestControl,
    PullRequestRowView, ReviewVerdict, control_block, verdict_control_block,
};
use crate::theme::{self, ThemeStyle};
use gpui_base::v_flex;

type OverflowEntry = (Caption, PullRequestBarAction, Option<Caption>);

fn overflow_groups(
    row: &PullRequestRowView,
    view: &PullRequestBarView,
    open_review_listed: bool,
) -> Vec<Vec<OverflowEntry>> {
    let listed = |control: PullRequestControl| {
        control.applies_to(row).then(|| {
            let blocked = control_block(control, row, view).map(Caption::from);
            (Caption::from(control.label()), control.bar_action(), blocked)
        })
    };
    let review = (open_review_listed && !view.review_open).then_some((
        Caption::from(copy::REPO_PR_OPEN_REVIEW),
        PullRequestBarAction::OpenReview,
        None,
    ));
    let verdicts_listed =
        PullRequestControl::Review.applies_to(row) && !view.review_open && !view.read_only;
    let verdicts = ReviewVerdict::ALL.into_iter().filter(|_| verdicts_listed).map(|verdict| {
        (
            Caption::from(verdict.label()),
            PullRequestBarAction::OpenVerdict(verdict),
            verdict_control_block(verdict, row, view).map(Caption::from),
        )
    });
    let copies = [
        row.web_url.clone().map(|url| (copy::REPO_PR_COPY_LINK, url, copy::COPIED_LINK)),
        Some((copy::REPO_PR_COPY_REFERENCE, row.reference.clone(), copy::COPIED_REFERENCE)),
    ]
    .into_iter()
    .flatten()
    .map(|(label, text, line)| {
        (label.into(), PullRequestBarAction::Copy(text, line.as_str()), None)
    });
    let stack = (view.local_repository_open && row.is_open()).then_some((
        Caption::from(copy::PR_START_STACK),
        PullRequestBarAction::StartStack,
        None,
    ));
    let panel_only = [
        (Caption::from(copy::OFFLINE_TAKE_ACTION), PullRequestBarAction::TakeOffline, None),
        (Caption::from(copy::PR_DEFER_ACTION), PullRequestBarAction::Defer, None),
    ]
    .into_iter()
    .filter(|_| !view.local_repository_open);
    [
        review.into_iter().collect::<Vec<_>>(),
        verdicts.collect(),
        [
            PullRequestControl::Checkout,
            PullRequestControl::ConvertToDraft,
            PullRequestControl::Close,
        ]
        .into_iter()
        .filter(|control| !view.read_only || *control == PullRequestControl::Checkout)
        .filter_map(listed)
        .chain(stack)
        .collect(),
        copies
            .chain([(copy::REPO_PR_OPEN_BROWSER.into(), PullRequestBarAction::OpenInBrowser, None)])
            .chain(panel_only)
            .collect(),
    ]
    .into_iter()
    .filter(|group| !group.is_empty())
    .collect()
}

fn overflow_menu<A: Clone + 'static>(
    row: &PullRequestRowView,
    view: &PullRequestBarView,
    open_review_listed: bool,
    wrap: fn(PullRequestBarAction) -> A,
    on_action: &ActionHandler<A>,
) -> Div {
    let panel = view.overflow_open.then(|| {
        let mut index = 0;
        let mut rows = v_flex();
        for (group_index, group) in
            overflow_groups(row, view, open_review_listed).into_iter().enumerate()
        {
            if group_index > 0 {
                rows = rows.child(menu_separator());
            }
            for (label, action, blocked) in group {
                rows = rows.child(reason_menu_row(
                    choice_id(REPO_PR_MORE_ID, index),
                    label,
                    blocked.map(SharedString::from),
                    None,
                    false,
                    action_click(on_action, wrap(action)),
                ));
                index += 1;
            }
        }
        rows.into_any_element()
    });
    let dismiss = Rc::clone(on_action);
    let trigger = icon_button(
        REPO_PR_MORE_ID,
        IconName::Ellipsis,
        copy::REPO_PR_MORE,
        IconButtonKind::Compact,
        action_press(on_action, wrap(PullRequestBarAction::SetOverflow(!view.overflow_open))),
    );
    let opener = action_click(on_action, wrap(PullRequestBarAction::SetOverflow(true)));
    let trigger = open_on_arrows(trigger, view.overflow_open, opener);
    dropdown_host(
        REPO_PR_MORE_ID,
        trigger,
        panel,
        theme::MENU_WIDTH_PX,
        DropdownAlign::End,
        move |_, _, cx| dismiss(wrap(PullRequestBarAction::SetOverflow(false)), cx),
    )
}

fn merge_methods_panel<A: Clone + 'static>(
    view: &PullRequestBarView,
    wrap: fn(PullRequestBarAction) -> A,
    on_action: &ActionHandler<A>,
) -> AnyElement {
    let admin_offset = MERGE_METHODS.len();
    v_flex()
        .children(
            MERGE_METHODS
                .into_iter()
                .enumerate()
                .filter(|(_, method)| view.selects_method() && view.allows(*method))
                .map(|(index, method)| {
                    menu_row(
                        choice_id(REPO_PR_MERGE_METHODS_ID, index),
                        view.menu_label(method),
                        false,
                        action_press(on_action, wrap(PullRequestBarAction::Merge(method))),
                    )
                }),
        )
        .children(
            MERGE_METHODS
                .into_iter()
                .enumerate()
                .filter(|(_, method)| view.accepts_admin(*method))
                .map(|(index, method)| {
                    menu_row(
                        choice_id(REPO_PR_MERGE_METHODS_ID, admin_offset + index),
                        view.admin_label(method),
                        false,
                        action_press(on_action, wrap(PullRequestBarAction::AdminMerge(method))),
                    )
                }),
        )
        .into_any_element()
}

pub fn control_button<A: Clone + 'static>(
    control: PullRequestControl,
    kind: ButtonKind,
    blocked: Option<impl Into<SharedString>>,
    wrap: fn(PullRequestBarAction) -> A,
    on_action: &ActionHandler<A>,
) -> impl IntoElement {
    let id = verdict_id(REPO_PR_ACTION_PREFIX, control.slug());
    let selector = id.to_string();
    button(
        kind,
        id,
        control.label(),
        action_press_if(blocked.is_none(), on_action, wrap(control.bar_action())),
    )
    .debug_selector(move || selector.clone())
    .when_some(blocked, |button, reason| button.hint(reason))
}

fn merge_split<A: Clone + 'static>(
    view: &PullRequestBarView,
    wrap: fn(PullRequestBarAction) -> A,
    on_action: &ActionHandler<A>,
) -> Div {
    let palette = theme::palette();
    let id = verdict_id(REPO_PR_ACTION_PREFIX, PullRequestControl::Merge.slug());
    let selector = id.to_string();
    let primary = pressable(
        div()
            .flex()
            .items_center()
            .h(px(theme::sized(theme::CONTROL_H_PX)))
            .px(px(theme::SPACE_12_PX))
            .bg(palette.accent_bg.rgba())
            .type_primary()
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(rgb(palette.accent))
            .child(view.merge_label(view.merge_method)),
        id,
        action_press(on_action, wrap(view.primary_action())),
    )
    .debug_selector(move || selector.clone());
    let method_rows = if view.selects_method() {
        view.allowed.into_iter().filter(|allowed| *allowed).count()
    } else {
        0
    };
    let admin_rows = if view.admin_direct {
        view.allowed.into_iter().filter(|allowed| *allowed).count()
    } else {
        0
    };
    let primary_rows = usize::from(
        view.selects_method() || view.mode == shared_types::provider::ProviderMergeMode::Blocked,
    );
    if method_rows + admin_rows <= primary_rows {
        return div().flex_shrink_0().child(primary);
    }
    let chevron = pressable(
        div()
            .flex()
            .items_center()
            .justify_center()
            .w(px(theme::SPLIT_CHEVRON_WIDTH_PX))
            .h(px(theme::sized(theme::CONTROL_H_PX)))
            .bg(palette.accent_bg.rgba())
            .child(icon(IconName::ChevronDown, palette.accent)),
        REPO_PR_MERGE_METHODS_ID,
        action_press(on_action, wrap(PullRequestBarAction::SetMergeMenu(!view.merge_menu_open))),
    )
    .debug_selector(|| REPO_PR_MERGE_METHODS_ID.to_owned())
    .hint(copy::PR_ACTION_MERGE_METHODS.as_str());
    let opener = action_click(on_action, wrap(PullRequestBarAction::SetMergeMenu(true)));
    let chevron = open_on_arrows(chevron, view.merge_menu_open, opener);
    let panel = view.merge_menu_open.then(|| merge_methods_panel(view, wrap, on_action));
    let dismiss = Rc::clone(on_action);
    dropdown_host(
        REPO_PR_MERGE_METHODS_ID,
        split_button(primary, chevron),
        panel,
        theme::MENU_WIDTH_PX,
        DropdownAlign::Start,
        move |_, _, cx| dismiss(wrap(PullRequestBarAction::SetMergeMenu(false)), cx),
    )
    .flex_shrink_0()
}

pub fn pull_request_action_bar<A: Clone + 'static>(
    row: &PullRequestRowView,
    view: &PullRequestBarView,
    wrap: fn(PullRequestBarAction) -> A,
    on_action: &ActionHandler<A>,
) -> Div {
    use PullRequestControl::{MarkReady, Merge, Reopen};
    let blocked = |control| control_block(control, row, view);
    let merge_block = blocked(Merge);
    let primary = match [MarkReady, Reopen].into_iter().find(|control| control.applies_to(row)) {
        _ if view.read_only => Some(muted_text(copy::PR_TOKEN_READ_ONLY).into_any_element()),
        Some(control) => Some(
            control_button(control, ButtonKind::Primary, blocked(control), wrap, on_action)
                .into_any_element(),
        ),
        None if Merge.applies_to(row) && merge_block.is_none() => {
            Some(merge_split(view, wrap, on_action).into_any_element())
        }
        None if Merge.applies_to(row) => Some(
            control_button(Merge, ButtonKind::Secondary, merge_block, wrap, on_action)
                .into_any_element(),
        ),
        None => None,
    };
    let open_review_primary =
        Merge.applies_to(row) && merge_block.is_some() && !MarkReady.applies_to(row);
    let open_review = (open_review_primary && !view.review_open).then(|| {
        button(
            ButtonKind::Primary,
            REPO_PR_OPEN_REVIEW_ID,
            copy::REPO_PR_OPEN_REVIEW,
            action_press(on_action, wrap(PullRequestBarAction::OpenReview)),
        )
        .debug_selector(|| REPO_PR_OPEN_REVIEW_ID.to_owned())
    });
    layout::inline(layout::NORMAL)
        .min_w_0()
        .children(primary)
        .children(open_review)
        .child(overflow_menu(row, view, !open_review_primary, wrap, on_action))
}
