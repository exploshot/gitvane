use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle, KeyDownEvent, ScrollHandle, Stateful, div, px, rgb};
use gpui_base::v_flex;
use gpui_component::scroll::Scrollable;
use shared_types::DiscardRestoreOutcome;

use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, IconButtonKind, IconName, ScrollRegion, action_click,
    badge, button, icon_button, meta_text, press, scrolled_rows, virtual_list,
};
use crate::copy;
use crate::element_ids::{
    DISCARD_ACTION_DELETE, DISCARD_ACTION_RESTORE, DISCARDS_CLOSE_ID, DISCARDS_DELETE_CONFIRMATION,
    DISCARDS_EMPTY_SELECTOR, DISCARDS_FAILED_SELECTOR, DISCARDS_LIST_ID, DISCARDS_LOADING_SELECTOR,
    DISCARDS_MODAL_SELECTOR, DISCARDS_RESULT_BANNER_ID, discards_action_id, discards_row_id,
    discards_row_selector,
};
use crate::model::{
    ConsequenceView, DiscardRow, DiscardsModalAction, DiscardsModalModel, DiscardsStatus,
    ManagementConfirmation, discard_rows,
};
use crate::molecules::content_layout as layout;
use crate::molecules::fixed_column;
use crate::organisms::{
    ModalSections, ModalShell, modal_bar, modal_confirmation_with_ids, modal_empty, modal_footer,
    modal_shell,
};
use crate::theme::{self, ThemeStyle};

pub type DiscardsModalHandler = ActionHandler<DiscardsModalAction>;

pub struct DiscardsModal<'a> {
    pub model: &'a DiscardsModalModel,
    pub now: i64,
    pub focus: &'a FocusHandle,
    pub scroll: &'a ScrollHandle,
}

pub fn discards_modal(props: &DiscardsModal<'_>, on_action: &DiscardsModalHandler) -> AnyElement {
    let close = Rc::clone(on_action);
    modal_shell(
        &ModalShell {
            selector: DISCARDS_MODAL_SELECTOR,
            width_px: theme::DISCARDS_MODAL_WIDTH_PX,
            height_px: theme::DISCARDS_MODAL_HEIGHT_PX,
            focus: props.focus,
        },
        ModalSections {
            header: header(on_action),
            toolbar: toolbar(props, on_action),
            body: body(props, on_action),
            footer: footer(props),
        },
        move |_: &KeyDownEvent, _, cx| close(DiscardsModalAction::Close, cx),
    )
}

fn header(on_action: &DiscardsModalHandler) -> Div {
    modal_bar()
        .child(
            div()
                .type_primary()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(copy::DISCARDS_MODAL_TITLE),
        )
        .child(div().flex_1())
        .child(icon_button(
            DISCARDS_CLOSE_ID,
            IconName::X,
            copy::DISCARDS_CLOSE,
            IconButtonKind::Chrome,
            press(action_click(on_action, DiscardsModalAction::Close)),
        ))
}

fn toolbar(props: &DiscardsModal<'_>, on_action: &DiscardsModalHandler) -> Div {
    v_flex()
        .flex_none()
        .h(px(theme::DISCARDS_TOOLBAR_HEIGHT_PX))
        .overflow_hidden()
        .children(props.model.delete_confirm().map(|id| delete_confirmation(props, id, on_action)))
}

fn delete_confirmation(
    props: &DiscardsModal<'_>,
    id: &str,
    on_action: &DiscardsModalHandler,
) -> Div {
    let subject = match props.model.entries().iter().find(|entry| entry.id == id) {
        Some(entry) => copy::discard_row_files(&entry.paths),
        None => copy::DISCARDS_NO_PATHS.to_owned(),
    };
    let text = ManagementConfirmation {
        title: copy::DISCARDS_DELETE_TITLE,
        warning: copy::DISCARDS_DELETE_WARNING,
        confirm: copy::DISCARDS_DELETE,
        subject,
    };
    modal_confirmation_with_ids(
        DISCARDS_DELETE_CONFIRMATION,
        &text,
        &ConsequenceView::none(),
        Box::new(action_click(on_action, DiscardsModalAction::ConfirmDelete)),
        Box::new(action_click(on_action, DiscardsModalAction::CancelDelete)),
    )
}

fn body(props: &DiscardsModal<'_>, on_action: &DiscardsModalHandler) -> Div {
    match props.model.status() {
        DiscardsStatus::Loading => modal_empty(copy::DISCARDS_LOADING, DISCARDS_LOADING_SELECTOR),
        DiscardsStatus::Failed => modal_empty(copy::DISCARDS_LOAD_FAILED, DISCARDS_FAILED_SELECTOR),
        DiscardsStatus::Ready(_) => {
            let entries = props.model.entries();
            if entries.is_empty() {
                return modal_empty(copy::DISCARDS_EMPTY, DISCARDS_EMPTY_SELECTOR);
            }
            let rows = discard_rows(entries, props.now);
            v_flex()
                .flex_1()
                .min_h_0()
                .children(
                    props.model.restore_result().map(|(_, outcome)| restore_result_banner(outcome)),
                )
                .child(column_header())
                .child(list(props, &rows, on_action))
        }
    }
}

fn restore_result_banner(outcome: &DiscardRestoreOutcome) -> Scrollable<Div> {
    let palette = theme::palette();
    v_flex()
        .flex_none()
        .gap(px(theme::SPACE_4_PX))
        .px_3()
        .py_2()
        .border_b_1()
        .border_color(rgb(palette.border))
        .max_h(px(theme::DISCARDS_RESULT_BANNER_MAX_HEIGHT_PX))
        .scroll_y_fit(DISCARDS_RESULT_BANNER_ID)
        .child(div().text_color(rgb(palette.text)).child(copy::discard_restore_summary(outcome)))
        .children(outcome.conflicted_paths.iter().map(|conflict| {
            div().text_color(rgb(palette.warning)).child(copy::discard_conflict_line(conflict))
        }))
}

fn grid_row() -> Div {
    layout::inline(px(theme::SPACE_12_PX))
        .h(px(theme::DISCARDS_ROW_HEIGHT_PX))
        .px(px(theme::SPACE_12_PX))
        .type_secondary()
}

fn column_header() -> Div {
    let palette = theme::palette();
    let label = |text: &'static str| meta_text(text).truncate();
    grid_row()
        .border_b_1()
        .border_color(rgb(palette.border))
        .child(fixed_column(theme::DISCARDS_OPERATION_WIDTH_PX))
        .child(layout::flexible().child(label(copy::DISCARDS_COLUMN_FILES)))
        .child(fixed_column(theme::DISCARDS_SIZE_WIDTH_PX).child(label(copy::DISCARDS_COLUMN_SIZE)))
        .child(fixed_column(theme::DISCARDS_TIME_WIDTH_PX).child(label(copy::DISCARDS_COLUMN_TIME)))
}

fn list(
    props: &DiscardsModal<'_>,
    rows: &[DiscardRow],
    on_action: &DiscardsModalHandler,
) -> Stateful<Div> {
    let total = rows.len();
    let window = scrolled_rows(props.scroll, total, theme::DISCARDS_ROW_HEIGHT_PX);
    let elements = window
        .clone()
        .filter_map(|position| rows.get(position).map(|row| row_view(row, on_action)))
        .collect();
    virtual_list(
        DISCARDS_LIST_ID,
        props.scroll,
        total,
        window,
        theme::DISCARDS_ROW_HEIGHT_PX,
        elements,
    )
    .flex_1()
    .min_w_0()
}

fn row_view(row: &DiscardRow, on_action: &DiscardsModalHandler) -> AnyElement {
    let palette = theme::palette();
    let row_id = row.id.clone();
    grid_row()
        .child(fixed_column(theme::DISCARDS_OPERATION_WIDTH_PX).child(badge(
            copy::discard_operation_label(row.operation).to_owned(),
            BadgeTone::Neutral,
        )))
        .child(layout::flexible().truncate().child(row.files.clone()))
        .child(
            fixed_column(theme::DISCARDS_SIZE_WIDTH_PX)
                .text_color(rgb(palette.text_muted))
                .child(row.size.clone()),
        )
        .child(
            fixed_column(theme::DISCARDS_TIME_WIDTH_PX)
                .text_color(rgb(palette.text_faint))
                .child(row.time.clone()),
        )
        .child(row_actions(row, on_action))
        .id(discards_row_id(&row.id))
        .debug_selector(move || discards_row_selector(&row_id))
        .into_any_element()
}

fn row_actions(row: &DiscardRow, on_action: &DiscardsModalHandler) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(theme::SPACE_4_PX))
        .child(button(
            ButtonKind::Ghost,
            discards_action_id(&row.id, DISCARD_ACTION_RESTORE),
            copy::ACTION_RESTORE,
            press(action_click(on_action, DiscardsModalAction::Restore(row.id.clone()))),
        ))
        .child(button(
            ButtonKind::Danger,
            discards_action_id(&row.id, DISCARD_ACTION_DELETE),
            copy::DISCARDS_DELETE,
            press(action_click(on_action, DiscardsModalAction::AskDelete(row.id.clone()))),
        ))
}

fn footer(props: &DiscardsModal<'_>) -> Div {
    let budget = props.model.budget();
    let unreadable = props.model.unreadable_entries().len();
    modal_footer()
        .flex()
        .gap_3()
        .children(budget.map(|(used, max, days)| copy::discards_budget_line(used, max, days)))
        .children((unreadable > 0).then(|| copy::discards_unreadable_note(unreadable)))
        .child(div().flex_1())
        .child(copy::DISCARDS_KEY_HINT)
}
