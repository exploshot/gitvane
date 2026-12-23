use crate::molecules::content_layout as layout;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle, KeyDownEvent, ScrollHandle, div, px, rgb};
use gpui_base::v_flex;

use crate::atoms::{
    ActionHandler, ButtonKind, IconButtonKind, IconName, action_click, button, edit_action,
    icon_button, mono_text, muted_text, press, press_if, pressable, scrolled_rows, text_input,
    virtual_list,
};
use crate::copy;
use crate::element_ids::{
    REVISION_BROWSER_BACK_ID, REVISION_BROWSER_CLOSE_ID, REVISION_BROWSER_EMPTY_SELECTOR,
    REVISION_BROWSER_FILE_ID, REVISION_BROWSER_FIND_ID, REVISION_BROWSER_LIST_ID,
    REVISION_BROWSER_MODAL_SELECTOR, REVISION_BROWSER_SEARCH_ID, revision_browser_row_id,
};
use crate::model::{
    BrowserRow, FileState, RevisionBrowserAction, RevisionBrowserModel, syntax_language,
};
use crate::molecules::image_sheet;
use crate::organisms::{
    ModalSections, ModalShell, SourceEditor, modal_bar, modal_empty, modal_footer, modal_shell,
    source_editor,
};
use crate::theme::{self, ThemeStyle};

pub type RevisionBrowserHandler = ActionHandler<RevisionBrowserAction>;

pub struct RevisionBrowser<'a> {
    pub model: &'a RevisionBrowserModel,
    pub short_revision: &'a str,
    pub focus: &'a FocusHandle,
    pub scroll: &'a ScrollHandle,
}

pub fn revision_browser(
    props: &RevisionBrowser<'_>,
    on_action: &RevisionBrowserHandler,
) -> AnyElement {
    let escape = Rc::clone(on_action);
    let file_open = props.model.file().is_some();
    modal_shell(
        &ModalShell {
            selector: REVISION_BROWSER_MODAL_SELECTOR,
            width_px: theme::REVISION_BROWSER_WIDTH_PX,
            height_px: theme::REVISION_BROWSER_HEIGHT_PX,
            focus: props.focus,
        },
        ModalSections {
            header: header(props, on_action),
            toolbar: toolbar(props, on_action),
            body: body(props, on_action),
            footer: footer(props),
        },
        move |_: &KeyDownEvent, _, cx| {
            escape(
                if file_open { RevisionBrowserAction::Back } else { RevisionBrowserAction::Close },
                cx,
            )
        },
    )
}

fn header(props: &RevisionBrowser<'_>, on_action: &RevisionBrowserHandler) -> Div {
    modal_bar()
        .child(
            div()
                .type_primary()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(copy::revision_browser_title(props.short_revision)),
        )
        .child(div().flex_1())
        .child(icon_button(
            REVISION_BROWSER_CLOSE_ID,
            IconName::X,
            copy::REVISION_BROWSER_CLOSE,
            IconButtonKind::Chrome,
            press(action_click(on_action, RevisionBrowserAction::Close)),
        ))
}

fn toolbar(props: &RevisionBrowser<'_>, on_action: &RevisionBrowserHandler) -> Div {
    let model = props.model;
    if let Some((path, line, _)) = model.file() {
        return modal_bar()
            .child(button(
                ButtonKind::Secondary,
                REVISION_BROWSER_BACK_ID,
                copy::REVISION_BROWSER_BACK,
                press(action_click(on_action, RevisionBrowserAction::Back)),
            ))
            .child(mono_text(
                copy::revision_browser_file_title(path, line),
                theme::palette().text_muted,
            ));
    }
    modal_bar()
        .child(
            div().flex_1().min_w(px(theme::CHECK_LOG_FIND_WIDTH_PX)).child(
                text_input(
                    REVISION_BROWSER_FIND_ID,
                    model.query(),
                    copy::REVISION_BROWSER_FIND_PLACEHOLDER,
                    edit_action(on_action, RevisionBrowserAction::Query),
                )
                .on_enter_action(on_action, RevisionBrowserAction::Search),
            ),
        )
        .child(button(
            ButtonKind::Primary,
            REVISION_BROWSER_SEARCH_ID,
            copy::REVISION_BROWSER_SEARCH,
            press_if(
                !model.query().trim().is_empty() && !model.searching(),
                action_click(on_action, RevisionBrowserAction::Search),
            ),
        ))
}

fn body(props: &RevisionBrowser<'_>, on_action: &RevisionBrowserHandler) -> Div {
    let model = props.model;
    if let Some((path, line, state)) = model.file() {
        return match state {
            FileState::Loading => empty(copy::REVISION_BROWSER_FILE_LOADING),
            FileState::Unavailable(reason) => empty(copy::REVISION_BROWSER_FILE_UNAVAILABLE)
                .children(reason.clone().map(muted_text)),
            FileState::Ready(text) => file_body(path, text, line),
            FileState::Drawing(preview) => image_sheet(preview),
        };
    }
    if model.tree_unavailable() {
        return empty(copy::REVISION_BROWSER_UNAVAILABLE);
    }
    if model.loading() {
        return empty(copy::REVISION_BROWSER_LOADING);
    }
    if model.searching() {
        return empty(copy::REVISION_BROWSER_SEARCHING);
    }
    if model.search_unavailable() {
        return empty(copy::REVISION_BROWSER_UNAVAILABLE);
    }
    if model.row_count() == 0 {
        return empty(if model.show_hits() {
            copy::REVISION_BROWSER_NO_HITS
        } else {
            copy::REVISION_BROWSER_EMPTY
        });
    }
    list(props, on_action)
}

fn empty(line: &'static str) -> Div {
    modal_empty(line, REVISION_BROWSER_EMPTY_SELECTOR)
}

fn file_body(path: &str, text: &str, line: Option<usize>) -> Div {
    let row = line.and_then(|line| u32::try_from(line.saturating_sub(1)).ok());
    v_flex().flex_1().min_h_0().child(source_editor(SourceEditor {
        path,
        input: text_input(REVISION_BROWSER_FILE_ID, text, copy::SOURCE_PLACEHOLDER, |_, _, _| {})
            .language(syntax_language(path))
            .fill_height()
            .readonly(true)
            .reveal_row(row)
            .into_any_element(),
        dirty: false,
        saving: false,
        stale: false,
        actions: None,
    }))
}

fn list(props: &RevisionBrowser<'_>, on_action: &RevisionBrowserHandler) -> Div {
    let model = props.model;
    let total = model.row_count();
    let window = scrolled_rows(props.scroll, total, theme::REVISION_BROWSER_ROW_HEIGHT_PX);
    let rows = window
        .clone()
        .filter_map(|position| Some(row(position, &model.row(position)?, on_action)))
        .collect();
    v_flex().flex_1().min_h_0().child(
        virtual_list(
            REVISION_BROWSER_LIST_ID,
            props.scroll,
            total,
            window,
            theme::REVISION_BROWSER_ROW_HEIGHT_PX,
            rows,
        )
        .flex_1()
        .min_w_0(),
    )
}

fn row(position: usize, entry: &BrowserRow, on_action: &RevisionBrowserHandler) -> AnyElement {
    let palette = theme::palette();
    pressable(
        layout::inline(px(theme::SPACE_12_PX))
            .h(px(theme::REVISION_BROWSER_ROW_HEIGHT_PX))
            .px(px(theme::SPACE_12_PX))
            .type_secondary()
            .child(div().flex_none().child(mono_text(entry.path.clone(), palette.text)))
            .children(entry.line.zip(entry.text.as_ref()).map(|(line, text)| {
                layout::flexible().truncate().child(mono_text(
                    copy::revision_browser_hit(line, text.trim()),
                    palette.text_muted,
                ))
            })),
        revision_browser_row_id(position),
        press(action_click(on_action, RevisionBrowserAction::Open(position))),
    )
    .hover(|row| row.bg(rgb(palette.wash_hover)))
    .into_any_element()
}

fn footer(props: &RevisionBrowser<'_>) -> Div {
    let model = props.model;
    let count = if model.show_hits() {
        copy::revision_browser_shown(model.row_count(), model.row_count())
    } else {
        copy::revision_browser_shown(model.row_count(), model.total_paths())
    };
    modal_footer()
        .child(count)
        .children(model.truncated().then_some(copy::REVISION_BROWSER_TRUNCATED))
        .child(div().flex_1())
        .child(copy::REVISION_BROWSER_KEY_HINT)
}
