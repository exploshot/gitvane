use crate::molecules::content_layout as layout;
use gitvane_terminal::{PastePreview, PastePreviewLine};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Div, FocusHandle, KeyDownEvent, ScrollHandle, SharedString,
    Window, div, px, rgb,
};
use std::rc::Rc;

use crate::atoms::{
    ActionHandler, ButtonKind, ClickHandler, ConfirmHint, ConfirmKeys, IconButtonKind, IconName,
    ScrollRegion, action_click, action_press, action_press_if, button, compact_tab, flow_list,
    flow_window, focus_ring, icon_button, muted_text, pressable, secondary_button, section_title,
    status_dot, text_input,
};
use crate::copy;
use crate::element_ids::{
    ConfirmationIds, KEY_ESCAPE, TERMINAL_CLOSE_TAB_CONFIRMATION, TERMINAL_NEW_TAB_ID,
    TERMINAL_PASTE_CANCEL_ID, TERMINAL_PASTE_CONFIRM_ID, TERMINAL_PASTE_KEYS_ID,
    TERMINAL_PASTE_LIST_ID, TERMINAL_PASTE_SELECTOR, TERMINAL_QUIT_CONFIRMATION,
    TERMINAL_SEARCH_BAR_SELECTOR, TERMINAL_SEARCH_CLOSE_ID, TERMINAL_SEARCH_INPUT_ID,
    TERMINAL_SEARCH_NEXT_ID, TERMINAL_SEARCH_PREVIOUS_ID, TERMINAL_SEARCH_TOGGLE_ID,
    TERMINAL_TAB_BAR_SELECTOR, TERMINAL_TAB_LIST_ID, terminal_restart_id, terminal_tab_close_id,
    terminal_tab_id, terminal_tab_rename_button_id, terminal_tab_rename_cancel_id,
    terminal_tab_rename_commit_id, terminal_tab_rename_input_id,
};
use crate::model::{
    ConsequenceView, ManagementConfirmation, RowHeights, TerminalEndReason, TerminalPanelAction,
    TerminalTab, TerminalTabId, TerminalTabStatus, TerminalTabs, columns_for, wrapped_rows,
};
use crate::organisms::{
    ModalSections, ModalShell, labelled_confirmation, modal_shell, trapped_modal,
    unsent_confirmation,
};
use crate::theme;

fn tab_label(tab: &TerminalTab, bell: bool) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(px(theme::SPACE_4_PX))
        .min_w_0()
        .child(div().min_w_0().truncate().child(tab.name()))
        .when(bell, |row| row.child(status_dot(theme::palette().accent)))
}

fn renaming_input(
    id: TerminalTabId,
    text: &str,
    on_action: &ActionHandler<TerminalPanelAction>,
) -> impl IntoElement {
    text_input(
        terminal_tab_rename_input_id(id),
        text,
        copy::TERMINAL_RENAME_TAB,
        action_edit(on_action, TerminalPanelAction::RenameEdit),
    )
    .autofocus(true)
    .on_enter_action(on_action, TerminalPanelAction::CommitRename)
}

fn terminal_tab(
    tab: &TerminalTab,
    selected: bool,
    bell: bool,
    renaming: Option<&str>,
    on_action: &ActionHandler<TerminalPanelAction>,
) -> impl IntoElement {
    let id = tab.id();
    let body = div()
        .flex()
        .items_center()
        .gap(px(theme::SPACE_8_PX))
        .h(px(theme::sized(theme::TERMINAL_TAB_HEIGHT_PX)))
        .min_w(px(theme::TERMINAL_TAB_MIN_WIDTH_PX))
        .max_w(px(theme::TERMINAL_TAB_MAX_WIDTH_PX))
        .px(px(theme::SPACE_8_PX));
    let body = match renaming {
        Some(text) => body
            .child(renaming_input(id, text, on_action))
            .child(icon_button(
                terminal_tab_rename_commit_id(id),
                IconName::Check,
                copy::TERMINAL_RENAME_TAB,
                IconButtonKind::Compact,
                action_press(on_action, TerminalPanelAction::CommitRename),
            ))
            .child(icon_button(
                terminal_tab_rename_cancel_id(id),
                IconName::X,
                copy::CANCEL,
                IconButtonKind::Compact,
                action_press(on_action, TerminalPanelAction::CancelRename),
            )),
        None => body
            .child(tab_label(tab, bell))
            .child(icon_button(
                terminal_tab_rename_button_id(id),
                IconName::Pencil,
                copy::TERMINAL_RENAME_TAB,
                IconButtonKind::Compact,
                action_press(on_action, TerminalPanelAction::BeginRename(id)),
            ))
            .child(icon_button(
                terminal_tab_close_id(id),
                IconName::X,
                copy::TERMINAL_CLOSE_TAB,
                IconButtonKind::Compact,
                action_press(on_action, TerminalPanelAction::CloseTab(id)),
            )),
    };
    compact_tab(
        pressable(
            body,
            terminal_tab_id(id),
            action_press(on_action, TerminalPanelAction::SelectTab(id)),
        ),
        selected,
    )
    .debug_selector(move || terminal_tab_id(id).to_string())
}

pub fn terminal_tab_bar(
    tabs: &TerminalTabs,
    bell_tabs: &[TerminalTabId],
    renaming: Option<&(TerminalTabId, String)>,
    search: Option<AnyElement>,
    agent_notice: Option<&str>,
    on_action: &ActionHandler<TerminalPanelAction>,
) -> impl IntoElement {
    let searching = search.is_some();
    div()
        .id("terminal-tab-bar")
        .debug_selector(|| TERMINAL_TAB_BAR_SELECTOR.to_owned())
        .flex()
        .items_center()
        .gap(px(theme::SPACE_4_PX))
        .h(px(theme::sized(theme::TERMINAL_TAB_HEIGHT_PX)))
        .px(px(theme::SPACE_4_PX))
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(theme::SPACE_4_PX))
                .min_w_0()
                .children(tabs.iter().map(|tab| {
                    let is_renaming = renaming.filter(|(id, _)| *id == tab.id());
                    terminal_tab(
                        tab,
                        tabs.active_id() == Some(tab.id()),
                        bell_tabs.contains(&tab.id()),
                        is_renaming.map(|(_, text)| text.as_str()),
                        on_action,
                    )
                }))
                .scroll_x(TERMINAL_TAB_LIST_ID),
        )
        .child(icon_button(
            TERMINAL_NEW_TAB_ID,
            IconName::Plus,
            copy::TERMINAL_NEW_TAB,
            IconButtonKind::Compact,
            action_press_if(!tabs.is_full(), on_action, TerminalPanelAction::NewTab),
        ))
        .child(div().flex_1().min_w_0().px(px(theme::SPACE_8_PX)).children(search.or_else(|| {
            agent_notice.map(|notice| {
                div().truncate().child(muted_text(notice.to_owned())).into_any_element()
            })
        })))
        .child(icon_button(
            TERMINAL_SEARCH_TOGGLE_ID,
            IconName::Search,
            copy::TERMINAL_SEARCH_PLACEHOLDER,
            IconButtonKind::Toggle { pressed: searching },
            action_press(on_action, TerminalPanelAction::ToggleSearch),
        ))
}

fn action_edit(
    on_action: &ActionHandler<TerminalPanelAction>,
    build: fn(String) -> TerminalPanelAction,
) -> impl Fn(String, &mut Window, &mut App) + 'static {
    let on_action = on_action.clone();
    move |text, _window, cx| on_action(build(text), cx)
}

pub fn terminal_search_bar(
    query: &str,
    has_match: bool,
    match_summary: Option<(usize, usize)>,
    on_action: &ActionHandler<TerminalPanelAction>,
) -> impl IntoElement {
    let close_on_escape = on_action.clone();
    layout::inline(layout::NORMAL)
        .debug_selector(|| TERMINAL_SEARCH_BAR_SELECTOR.to_owned())
        .on_key_down(move |event: &KeyDownEvent, _, cx| {
            if event.keystroke.key == KEY_ESCAPE {
                close_on_escape(TerminalPanelAction::CloseSearch, cx);
            }
        })
        .child(
            div().w(px(theme::CHECK_LOG_FIND_WIDTH_PX)).flex_none().child(
                text_input(
                    TERMINAL_SEARCH_INPUT_ID,
                    query,
                    copy::TERMINAL_SEARCH_PLACEHOLDER,
                    action_edit(on_action, TerminalPanelAction::SearchEdit),
                )
                .autofocus(true)
                .invalid(!query.is_empty() && !has_match)
                .on_enter_action(on_action, TerminalPanelAction::SearchNext),
            ),
        )
        .child(div().w(px(theme::TERMINAL_SEARCH_COUNT_WIDTH_PX)).flex_none().children(
            match_summary.map(|(index, total)| {
                muted_text(if total == 0 {
                    copy::TERMINAL_SEARCH_NO_MATCH.to_owned()
                } else {
                    copy::terminal_search_match_count(index, total)
                })
            }),
        ))
        .child(div().flex_1())
        .child(icon_button(
            TERMINAL_SEARCH_PREVIOUS_ID,
            IconName::ChevronUp,
            copy::TERMINAL_SEARCH_PREVIOUS,
            IconButtonKind::Compact,
            action_press(on_action, TerminalPanelAction::SearchPrevious),
        ))
        .child(icon_button(
            TERMINAL_SEARCH_NEXT_ID,
            IconName::ChevronDown,
            copy::TERMINAL_SEARCH_NEXT,
            IconButtonKind::Compact,
            action_press(on_action, TerminalPanelAction::SearchNext),
        ))
        .child(icon_button(
            TERMINAL_SEARCH_CLOSE_ID,
            IconName::X,
            copy::TERMINAL_SEARCH_CLOSE,
            IconButtonKind::Compact,
            action_press(on_action, TerminalPanelAction::CloseSearch),
        ))
}

pub fn terminal_end_message(
    tab: &TerminalTab,
    on_action: &ActionHandler<TerminalPanelAction>,
) -> Option<impl IntoElement> {
    let id = tab.id();
    let message = match tab.status() {
        TerminalTabStatus::Running => return None,
        TerminalTabStatus::Ended(TerminalEndReason::Failed { .. })
        | TerminalTabStatus::FailedToStart(_) => copy::TERMINAL_NOT_RUNNING.to_owned(),
        TerminalTabStatus::Ended(reason) => reason.message(),
    };
    Some(
        div()
            .flex()
            .items_center()
            .gap(px(theme::SPACE_8_PX))
            .h(px(theme::TERMINAL_END_MESSAGE_HEIGHT_PX))
            .px(px(theme::SPACE_12_PX))
            .bg(rgb(theme::palette().surface_raised))
            .border_t_1()
            .border_color(rgb(theme::palette().border))
            .child(div().flex_1().child(muted_text(message)))
            .children((!tab.is_machine()).then(|| {
                icon_button(
                    terminal_restart_id(id),
                    IconName::RefreshCw,
                    copy::TERMINAL_RESTART,
                    IconButtonKind::Compact,
                    action_press(on_action, TerminalPanelAction::RestartTab(id)),
                )
            })),
    )
}

fn program_confirmation(
    ids: ConfirmationIds,
    text: &ManagementConfirmation,
    lines: &[String],
    focus: &FocusHandle,
    on_confirm: ClickHandler,
    on_cancel: ClickHandler,
) -> AnyElement {
    let consequence = ConsequenceView {
        lines: lines.iter().cloned().map(SharedString::from).collect(),
        blockers: Vec::new(),
        confirmable: true,
        prefer_revert: false,
        rewrites_published: false,
        reserves_space: true,
        listed: Vec::new(),
    };
    trapped_modal(
        labelled_confirmation(
            ids,
            text,
            &consequence,
            (ButtonKind::Primary, copy::CANCEL, None),
            true,
            on_confirm,
            on_cancel,
        ),
        focus,
    )
}

pub fn terminal_busy_confirmation(
    (title, warning, confirm): (&'static str, &'static str, &'static str),
    subject: &str,
    lines: &[String],
    focus: &FocusHandle,
    on_action: &ActionHandler<TerminalPanelAction>,
) -> AnyElement {
    let text = ManagementConfirmation { title, warning, confirm, subject: subject.to_owned() };
    program_confirmation(
        TERMINAL_CLOSE_TAB_CONFIRMATION,
        &text,
        lines,
        focus,
        Box::new(action_click(on_action, TerminalPanelAction::ConfirmCloseTab)),
        Box::new(action_click(on_action, TerminalPanelAction::CancelCloseTab)),
    )
}

pub fn leaving_confirmation(
    unsent: String,
    programs: &[String],
    focus: &FocusHandle,
    on_confirm: ClickHandler,
    on_cancel: ClickHandler,
) -> AnyElement {
    if programs.is_empty() {
        return unsent_confirmation(unsent, on_confirm, on_cancel);
    }
    let warning = if unsent.is_empty() {
        copy::TERMINAL_QUIT_WARNING
    } else {
        copy::TERMINAL_QUIT_AND_DISCARD_WARNING
    };
    let text = ManagementConfirmation {
        title: copy::TERMINAL_QUIT_TITLE,
        warning,
        confirm: copy::TERMINAL_QUIT_CONFIRM,
        subject: unsent,
    };
    program_confirmation(TERMINAL_QUIT_CONFIRMATION, &text, programs, focus, on_confirm, on_cancel)
}

fn terminal_paste_header(preview: &PastePreview) -> Div {
    let palette = theme::palette();
    let header = div()
        .flex()
        .flex_col()
        .gap(px(theme::SPACE_4_PX))
        .px(px(theme::SPACE_12_PX))
        .py(px(theme::SPACE_8_PX))
        .border_b_1()
        .border_color(rgb(palette.border))
        .child(section_title(copy::TERMINAL_PASTE_TITLE))
        .child(muted_text(copy::TERMINAL_PASTE_WARNING))
        .child(muted_text(copy::terminal_paste_detail(preview.line_count)));
    if preview.invisible_char_count == 0 {
        return header;
    }
    header
        .child(muted_text(copy::TERMINAL_PASTE_SUSPICIOUS_WARNING).text_color(rgb(palette.danger)))
        .child(muted_text(copy::terminal_paste_invisible_detail(preview.invisible_char_count)))
}

fn paste_preview_columns() -> Option<usize> {
    columns_for(
        theme::CONFIRM_MODAL_WIDTH_PX - theme::SPACE_12_PX * 2.0,
        theme::sized(theme::TYPE_ROW_SECONDARY_PX),
    )
}

fn paste_preview_row(line: &PastePreviewLine, columns: Option<usize>) -> AnyElement {
    let rows = wrapped_rows(&line.text, columns);
    div()
        .flex()
        .flex_col()
        .size_full()
        .px(px(theme::SPACE_12_PX))
        .font_family(theme::MONO_FONT_FAMILY)
        .text_size(px(theme::sized(theme::TYPE_ROW_SECONDARY_PX)))
        .children(rows.into_iter().map(|segment| {
            div().h(px(theme::TERMINAL_PASTE_LINE_HEIGHT_PX)).child(segment.to_owned())
        }))
        .into_any_element()
}

fn terminal_paste_footer(on_action: &ActionHandler<TerminalPanelAction>) -> Div {
    let confirm = action_click(on_action, TerminalPanelAction::ConfirmPaste);
    let cancel = action_click(on_action, TerminalPanelAction::CancelPaste);
    let confirm_press = action_press(on_action, TerminalPanelAction::ConfirmPaste);
    let cancel_click = action_click(on_action, TerminalPanelAction::CancelPaste);
    div().child(ConfirmKeys::new(
        TERMINAL_PASTE_KEYS_ID,
        Some(Rc::new(move |window, cx| confirm(&ClickEvent::default(), window, cx))),
        Rc::new(move |window, cx| cancel(&ClickEvent::default(), window, cx)),
        move |focus| {
            div()
                .flex()
                .items_center()
                .gap(px(theme::SPACE_8_PX))
                .px(px(theme::SPACE_12_PX))
                .py(px(theme::SPACE_8_PX))
                .border_t_1()
                .border_color(rgb(theme::palette().border))
                .child(
                    button(
                        ButtonKind::Primary,
                        TERMINAL_PASTE_CONFIRM_ID,
                        copy::TERMINAL_PASTE_CONFIRM,
                        confirm_press,
                    )
                    .child(ConfirmHint),
                )
                .child(focus_ring(
                    secondary_button(TERMINAL_PASTE_CANCEL_ID, copy::CANCEL, cancel_click),
                    focus,
                ))
                .into_any_element()
        },
    ))
}

pub fn terminal_paste_confirmation(
    preview: &PastePreview,
    scroll: &ScrollHandle,
    focus: &FocusHandle,
    on_action: &ActionHandler<TerminalPanelAction>,
) -> AnyElement {
    let columns = paste_preview_columns();
    let heights = RowHeights::stacked(
        theme::TERMINAL_PASTE_LINE_HEIGHT_PX,
        preview.lines.iter().map(|line| wrapped_rows(&line.text, columns).len()),
    );
    let window = flow_window(scroll, &heights);
    let rows: Vec<AnyElement> = window
        .clone()
        .filter_map(|index| preview.lines.get(index))
        .map(|line| paste_preview_row(line, columns))
        .collect();
    let list = flow_list(TERMINAL_PASTE_LIST_ID, scroll, &heights, window, rows, None);
    modal_shell(
        &ModalShell {
            selector: TERMINAL_PASTE_SELECTOR,
            width_px: theme::CONFIRM_MODAL_WIDTH_PX,
            height_px: theme::TERMINAL_PASTE_MODAL_HEIGHT_PX,
            focus,
        },
        ModalSections {
            header: terminal_paste_header(preview),
            toolbar: div(),
            body: div().flex_1().min_h_0().child(list),
            footer: terminal_paste_footer(on_action),
        },
        {
            let cancel = action_click(on_action, TerminalPanelAction::CancelPaste);
            move |_: &KeyDownEvent, window: &mut Window, cx: &mut App| {
                cancel(&ClickEvent::default(), window, cx)
            }
        },
    )
}
