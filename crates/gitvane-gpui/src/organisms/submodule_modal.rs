use crate::molecules::content_layout as layout;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle, KeyDownEvent, ScrollHandle, div, px, rgb};
use gpui_base::v_flex;

use crate::atoms::{
    ActionHandler, AvatarSource, BadgeTone, ButtonKind, IconButtonKind, IconName, action_click,
    badge, button, edit_action, icon_button, meta_text, press, press_if, scrolled_rows,
    selected_wash, virtual_list,
};
use crate::copy;
use crate::element_ids::{
    SUBMODULE_MODAL_CHECKOUT_ID, SUBMODULE_MODAL_CLOSE_ID, SUBMODULE_MODAL_EMPTY_SELECTOR,
    SUBMODULE_MODAL_FIND_ID, SUBMODULE_MODAL_LIST_ID, SUBMODULE_MODAL_MORE_ID,
    SUBMODULE_MODAL_SELECTOR, submodule_modal_action_id, submodule_modal_copy_id,
    submodule_modal_row_id,
};
use crate::model::times::relative_short;
use crate::model::{
    ConsequenceView, ManagementAction, ManagementConfirmation, SubmoduleHistory,
    SubmoduleInspectorView, SubmoduleModalAction, initials, short_oid,
};
use crate::molecules::{
    author_cell, hash_copy_button, inspector_field_row, sha_text, subject_text, when_text,
};
use crate::organisms::{
    ModalSections, ModalShell, modal_bar, modal_confirmation, modal_empty, modal_find_bar,
    modal_footer, modal_shell,
};
use crate::theme::{self, ThemeStyle};

pub type SubmoduleModalHandler = ActionHandler<SubmoduleModalAction>;

pub struct SubmoduleModal<'a> {
    pub view: &'a SubmoduleInspectorView,
    pub history: &'a SubmoduleHistory,
    pub picture: &'a dyn Fn(&str) -> Option<AvatarSource>,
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
                        .type_primary()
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
        .children(view.unavailable.as_ref().map(|reason| {
            div()
                .px_3()
                .pb_2()
                .type_secondary()
                .text_color(rgb(theme::palette().text_muted))
                .child(reason.clone())
        }))
        .child(layout::column(layout::COMPACT).px_3().pb_2().children(
            view.fields.iter().enumerate().map(|(index, field)| {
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
            }),
        ))
}

fn toolbar(props: &SubmoduleModal<'_>, on_action: &SubmoduleModalHandler) -> Div {
    v_flex()
        .child(modal_find_bar(
            SUBMODULE_MODAL_FIND_ID,
            props.history.query(),
            copy::SUBMODULE_MODAL_FIND_PLACEHOLDER,
            edit_action(on_action, SubmoduleModalAction::Query),
        ))
        .children(props.confirmation.as_ref().map(|text| {
            modal_confirmation(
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
            )
        }))
}

fn empty_line(props: &SubmoduleModal<'_>) -> Option<&'static str> {
    let (nodes, _) = props.history.listing().listed()?;
    if props.view.unavailable.is_some() {
        None
    } else if nodes.is_empty() {
        Some(copy::SUBMODULE_HISTORY_NO_COMMITS)
    } else {
        Some(copy::SUBMODULE_HISTORY_NO_MATCH)
    }
}

fn body(props: &SubmoduleModal<'_>, on_action: &SubmoduleModalHandler) -> Div {
    let visible = props.history.visible();
    if visible.is_empty() {
        return match empty_line(props) {
            Some(line) => modal_empty(line, SUBMODULE_MODAL_EMPTY_SELECTOR),
            None => v_flex().flex_1().min_h_0(),
        };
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
    let selected = props.history.selected() == Some(node.sha.as_str());
    let pinned = |pin: &Option<String>| pin.as_deref() == Some(node.sha.as_str());
    let row = layout::inline(layout::NORMAL)
        .h(px(theme::SUBMODULE_ROW_HEIGHT_PX))
        .px_3()
        .child(subject_text(layout::flexible(), node.summary.clone(), selected))
        .children(props.history.refs_at(&node.sha).map(|refs| {
            meta_text(refs.to_owned())
                .flex_none()
                .max_w(px(theme::SUBMODULE_ROW_AUTHOR_WIDTH_PX))
                .truncate()
        }))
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
        .child(author_cell(
            div().flex_none().w(px(theme::SUBMODULE_ROW_AUTHOR_WIDTH_PX)),
            &initials(&node.author.name).into(),
            (props.picture)(&node.author.email),
            &node.author.name,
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
        .children(props.history.can_grow().then(|| {
            button(
                ButtonKind::Secondary,
                SUBMODULE_MODAL_MORE_ID,
                copy::SUBMODULE_HISTORY_MORE,
                press(action_click(on_action, SubmoduleModalAction::LoadMore)),
            )
        }))
        .child(div().flex_1())
        .child(copy::REVISION_BROWSER_KEY_HINT)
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
