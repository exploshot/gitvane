use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle, KeyDownEvent, ScrollHandle, SharedString, div, px, rgb};
use gpui_base::v_flex;

use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, IconButtonKind, IconName, action_click, avatar, badge,
    button, edit_action, icon_button, press, press_if, scrolled_rows, selected_wash, text_input,
    virtual_list,
};
use crate::copy;
use crate::element_ids::{
    SUBMODULE_MODAL_CHECKOUT_ID, SUBMODULE_MODAL_CLOSE_ID, SUBMODULE_MODAL_EMPTY_SELECTOR,
    SUBMODULE_MODAL_FIND_ID, SUBMODULE_MODAL_LIST_ID, SUBMODULE_MODAL_SELECTOR,
    submodule_modal_action_id, submodule_modal_copy_id, submodule_modal_row_id,
};
use crate::model::times::relative_short;
use crate::model::{
    ConsequenceView, ManagementAction, ManagementConfirmation, SubmoduleHistory,
    SubmoduleHistoryState, SubmoduleInspectorView, SubmoduleModalAction, initials, short_oid,
};
use crate::molecules::{
    author_text, empty_state, hash_copy_button, inspector_field_row, sha_text, subject_text,
    when_text,
};
use crate::organisms::{
    ModalSections, ModalShell, confirmation_card, modal_bar, modal_footer, modal_shell,
};
use crate::theme;

pub type SubmoduleModalHandler = ActionHandler<SubmoduleModalAction>;

pub struct SubmoduleModal<'a> {
    pub view: &'a SubmoduleInspectorView,
    pub history: &'a SubmoduleHistory,
    pub can_checkout: bool,
    pub confirmation: Option<ManagementConfirmation>,
    pub consequence: &'a ConsequenceView,
    pub now: i64,
    pub focus: &'a FocusHandle,
    pub scroll: &'a ScrollHandle,
}

pub fn submodule_modal(
    props: &SubmoduleModal<'_>,
    on_action: &SubmoduleModalHandler,
) -> AnyElement {
    let close = Rc::clone(on_action);
    let confirming = props.confirmation.is_some();
    modal_shell(
        &ModalShell {
            selector: SUBMODULE_MODAL_SELECTOR,
            width_px: theme::SUBMODULE_MODAL_WIDTH_PX,
            height_px: theme::SUBMODULE_MODAL_HEIGHT_PX,
            focus: props.focus,
        },
        ModalSections {
            header: header(props, on_action),
            toolbar: toolbar(props, on_action),
            body: body(props, on_action),
            footer: footer(props, on_action),
        },
        move |_: &KeyDownEvent, _, cx| {
            close(
                SubmoduleModalAction::Manage(if confirming {
                    ManagementAction::Cancel
                } else {
                    ManagementAction::CloseInspection
                }),
                cx,
            )
        },
    )
}

fn header(props: &SubmoduleModal<'_>, on_action: &SubmoduleModalHandler) -> Div {
    let view = props.view;
    v_flex()
        .child(
            modal_bar()
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(view.path.clone()),
                )
                .children(
                    view.checked_out
                        .is_some()
                        .then(|| badge(copy::SUBMODULE_BADGE_CHECKED_OUT, BadgeTone::Accent)),
                )
                .child(div().flex_1())
                .child(icon_button(
                    SUBMODULE_MODAL_CLOSE_ID,
                    IconName::X,
                    copy::SUBMODULE_MODAL_CLOSE,
                    IconButtonKind::Chrome,
                    press(action_click(
                        on_action,
                        SubmoduleModalAction::Manage(ManagementAction::CloseInspection),
                    )),
                )),
        )
        .child(v_flex().gap_1().px_3().pb_2().children(view.fields.iter().enumerate().map(
            |(index, field)| {
                let copier = field.copy.as_ref().map(|oid| {
                    hash_copy_button(
                        submodule_modal_copy_id(index),
                        oid,
                        IconName::Copy,
                        action_click(
                            on_action,
                            SubmoduleModalAction::Manage(ManagementAction::CopyOid(index)),
                        ),
                    )
                });
                inspector_field_row(field.label, field.value.clone(), copier)
            },
        )))
}

fn toolbar(props: &SubmoduleModal<'_>, on_action: &SubmoduleModalHandler) -> Div {
    v_flex()
        .child(modal_bar().child(div().w(px(theme::CHECK_LOG_FIND_WIDTH_PX)).flex_none().child(
            text_input(
                SUBMODULE_MODAL_FIND_ID,
                props.history.query(),
                copy::SUBMODULE_MODAL_FIND_PLACEHOLDER,
                edit_action(on_action, SubmoduleModalAction::Query),
            ),
        )))
        .children(props.confirmation.as_ref().map(|text| {
            div().p_3().border_b_1().border_color(rgb(theme::palette().border)).child(
                confirmation_card(
                    text,
                    props.consequence,
                    Box::new(action_click(
                        on_action,
                        SubmoduleModalAction::Manage(ManagementAction::Confirm),
                    )),
                    Box::new(action_click(
                        on_action,
                        SubmoduleModalAction::Manage(ManagementAction::Cancel),
                    )),
                ),
            )
        }))
}

fn empty_line(props: &SubmoduleModal<'_>, shown: usize) -> Option<SharedString> {
    if let Some(reason) = &props.view.unavailable {
        return Some(SharedString::from(reason.clone()));
    }
    let line = match props.history.state() {
        SubmoduleHistoryState::Idle | SubmoduleHistoryState::Loading => {
            copy::SUBMODULE_HISTORY_LOADING
        }
        SubmoduleHistoryState::Failed => copy::SUBMODULE_HISTORY_FAILED_LINE,
        SubmoduleHistoryState::Ready if props.history.nodes().is_empty() => {
            copy::SUBMODULE_HISTORY_NO_COMMITS
        }
        SubmoduleHistoryState::Ready if shown == 0 => copy::SUBMODULE_HISTORY_NO_MATCH,
        SubmoduleHistoryState::Ready => return None,
    };
    Some(SharedString::from(line))
}

fn body(props: &SubmoduleModal<'_>, on_action: &SubmoduleModalHandler) -> Div {
    let visible = props.history.visible();
    if let Some(line) = empty_line(props, visible.len()) {
        return v_flex().flex_1().min_h_0().p_3().child(empty_state(
            line,
            None,
            SUBMODULE_MODAL_EMPTY_SELECTOR,
        ));
    }
    let total = visible.len();
    let window = scrolled_rows(props.scroll, total, theme::SUBMODULE_ROW_HEIGHT_PX);
    let rows = window
        .clone()
        .filter_map(|position| {
            let (index, node) = visible.get(position)?;
            Some(commit_row(props, *index, node, on_action))
        })
        .collect();
    v_flex().flex_1().min_h_0().child(
        virtual_list(
            SUBMODULE_MODAL_LIST_ID,
            props.scroll,
            total,
            window,
            theme::SUBMODULE_ROW_HEIGHT_PX,
            rows,
        )
        .flex_1(),
    )
}

fn commit_row(
    props: &SubmoduleModal<'_>,
    index: usize,
    node: &shared_types::CommitNode,
    on_action: &SubmoduleModalHandler,
) -> AnyElement {
    let palette = theme::palette();
    let selected = props.history.selected_index() == Some(index);
    let pinned = |pin: &Option<String>| pin.as_deref() == Some(node.sha.as_str());
    let row = div()
        .flex()
        .items_center()
        .gap_2()
        .h(px(theme::SUBMODULE_ROW_HEIGHT_PX))
        .px_3()
        .child(avatar(initials(&node.author.name), theme::AVATAR_GRAPH_PX))
        .child(subject_text(div().flex_1().min_w_0(), node.summary.clone(), selected))
        .children(
            pinned(&props.view.checked_out)
                .then(|| badge(copy::SUBMODULE_BADGE_CHECKED_OUT, BadgeTone::Accent)),
        )
        .children(
            pinned(&props.view.head_pin)
                .then(|| badge(copy::SUBMODULE_BADGE_HEAD_PIN, BadgeTone::Info)),
        )
        .children(
            pinned(&props.view.index_pin)
                .then(|| badge(copy::SUBMODULE_BADGE_INDEX_PIN, BadgeTone::Warning)),
        )
        .child(author_text(
            div().flex_none().w(px(theme::SUBMODULE_ROW_AUTHOR_WIDTH_PX)),
            node.author.name.clone(),
        ))
        .child(when_text(
            div().flex_none().w(px(theme::SUBMODULE_ROW_WHEN_WIDTH_PX)),
            relative_short(node.author.timestamp, props.now),
        ))
        .child(sha_text(
            div().flex_none().w(px(theme::SUBMODULE_ROW_SHA_WIDTH_PX)),
            short_oid(&node.sha),
            selected,
        ))
        .id(submodule_modal_row_id(index))
        .on_click(action_click(on_action, SubmoduleModalAction::Select(index)))
        .hover(|row| row.bg(rgb(palette.wash_hover)));
    selected_wash(row, selected).into_any_element()
}

fn footer(props: &SubmoduleModal<'_>, on_action: &SubmoduleModalHandler) -> Div {
    let view = props.view;
    modal_footer()
        .children(view.actions.iter().map(|(action, label)| {
            button(
                ButtonKind::Secondary,
                submodule_modal_action_id(label),
                *label,
                press(action_click(on_action, SubmoduleModalAction::Manage(*action))),
            )
        }))
        .child(div().flex_1())
        .child(copy::WORKTREES_KEY_HINT)
        .child(button(
            ButtonKind::Primary,
            SUBMODULE_MODAL_CHECKOUT_ID,
            copy::SUBMODULE_CHECKOUT_COMMIT,
            press_if(
                props.can_checkout,
                action_click(
                    on_action,
                    SubmoduleModalAction::Manage(ManagementAction::CheckoutSubmoduleCommit(
                        view.checkout_index,
                    )),
                ),
            ),
        ))
}
