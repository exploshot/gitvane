use std::path::PathBuf;
use std::rc::Rc;

use gitvane_core::app_install::InstallBlock;
use gitvane_core::app_update::{
    AvailableUpdate, NIX_FLAKE_INPUT_UPDATE, NIX_RUNNABLE_UPDATES, UpdateWay,
};
use gitvane_core::cli_link::CliLink;
use gpui::prelude::*;
use gpui::{AnyElement, App, Div, FocusHandle, SharedString, Stateful, div};
use shared_types::app_update::UpdateChannel;

use super::modal_overlay::{FormDialog, form_dialog};
use crate::atoms::{
    ActionHandler, ButtonKind, OpenMarkdownLink, action_press, action_press_if, button, mono_text,
    muted_text, offline_markdown, section_title, text_action, toggle,
};
use crate::copy;
use crate::element_ids::{
    CLI_LINK_ACTION_ID, CLI_LINK_ROW_SELECTOR, UPDATE_AUTOMATIC_ID, UPDATE_CHANNEL_ROW_SELECTOR,
    UPDATE_CHECK_ID, UPDATE_CHECK_ROW_SELECTOR, UPDATE_CLOSE_ID, UPDATE_COPY_PROFILE_ID,
    UPDATE_DIALOG_SELECTOR, UPDATE_NOTES_ID, UPDATE_PRIMARY_ID, UPDATE_SKIP_ID, update_channel_id,
};
use crate::molecules::{RowHeading, choice_segments, settings_group, settings_row_frame};
use crate::theme;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateAction {
    SetAutomatic(bool),
    SetChannel(UpdateChannel),
    CheckNow,
    Install,
    Open(String),
    CopyCommand(String),
    SetUpCli,
    RemoveCli(PathBuf),
    Skip,
    Close,
}

pub struct UpdateSettings {
    pub release: Option<ReleaseSettings>,
    pub cli_link: Option<CliLink>,
    pub linking: bool,
}

pub struct ReleaseSettings {
    pub automatic: bool,
    pub channel: UpdateChannel,
    pub waits_for_stable: bool,
    pub checking: bool,
    pub status: SharedString,
}

fn channel_label(channel: UpdateChannel) -> &'static str {
    match channel {
        UpdateChannel::Stable => copy::UPDATE_CHANNEL_STABLE,
        UpdateChannel::Beta => copy::UPDATE_CHANNEL_BETA,
    }
}

pub fn update_settings(state: UpdateSettings, on_action: &ActionHandler<UpdateAction>) -> Div {
    let title = match state.release {
        Some(_) => copy::UPDATE_SECTION,
        None => copy::CLI_LINK_SECTION,
    };
    let release = state.release.map(|release| release_rows(release, on_action));
    let cli = state.cli_link.map(|link| cli_link_row(link, state.linking, on_action));
    let rows = release.into_iter().flatten().chain(cli).map(|row| row.into_any_element());
    settings_group(title, None, rows)
}

fn release_rows(state: ReleaseSettings, on_action: &ActionHandler<UpdateAction>) -> [Div; 3] {
    let switch = toggle(
        UPDATE_AUTOMATIC_ID,
        state.automatic,
        action_press(on_action, UpdateAction::SetAutomatic(!state.automatic)),
    );
    let automatic = settings_row_frame(
        UPDATE_AUTOMATIC_ID.to_owned(),
        RowHeading::new(copy::UPDATE_AUTOMATIC_LABEL, &copy::ABOUT_UPDATE_AUTOMATIC),
        None,
        [switch.into_any_element()],
    );
    let channels = choice_segments(
        [UpdateChannel::Stable, UpdateChannel::Beta],
        state.channel,
        |index| update_channel_id(index).into(),
        channel_label,
        UpdateAction::SetChannel,
        on_action,
    );
    let waits =
        state.waits_for_stable.then(|| muted_text(copy::UPDATE_CHANNEL_WAITS).into_any_element());
    let channel = settings_row_frame(
        UPDATE_CHANNEL_ROW_SELECTOR.to_owned(),
        RowHeading::new(copy::UPDATE_CHANNEL_LABEL, &copy::ABOUT_UPDATE_CHANNEL),
        waits,
        [div().flex_none().child(channels).into_any_element()],
    );
    let check = button(
        ButtonKind::Secondary,
        UPDATE_CHECK_ID,
        copy::UPDATE_CHECK_NOW,
        action_press_if(!state.checking, on_action, UpdateAction::CheckNow),
    );
    let check_row = settings_row_frame(
        UPDATE_CHECK_ROW_SELECTOR.to_owned(),
        RowHeading::new(copy::UPDATE_CHECK_LABEL, &copy::ABOUT_UPDATE_CHECK),
        [muted_text(state.status).into_any_element()],
        [check.into_any_element()],
    );
    [automatic, channel, check_row]
}

fn cli_link_row(link: CliLink, busy: bool, on_action: &ActionHandler<UpdateAction>) -> Div {
    let (status, command, action) = match link {
        CliLink::NotSetUp { .. } => (
            copy::CLI_LINK_NOT_SET_UP.to_owned(),
            None,
            Some((copy::CLI_LINK_SET_UP, UpdateAction::SetUpCli)),
        ),
        CliLink::SetUp { at } => (
            copy::cli_link_at(&at.display().to_string()),
            None,
            Some((copy::CLI_LINK_REMOVE, UpdateAction::RemoveCli(at))),
        ),
        CliLink::Broken { at } => (
            copy::cli_link_broken(&at.display().to_string()),
            None,
            Some((copy::CLI_LINK_AGAIN, UpdateAction::SetUpCli)),
        ),
        CliLink::Foreign { at } => (copy::cli_link_foreign(&at.display().to_string()), None, None),
        CliLink::NeedsCommand { command } => (
            copy::CLI_LINK_NEEDS_COMMAND.to_owned(),
            Some(command.clone()),
            Some((copy::CLI_LINK_COPY, UpdateAction::CopyCommand(command))),
        ),
        CliLink::MoveToApplications => (copy::CLI_LINK_MOVE_APP.to_owned(), None, None),
        CliLink::NotBundled => (copy::CLI_LINK_NOT_BUNDLED.to_owned(), None, None),
    };
    let control = action.map(|(label, action)| {
        let press = action_press_if(!busy, on_action, action);
        button(ButtonKind::Secondary, CLI_LINK_ACTION_ID, label, press).into_any_element()
    });
    let details = [
        Some(muted_text(status).into_any_element()),
        command.map(|command| mono_text(command, theme::palette().text).into_any_element()),
    ];
    let heading = RowHeading::new(copy::CLI_LINK_LABEL, &copy::ABOUT_CLI_LINK);
    let selector = CLI_LINK_ROW_SELECTOR.to_owned();
    settings_row_frame(selector, heading, details.into_iter().flatten(), control)
}

fn primary_action(way: &UpdateWay, on_action: &ActionHandler<UpdateAction>) -> Stateful<Div> {
    let (label, action) = match way {
        UpdateWay::DiskImage(address) => {
            (copy::UPDATE_DOWNLOAD_DISK_IMAGE, UpdateAction::Open(address.clone()))
        }
        UpdateWay::DebianPackage(address) => {
            (copy::UPDATE_DOWNLOAD_PACKAGE, UpdateAction::Open(address.clone()))
        }
        UpdateWay::ReleasePage(address) => {
            (copy::UPDATE_OPEN_RELEASE, UpdateAction::Open(address.clone()))
        }
        UpdateWay::NixStore => {
            let [(_, run), _] = NIX_RUNNABLE_UPDATES;
            (copy::UPDATE_COPY_RUN, UpdateAction::CopyCommand(run.to_owned()))
        }
    };
    button(ButtonKind::Primary, UPDATE_PRIMARY_ID, label, action_press(on_action, action))
}

fn nix_commands(on_action: &ActionHandler<UpdateAction>) -> Div {
    let [_, (_, profile)] = NIX_RUNNABLE_UPDATES;
    let lines = NIX_RUNNABLE_UPDATES.into_iter().chain([NIX_FLAKE_INPUT_UPDATE]);
    div()
        .flex()
        .flex_col()
        .children(lines.flat_map(|(how, command)| {
            [muted_text(how), mono_text(command, theme::palette().text)]
        }))
        .child(text_action(
            UPDATE_COPY_PROFILE_ID,
            copy::UPDATE_COPY_PROFILE,
            action_press(on_action, UpdateAction::CopyCommand(profile.to_owned())),
        ))
}

fn blocked_reason(block: InstallBlock) -> &'static str {
    match block {
        InstallBlock::NotABundle => copy::UPDATE_BLOCKED_NOT_BUNDLE,
        InstallBlock::Translocated => copy::UPDATE_BLOCKED_TRANSLOCATED,
        InstallBlock::ReadOnlyVolume => copy::UPDATE_BLOCKED_READ_ONLY,
        InstallBlock::NotWritable => copy::UPDATE_BLOCKED_NOT_WRITABLE,
    }
}

pub fn update_dialog(
    update: &AvailableUpdate,
    install: Result<(), InstallBlock>,
    focus: &FocusHandle,
    on_action: &ActionHandler<UpdateAction>,
) -> AnyElement {
    let install = matches!(update.way, UpdateWay::DiskImage(_)).then_some(install);
    let how = match update.way {
        UpdateWay::DiskImage(_) => copy::UPDATE_HOW_DISK_IMAGE,
        UpdateWay::DebianPackage(_) => copy::UPDATE_HOW_PACKAGE,
        UpdateWay::ReleasePage(_) => copy::UPDATE_HOW_RELEASE,
        UpdateWay::NixStore => copy::UPDATE_HOW_NIX,
    };
    let commands = matches!(update.way, UpdateWay::NixStore).then(|| nix_commands(on_action));
    let body = div()
        .flex()
        .flex_col()
        .child(section_title(copy::update_available(&update.version)))
        .child(offline_markdown(UPDATE_NOTES_ID, update.notes.clone()))
        .child(muted_text(match install {
            Some(Ok(())) => copy::UPDATE_HOW_INSTALL,
            Some(Err(_)) | None => how,
        }))
        .children(install.map(|install| {
            muted_text(match install {
                Ok(()) => copy::UPDATE_UNSIGNED_NOTE,
                Err(block) => blocked_reason(block),
            })
        }))
        .children(commands)
        .child(text_action(
            UPDATE_SKIP_ID,
            copy::UPDATE_SKIP,
            action_press(on_action, UpdateAction::Skip),
        ));
    let dialog = FormDialog {
        selector: UPDATE_DIALOG_SELECTOR,
        title: copy::UPDATE_TITLE,
        body,
        cancel: button(
            ButtonKind::Secondary,
            UPDATE_CLOSE_ID,
            copy::UPDATE_CLOSE,
            action_press(on_action, UpdateAction::Close),
        ),
        submit: match install {
            Some(Ok(())) => button(
                ButtonKind::Primary,
                UPDATE_PRIMARY_ID,
                copy::UPDATE_INSTALL,
                action_press(on_action, UpdateAction::Install),
            ),
            Some(Err(_)) | None => primary_action(&update.way, on_action),
        },
    };
    let follow = Rc::clone(on_action);
    div()
        .absolute()
        .inset_0()
        .on_action(move |link: &OpenMarkdownLink, _, cx: &mut App| {
            follow(UpdateAction::Open(link.0.clone()), cx)
        })
        .child(form_dialog(dialog, focus, on_action, UpdateAction::Close))
        .into_any_element()
}
