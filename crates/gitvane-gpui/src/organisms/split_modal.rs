use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle, KeyDownEvent, ScrollHandle, Stateful, div, px, rgb};
use gpui_base::v_flex;

use crate::atoms::{
    ActionHandler, ButtonKind, IconButtonKind, IconName, action_click, button, icon_button,
    meta_text, muted_text, press, press_if, scrolled_rows, text_input, virtual_list,
};
use crate::copy;
use crate::element_ids::{
    SPLIT_ACTION_BODY, SPLIT_ACTION_DOWN, SPLIT_ACTION_JOIN, SPLIT_ACTION_MOVE,
    SPLIT_ACTION_REMOVE, SPLIT_ACTION_UP, SPLIT_ADD_ID, SPLIT_CANCEL_ID, SPLIT_CLOSE_ID,
    SPLIT_CREATE_ID, SPLIT_EMPTY_SELECTOR, SPLIT_LIST_ID, SPLIT_MODAL_SELECTOR, SPLIT_REST_MOVE_ID,
    SPLIT_SUGGEST_ID, SPLIT_SUGGEST_UNDO_ID, split_action_id, split_block_id, split_body_id,
    split_message_id,
};
use crate::model::{SplitAction, SplitBucket, SplitCard, SplitModel, SplitRow};
use crate::molecules::content_layout as layout;
use crate::organisms::{ModalSections, ModalShell, modal_bar, modal_empty, modal_footer};
use crate::organisms::{modal_shell, modal_title_bar};
use crate::theme::{self, ThemeStyle};

pub type SplitHandler = ActionHandler<SplitAction>;

pub struct SplitModal<'a> {
    pub model: Option<&'a SplitModel>,
    pub creating: bool,
    pub suggesting: Option<bool>,
    pub focus: &'a FocusHandle,
    pub scroll: &'a ScrollHandle,
}

pub fn split_modal(props: &SplitModal<'_>, on_action: &SplitHandler) -> AnyElement {
    let close = Rc::clone(on_action);
    modal_shell(
        &ModalShell {
            selector: SPLIT_MODAL_SELECTOR,
            width_px: theme::SPLIT_MODAL_WIDTH_PX,
            height_px: theme::SPLIT_MODAL_HEIGHT_PX,
            focus: props.focus,
        },
        ModalSections {
            header: modal_title_bar(
                copy::SPLIT_OPEN,
                None::<Div>,
                SPLIT_CLOSE_ID,
                copy::SPLIT_CLOSE,
                press(action_click(on_action, SplitAction::Close)),
            ),
            toolbar: toolbar(props, on_action),
            body: body(props, on_action),
            footer: footer(props, on_action),
        },
        move |_: &KeyDownEvent, _, cx| close(SplitAction::Close, cx),
    )
}

fn toolbar(props: &SplitModal<'_>, on_action: &SplitHandler) -> Div {
    let ready = props.model.is_some_and(|model| !model.is_empty()) && !props.creating;
    let add = Rc::clone(on_action);
    let undo = props.model.is_some_and(SplitModel::can_undo_suggestion).then(|| {
        let handler = Rc::clone(on_action);
        button(
            ButtonKind::Ghost,
            SPLIT_SUGGEST_UNDO_ID,
            copy::SPLIT_SUGGEST_UNDO,
            press_if(ready, move |_, _, cx| handler(SplitAction::UndoSuggestion, cx)),
        )
    });
    let suggest = props.suggesting.map(|running| {
        let handler = Rc::clone(on_action);
        button(
            ButtonKind::Secondary,
            SPLIT_SUGGEST_ID,
            if running { copy::SPLIT_SUGGESTING } else { copy::SPLIT_SUGGEST },
            press_if(ready && !running, move |_, _, cx| handler(SplitAction::Suggest, cx)),
        )
    });
    modal_bar()
        .child(muted_text(copy::SPLIT_HINT))
        .child(div().flex_1())
        .children(undo)
        .children(suggest)
        .child(button(
            ButtonKind::Secondary,
            SPLIT_ADD_ID,
            copy::SPLIT_ADD,
            press_if(ready, move |_, _, cx| add(SplitAction::Add, cx)),
        ))
}

fn body(props: &SplitModal<'_>, on_action: &SplitHandler) -> Div {
    let Some(model) = props.model else {
        return modal_empty(copy::SPLIT_LOADING, SPLIT_EMPTY_SELECTOR);
    };
    if model.is_empty() {
        return modal_empty(copy::SPLIT_EMPTY, SPLIT_EMPTY_SELECTOR);
    }
    let rows = model.rows();
    let height = theme::sized(theme::SPLIT_ROW_HEIGHT_PX);
    let window = scrolled_rows(props.scroll, rows.len(), height);
    let movable = model.has_selection() && !props.creating;
    let elements = window
        .clone()
        .filter_map(|at| rows.get(at).map(|row| row_view(*row, movable, on_action)))
        .collect();
    let list = virtual_list(SPLIT_LIST_ID, props.scroll, rows.len(), window, height, elements);
    v_flex()
        .flex_1()
        .min_h_0()
        .child(list.flex_1().min_w_0())
        .child(detail(model.detailed(), on_action))
}

fn detail(card: Option<&SplitCard>, on_action: &SplitHandler) -> Div {
    let pane = v_flex()
        .flex_none()
        .h(px(theme::sized(theme::SPLIT_DETAIL_HEIGHT_PX)))
        .px(px(theme::SPACE_12_PX))
        .py(px(theme::SPACE_8_PX))
        .gap(px(theme::SPACE_8_PX))
        .border_t_1()
        .border_color(rgb(theme::palette().border));
    let Some(card) = card else {
        return pane;
    };
    let key = card.key;
    let describe = Rc::clone(on_action);
    let body = text_input(
        split_body_id(key),
        &card.text.description,
        copy::SPLIT_BODY_PLACEHOLDER,
        move |text, _, cx| describe(SplitAction::Describe(key, text), cx),
    );
    pane.child(muted_text(copy::split_body(&card.text.summary)).truncate())
        .child(body.multiline(theme::sized(theme::SPLIT_BODY_HEIGHT_PX)))
}

fn row() -> Div {
    layout::inline(px(theme::SPACE_8_PX))
        .h(px(theme::sized(theme::SPLIT_ROW_HEIGHT_PX)))
        .px(px(theme::SPACE_12_PX))
        .type_secondary()
}

fn row_view(row_data: SplitRow<'_>, movable: bool, on_action: &SplitHandler) -> AnyElement {
    let palette = theme::palette();
    match row_data {
        SplitRow::Commit { card, first, last } => {
            commit_row(card, first, last, movable, on_action).into_any_element()
        }
        SplitRow::Rest { blocks } => row()
            .border_t_1()
            .border_color(rgb(palette.border))
            .child(layout::flexible().child(meta_text(copy::split_rest(blocks))))
            .child(move_here(SPLIT_REST_MOVE_ID, SplitBucket::Rest, movable, on_action))
            .into_any_element(),
        SplitRow::Block { block, selected } => {
            let select = Rc::clone(on_action);
            let number = block.number;
            let line = row()
                .pl(px(theme::SPACE_32_PX))
                .when(selected, |line| line.bg(palette.range_bg.rgba()))
                .child(layout::flexible().truncate().child(copy::split_path(block)))
                .child(muted_text(copy::split_block(block)))
                .child(
                    div().text_color(rgb(palette.success)).child(format!("+{}", block.additions)),
                )
                .child(
                    div().text_color(rgb(palette.danger)).child(format!("-{}", block.deletions)),
                );
            line.id(split_block_id(number))
                .cursor_pointer()
                .on_click(move |_, _, cx| select(SplitAction::Select(number), cx))
                .into_any_element()
        }
    }
}

fn move_here(
    id: impl Into<gpui::ElementId>,
    bucket: SplitBucket,
    movable: bool,
    on_action: &SplitHandler,
) -> Stateful<Div> {
    let handler = Rc::clone(on_action);
    button(
        ButtonKind::Ghost,
        id,
        copy::SPLIT_MOVE_HERE,
        press_if(movable, move |_, _, cx| handler(SplitAction::MoveSelected(bucket), cx)),
    )
}

fn commit_row(
    card: &SplitCard,
    first: bool,
    last: bool,
    movable: bool,
    on_action: &SplitHandler,
) -> Div {
    let key = card.key;
    let rename = Rc::clone(on_action);
    let message = text_input(
        split_message_id(key),
        &card.text.summary,
        copy::SPLIT_MESSAGE_PLACEHOLDER,
        move |text, _, cx| rename(SplitAction::Rename(key, text), cx),
    );
    let tool = |slug: &str, icon, label, enabled: bool, action: SplitAction| {
        let handler = Rc::clone(on_action);
        icon_button(
            split_action_id(key, slug),
            icon,
            label,
            IconButtonKind::Chrome,
            press_if(enabled, move |_, _, cx| handler(action.clone(), cx)),
        )
    };
    row()
        .border_t_1()
        .border_color(rgb(theme::palette().border))
        .child(layout::flexible().child(message))
        .child(move_here(
            split_action_id(key, SPLIT_ACTION_MOVE),
            SplitBucket::Commit(key),
            movable,
            on_action,
        ))
        .child(tool(
            SPLIT_ACTION_BODY,
            IconName::Pencil,
            copy::SPLIT_BODY,
            true,
            SplitAction::Detail(key),
        ))
        .child(tool(
            SPLIT_ACTION_UP,
            IconName::ChevronUp,
            copy::SPLIT_UP,
            !first,
            SplitAction::Up(key),
        ))
        .child(tool(
            SPLIT_ACTION_DOWN,
            IconName::ChevronDown,
            copy::SPLIT_DOWN,
            !last,
            SplitAction::Down(key),
        ))
        .child(tool(
            SPLIT_ACTION_JOIN,
            IconName::GitMerge,
            copy::SPLIT_JOIN,
            !first,
            SplitAction::Join(key),
        ))
        .child(tool(
            SPLIT_ACTION_REMOVE,
            IconName::Trash,
            copy::SPLIT_REMOVE,
            true,
            SplitAction::Remove(key),
        ))
}

fn footer(props: &SplitModal<'_>, on_action: &SplitHandler) -> Div {
    let commits = props.model.map_or(0, SplitModel::commit_count);
    let ready =
        commits > 0 && props.model.is_some_and(|model| !model.is_empty()) && !props.creating;
    let cancel = Rc::clone(on_action);
    let create = Rc::clone(on_action);
    modal_footer()
        .child(div().flex_1())
        .child(button(
            ButtonKind::Ghost,
            SPLIT_CANCEL_ID,
            copy::SPLIT_CANCEL,
            press_if(!props.creating, move |_, _, cx| cancel(SplitAction::Close, cx)),
        ))
        .child(button(
            ButtonKind::Primary,
            SPLIT_CREATE_ID,
            copy::split_create(commits),
            press_if(ready, move |_, _, cx| create(SplitAction::Create, cx)),
        ))
}
