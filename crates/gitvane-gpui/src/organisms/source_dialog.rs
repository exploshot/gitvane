use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, Stateful, div, px, rgb};

use crate::atoms::{ActionHandler, action_button, action_click, section_title};
use crate::copy;
use crate::element_ids::{
    SOURCE_BACK_ID, SOURCE_BROWSE_ID, SOURCE_DIALOG_CANCEL_ID, SOURCE_DIALOG_SELECTOR,
    SOURCE_EMPTY_SELECTOR, SOURCE_LIST_ID, SOURCE_MANUAL_ID, SOURCE_PARENT_ID, SOURCE_SUBMIT_ID,
    source_field_id, source_row_id,
};
use crate::model::{RemoteStep, SourceDialogAction, SourceField, SourceForm, SourceKind};
use crate::molecules::{
    FIELD_MIN_HEIGHT_PX, empty_state, labeled_input, menu_row, searched_empty_state,
};
use crate::theme;

type Handler = ActionHandler<SourceDialogAction>;

fn field_row(form: &SourceForm, field: SourceField, on_action: &Handler) -> Div {
    let id = source_field_id(field.slug());
    let selector = id.to_string();
    div().debug_selector(move || selector).child(labeled_input(
        id,
        field.label(),
        form.text(field),
        field.placeholder(),
        form.focused() == Some(field),
        FIELD_MIN_HEIGHT_PX,
        action_click(on_action, SourceDialogAction::Focus(field)),
    ))
}

fn button(
    id: &'static str,
    label: &'static str,
    action: SourceDialogAction,
    on_action: &Handler,
) -> Div {
    div().debug_selector(|| id.to_owned()).child(action_button(
        id,
        label,
        true,
        action_click(on_action, action),
    ))
}

fn list_row(
    id: SharedString,
    label: impl Into<SharedString>,
    action: SourceDialogAction,
    on_action: &Handler,
) -> AnyElement {
    let selector = id.to_string();
    div()
        .debug_selector(move || selector)
        .child(menu_row(id, label, true, false, action_click(on_action, action)))
        .into_any_element()
}

fn list(rows: Vec<AnyElement>) -> Stateful<Div> {
    div()
        .id(SOURCE_LIST_ID)
        .flex()
        .flex_col()
        .max_h(px(theme::SOURCE_LIST_MAX_HEIGHT_PX))
        .overflow_y_scroll()
        .children(rows)
}

fn host_label(alias: &str, hostname: Option<&str>) -> String {
    match hostname {
        Some(hostname) => format!("{alias} ({hostname})"),
        None => alias.to_owned(),
    }
}

fn hosts_body(form: &SourceForm, on_action: &Handler) -> Vec<AnyElement> {
    let hosts = form.visible_hosts();
    let listing = if !form.hosts_loaded() {
        div().into_any_element()
    } else if !hosts.is_empty() {
        list(
            hosts
                .iter()
                .enumerate()
                .map(|(index, host)| {
                    list_row(
                        source_row_id(index),
                        host_label(&host.alias, host.hostname.as_deref()),
                        SourceDialogAction::SelectHost(index),
                        on_action,
                    )
                })
                .collect(),
        )
        .into_any_element()
    } else if form.text(SourceField::Search).trim().is_empty() {
        empty_state(copy::REMOTE_HOSTS_EMPTY, None, SOURCE_EMPTY_SELECTOR).into_any_element()
    } else {
        searched_empty_state(copy::REMOTE_HOSTS_NO_MATCH, SOURCE_EMPTY_SELECTOR).into_any_element()
    };
    vec![
        field_row(form, SourceField::Search, on_action).into_any_element(),
        listing,
        div()
            .flex()
            .gap_2()
            .child(button(
                SOURCE_MANUAL_ID,
                copy::REMOTE_MANUAL_ENTRY,
                SourceDialogAction::EnterManual,
                on_action,
            ))
            .child(cancel(on_action))
            .into_any_element(),
    ]
}

fn directory_rows(form: &SourceForm, on_action: &Handler) -> Vec<AnyElement> {
    let parent = form.parent_path().map(|_| {
        list_row(
            SharedString::from(SOURCE_PARENT_ID),
            copy::REMOTE_PARENT_DIRECTORY,
            SourceDialogAction::ParentDirectory,
            on_action,
        )
    });
    let directories = form.directories();
    let truncation = (directories.len() > theme::SOURCE_LIST_MAX_ROWS).then(|| {
        empty_state(copy::REMOTE_DIRECTORIES_TRUNCATED, None, SOURCE_EMPTY_SELECTOR)
            .into_any_element()
    });
    let entries =
        directories.iter().take(theme::SOURCE_LIST_MAX_ROWS).enumerate().map(|(index, entry)| {
            list_row(
                source_row_id(index),
                entry.name.clone(),
                SourceDialogAction::OpenDirectory(index),
                on_action,
            )
        });
    parent.into_iter().chain(entries).chain(truncation).collect()
}

fn details_body(form: &SourceForm, on_action: &Handler) -> Vec<AnyElement> {
    let rows = directory_rows(form, on_action);
    let browser = if !form.has_listing() {
        None
    } else if rows.is_empty() {
        Some(
            empty_state(copy::REMOTE_DIRECTORIES_EMPTY, None, SOURCE_EMPTY_SELECTOR)
                .into_any_element(),
        )
    } else {
        Some(list(rows).into_any_element())
    };
    vec![
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(section_title(form.text(SourceField::Host).to_owned()))
            .child(button(
                SOURCE_BACK_ID,
                copy::REMOTE_CHANGE_HOST,
                SourceDialogAction::BackToHosts,
                on_action,
            ))
            .into_any_element(),
        field_row(form, SourceField::Path, on_action).into_any_element(),
        button(SOURCE_BROWSE_ID, copy::REMOTE_BROWSE, SourceDialogAction::ListDirectory, on_action)
            .into_any_element(),
    ]
    .into_iter()
    .chain(browser)
    .chain([
        field_row(form, SourceField::Label, on_action).into_any_element(),
        submit_row(form, None, on_action).into_any_element(),
    ])
    .collect()
}

fn cancel(on_action: &Handler) -> Div {
    button(SOURCE_DIALOG_CANCEL_ID, copy::DIALOG_CANCEL, SourceDialogAction::Cancel, on_action)
}

fn submit_row(form: &SourceForm, extra: Option<Div>, on_action: &Handler) -> Div {
    let kind = form.kind();
    let browse = (kind == SourceKind::Clone).then(|| {
        button(SOURCE_BROWSE_ID, copy::CLONE_BROWSE, SourceDialogAction::Browse, on_action)
    });
    div()
        .flex()
        .gap_2()
        .child(button(SOURCE_SUBMIT_ID, kind.submit_label(), SourceDialogAction::Submit, on_action))
        .children(browse)
        .children(extra)
        .child(cancel(on_action))
}

fn fields_body(form: &SourceForm, on_action: &Handler) -> Vec<AnyElement> {
    let back =
        (form.step() == RemoteStep::Manual && form.kind() == SourceKind::Remote).then(|| {
            button(
                SOURCE_BACK_ID,
                copy::REMOTE_BACK_TO_HOSTS,
                SourceDialogAction::BackToHosts,
                on_action,
            )
        });
    form.fields()
        .iter()
        .map(|field| field_row(form, *field, on_action).into_any_element())
        .chain([submit_row(form, back, on_action).into_any_element()])
        .collect()
}

pub fn source_dialog(form: &SourceForm, on_action: &Handler) -> Div {
    let palette = theme::palette();
    let body = match (form.kind(), form.step()) {
        (SourceKind::Remote, RemoteStep::Hosts) => hosts_body(form, on_action),
        (SourceKind::Remote, RemoteStep::Details) => details_body(form, on_action),
        _ => fields_body(form, on_action),
    };
    div()
        .debug_selector(|| SOURCE_DIALOG_SELECTOR.to_owned())
        .w(px(theme::SOURCE_DIALOG_WIDTH_PX))
        .flex()
        .flex_col()
        .gap_3()
        .p_4()
        .rounded_md()
        .border_1()
        .border_color(rgb(palette.border))
        .bg(rgb(palette.surface_raised))
        .child(section_title(form.kind().title()))
        .children(body)
}
