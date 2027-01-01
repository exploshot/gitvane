use crate::molecules::content_layout as layout;
use crate::symbols;
use gpui::prelude::*;
use gpui::{AnyElement, App, Div, SharedString, Stateful, div, px};
use gpui_component::scroll::Scrollable;

use shared_types::remote_clone::CloneDepthMode;
use shared_types::remote_connect::RemoteDirectoryEntry;

use crate::atoms::{
    ActionHandler, FocusRing, ScrollRegion, action_click, dialog_panel, edit_action, meta_text,
    press, secondary_button, section_title, steady_hint, text_input,
};
use crate::copy;
use crate::element_ids::{
    SOURCE_BACK_ID, SOURCE_BROWSE_ID, SOURCE_CONNECT_ID, SOURCE_DIALOG_CANCEL_ID,
    SOURCE_DIALOG_SELECTOR, SOURCE_EMPTY_SELECTOR, SOURCE_FORGE_ID, SOURCE_LIST_ID,
    SOURCE_MANUAL_ID, SOURCE_NO_SESSION_SELECTOR, SOURCE_PARENT_ID, SOURCE_SUBMIT_ID,
    source_depth_id, source_field_id, source_row_id, source_session_id, source_target_id,
};
use crate::model::{
    CloneTarget, RemoteStep, SourceDialogAction, SourceField, SourceForm, SourceKind,
};
use crate::molecules::{
    choice_segments, empty_state, field_row, focus_segment, menu_row, searched_empty_state,
    segmented_control,
};
use crate::theme;

type Handler = ActionHandler<SourceDialogAction>;

fn source_field(form: &SourceForm, field: SourceField, on_action: &Handler) -> Div {
    let input = text_input(
        source_field_id(field.slug()),
        form.text(field),
        field.placeholder(),
        edit_action(on_action, move |text| SourceDialogAction::Type(field, text)),
    )
    .invalid(form.invalid(field))
    .autofocus(form.fields().first() == Some(&field))
    .on_enter_action(on_action, SourceDialogAction::Enter);
    field_row(source_field_id(field.slug()), field.label(), input)
}

pub fn clone_folder_note(creates: bool) -> Div {
    meta_text(copy::CLONE_FOLDER_WILL_BE_CREATED).when(!creates, |note| note.invisible())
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
        .child(menu_row(id, label, false, press(action_click(on_action, action))))
        .into_any_element()
}

fn list(rows: Vec<AnyElement>) -> Scrollable<Div> {
    gpui_base::v_flex()
        .max_h(px(theme::SOURCE_LIST_MAX_HEIGHT_PX))
        .scroll_y_fit(SOURCE_LIST_ID)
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
        source_field(form, SourceField::Search, on_action).into_any_element(),
        listing,
        layout::row(layout::NORMAL)
            .child(secondary_button(
                SOURCE_MANUAL_ID,
                copy::REMOTE_MANUAL_ENTRY,
                action_click(on_action, SourceDialogAction::EnterManual),
            ))
            .child(cancel(on_action))
            .into_any_element(),
    ]
}

fn directory_label(entry: &RemoteDirectoryEntry) -> String {
    if entry.is_git_repository {
        format!("{} ({})", entry.name, copy::REMOTE_REPOSITORY_BADGE)
    } else {
        entry.name.clone()
    }
}

fn directory_rows(form: &SourceForm, on_action: &Handler) -> Vec<AnyElement> {
    let parent = form.parent_path().map(|_| {
        list_row(
            SharedString::from(SOURCE_PARENT_ID),
            symbols::REMOTE_PARENT_DIRECTORY,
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
                directory_label(entry),
                SourceDialogAction::OpenDirectory(index),
                on_action,
            )
        });
    parent.into_iter().chain(entries).chain(truncation).collect()
}

fn path_browser(form: &SourceForm, on_action: &Handler) -> Vec<AnyElement> {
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
    [
        source_field(form, SourceField::Path, on_action).into_any_element(),
        secondary_button(
            SOURCE_BROWSE_ID,
            copy::REMOTE_BROWSE,
            action_click(on_action, SourceDialogAction::ListDirectory),
        )
        .into_any_element(),
    ]
    .into_iter()
    .chain(browser)
    .chain(
        form.has_listing().then(|| meta_text(copy::REMOTE_HIDDEN_ENTRIES_HINT).into_any_element()),
    )
    .collect()
}

fn details_body(form: &SourceForm, on_action: &Handler) -> Vec<AnyElement> {
    vec![
        layout::inline(layout::NORMAL)
            .child(section_title(form.text(SourceField::Host).to_owned()))
            .child(secondary_button(
                SOURCE_BACK_ID,
                copy::REMOTE_CHANGE_HOST,
                action_click(on_action, SourceDialogAction::BackToHosts),
            ))
            .into_any_element(),
    ]
    .into_iter()
    .chain(
        form.effective_user()
            .map(|user| meta_text(copy::remote_effective_user(user)).into_any_element()),
    )
    .chain(path_browser(form, on_action))
    .chain([
        source_field(form, SourceField::Label, on_action).into_any_element(),
        submit_row(form, None, on_action).into_any_element(),
    ])
    .collect()
}

fn cancel(on_action: &Handler) -> Stateful<Div> {
    secondary_button(
        SOURCE_DIALOG_CANCEL_ID,
        copy::COMMON_CANCEL.as_str(),
        action_click(on_action, SourceDialogAction::Cancel),
    )
}

fn submit_row(form: &SourceForm, extra: Option<Stateful<Div>>, on_action: &Handler) -> Div {
    let kind = form.kind();
    let local_clone = kind == SourceKind::Clone && form.target() == CloneTarget::Local;
    let browse = local_clone.then(|| {
        secondary_button(
            SOURCE_BROWSE_ID,
            copy::CLONE_BROWSE,
            action_click(on_action, SourceDialogAction::Browse),
        )
    });
    let forge = local_clone.then(|| {
        secondary_button(
            SOURCE_FORGE_ID,
            copy::SOURCE_CLONE_FROM_FORGE,
            action_click(on_action, SourceDialogAction::BrowseForge),
        )
    });
    layout::wrap(layout::NORMAL)
        .child(secondary_button(
            SOURCE_SUBMIT_ID,
            kind.submit_label(),
            action_click(on_action, SourceDialogAction::Submit),
        ))
        .children(browse)
        .children(forge)
        .children(extra)
        .child(cancel(on_action))
}

fn target_tabs(form: &SourceForm, on_action: &Handler, focus: &FocusRing, cx: &App) -> Div {
    segmented_control(
        CloneTarget::ALL
            .into_iter()
            .map(|target| {
                focus_segment(
                    (focus, cx),
                    source_target_id(target.slug()),
                    target.label(),
                    form.target() == target,
                    press(action_click(on_action, SourceDialogAction::SelectTarget(target))),
                )
            })
            .collect(),
    )
}

fn connect_body(on_action: &Handler) -> Vec<AnyElement> {
    vec![
        empty_state(copy::CLONE_REMOTE_NO_SESSION, None, SOURCE_NO_SESSION_SELECTOR)
            .into_any_element(),
        layout::row(layout::NORMAL)
            .child(secondary_button(
                SOURCE_CONNECT_ID,
                copy::COMMON_CONNECT,
                action_click(on_action, SourceDialogAction::ConnectRemote),
            ))
            .child(cancel(on_action))
            .into_any_element(),
    ]
}

fn session_picker(
    form: &SourceForm,
    on_action: &Handler,
    focus: &FocusRing,
    cx: &App,
) -> Option<AnyElement> {
    (form.target() == CloneTarget::Remote && form.remote_endpoints().len() > 1).then(|| {
        segmented_control(
            form.remote_endpoints()
                .iter()
                .enumerate()
                .map(|(index, endpoint)| {
                    focus_segment(
                        (focus, cx),
                        source_session_id(index),
                        endpoint.clone(),
                        form.remote_endpoint() == Some(endpoint.as_str()),
                        press(action_click(on_action, SourceDialogAction::SelectSession(index))),
                    )
                })
                .collect(),
        )
        .into_any_element()
    })
}

fn history_choice(form: &SourceForm, on_action: &Handler) -> Div {
    choice_segments(
        [CloneDepthMode::Full, CloneDepthMode::Shallow],
        form.depth(),
        source_depth_id,
        |depth| match depth {
            CloneDepthMode::Full => copy::CLONE_HISTORY_FULL,
            CloneDepthMode::Shallow => copy::CLONE_HISTORY_SHALLOW,
        },
        SourceDialogAction::SelectDepth,
        on_action,
    )
}

fn fields_body(
    form: &SourceForm,
    on_action: &Handler,
    focus: &FocusRing,
    cx: &App,
) -> Vec<AnyElement> {
    if form.awaiting_connection() {
        return connect_body(on_action);
    }
    let back =
        (form.step() == RemoteStep::Manual && form.kind() == SourceKind::Remote).then(|| {
            secondary_button(
                SOURCE_BACK_ID,
                copy::REMOTE_BACK_TO_HOSTS,
                action_click(on_action, SourceDialogAction::BackToHosts),
            )
        });
    let browsing = form.kind() == SourceKind::Remote;
    session_picker(form, on_action, focus, cx)
        .into_iter()
        .chain(form.fields().iter().flat_map(|field| match field {
            SourceField::Path if browsing => path_browser(form, on_action),
            SourceField::Url => vec![
                layout::column(layout::COMPACT)
                    .child(source_field(form, *field, on_action))
                    .child(steady_hint(form.url_hint()))
                    .into_any_element(),
            ],
            SourceField::Destination => vec![
                layout::column(layout::COMPACT)
                    .child(source_field(form, *field, on_action))
                    .child(clone_folder_note(form.creates_folder()))
                    .into_any_element(),
            ],
            SourceField::Name => vec![
                source_field(form, *field, on_action).into_any_element(),
                history_choice(form, on_action).into_any_element(),
            ],
            field => vec![source_field(form, *field, on_action).into_any_element()],
        }))
        .chain([submit_row(form, back, on_action).into_any_element()])
        .collect()
}

pub fn source_dialog(form: &SourceForm, on_action: &Handler, focus: &FocusRing, cx: &App) -> Div {
    let palette = theme::palette();
    let tabs = (form.kind() == SourceKind::Clone).then(|| target_tabs(form, on_action, focus, cx));
    let body = match (form.kind(), form.step()) {
        (SourceKind::Remote, RemoteStep::Hosts) => hosts_body(form, on_action),
        (SourceKind::Remote, RemoteStep::Details) => details_body(form, on_action),
        _ => fields_body(form, on_action, focus, cx),
    };
    dialog_panel(palette.border)
        .debug_selector(|| SOURCE_DIALOG_SELECTOR.to_owned())
        .w(px(theme::SOURCE_DIALOG_WIDTH_PX))
        .child(section_title(form.kind().title()))
        .children(tabs)
        .children(body)
}
