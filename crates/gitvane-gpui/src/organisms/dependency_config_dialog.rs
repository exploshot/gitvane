use gitvane_core::dependency_config::{ConfigFile, Unavailable};
use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div, px, rgb};

use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, action_click, badge, button, dialog_panel, muted_text,
    pressable, section_title, tab_pill,
};
use crate::copy;
use crate::element_ids::{
    DEPENDENCIES_CONFIG_BODY_ID, DEPENDENCIES_CONFIG_CANCEL_ID, DEPENDENCIES_CONFIG_EMPTY_SELECTOR,
    DEPENDENCIES_CONFIG_SELECTOR, DEPENDENCIES_CONFIG_WRITE_ID, dependencies_config_tab_id,
};
use crate::model::{
    DependencyAction, DependencyConfigDialog, config_note_copy, config_tool_label,
    config_tool_version,
};
use crate::molecules::empty_state;
use crate::theme;

fn tabs(dialog: &DependencyConfigDialog, on_action: &ActionHandler<DependencyAction>) -> Div {
    div().flex().flex_wrap().gap_2().children(dialog.sections().iter().enumerate().map(
        |(index, section)| {
            pressable(
                tab_pill(div().child(config_tool_label(section.tool)), index == dialog.tab()),
                dependencies_config_tab_id(index),
                true,
                action_click(on_action, DependencyAction::PickConfigTab(index)),
            )
        },
    ))
}

fn file_block(dialog: &DependencyConfigDialog, file: &ConfigFile) -> Div {
    let path = file.path.as_str();
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(section_title(SharedString::from(path.to_owned())))
                .children(
                    dialog
                        .replaces(path)
                        .then(|| badge(copy::DEPENDENCY_CONFIG_REPLACES, BadgeTone::Warning)),
                ),
        )
        .child(
            div()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(rgb(theme::palette().border))
                .bg(rgb(theme::palette().surface_sunken))
                .font_family(theme::MONO_FONT_FAMILY)
                .whitespace_normal()
                .child(SharedString::from(file.content.clone())),
        )
        .children(file.notes.iter().map(|note| muted_text(config_note_copy(*note))))
}

fn unavailable_copy(reason: &Unavailable) -> String {
    match reason {
        Unavailable::Unreadable { cause } => copy::dependency_config_unreadable(cause),
        Unavailable::Unmergeable => copy::DEPENDENCY_CONFIG_UNMERGEABLE.to_owned(),
        Unavailable::Scoped { package } => copy::dependency_config_scoped(package),
        Unavailable::Invalid => copy::DEPENDENCY_CONFIG_INVALID.to_owned(),
    }
}

fn body(dialog: &DependencyConfigDialog) -> Stateful<Div> {
    let body = div()
        .id(DEPENDENCIES_CONFIG_BODY_ID)
        .flex()
        .flex_col()
        .gap_3()
        .max_h(px(theme::DEPENDENCY_CONFIG_BODY_MAX_HEIGHT_PX))
        .overflow_y_scroll();
    let empty =
        || empty_state(copy::DEPENDENCY_CONFIG_EMPTY, None, DEPENDENCIES_CONFIG_EMPTY_SELECTOR);
    match dialog.sections().get(dialog.tab()) {
        None if dialog.loaded() => body.child(empty()),
        None => body.child(muted_text(copy::DEPENDENCY_CONFIG_LOADING)),
        Some(section) => match &section.unavailable {
            Some(reason) => body.child(muted_text(SharedString::from(unavailable_copy(reason)))),
            None if section.files.is_empty() => body.child(empty()),
            None => body
                .child(div().child(badge(config_tool_version(section.tool), BadgeTone::Neutral)))
                .children(section.files.iter().map(|file| file_block(dialog, file))),
        },
    }
}

pub fn dependency_config_dialog(
    dialog: &DependencyConfigDialog,
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    let ready = dialog.has_files() && !dialog.writing();
    dialog_panel(theme::palette().border)
        .debug_selector(|| DEPENDENCIES_CONFIG_SELECTOR.to_owned())
        .p_3()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().child(copy::DEPENDENCY_CONFIG_TITLE))
                .child(badge(copy::DEPENDENCY_CONFIG_PREVIEW_PILL, BadgeTone::Info)),
        )
        .child(tabs(dialog, on_action))
        .child(body(dialog))
        .child(
            div()
                .flex()
                .items_center()
                .justify_end()
                .gap_2()
                .child(button(
                    ButtonKind::Secondary,
                    DEPENDENCIES_CONFIG_CANCEL_ID,
                    copy::DEPENDENCY_CONFIG_CANCEL,
                    true,
                    action_click(on_action, DependencyAction::CloseConfig),
                ))
                .child(button(
                    ButtonKind::Primary,
                    DEPENDENCIES_CONFIG_WRITE_ID,
                    copy::DEPENDENCY_CONFIG_WRITE,
                    ready,
                    action_click(on_action, DependencyAction::WriteConfig),
                )),
        )
}
