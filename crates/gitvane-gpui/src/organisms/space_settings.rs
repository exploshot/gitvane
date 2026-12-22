use crate::molecules::content_layout as layout;
use gitvane_core::space_service::RepositoryLink;
use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString};
use shared_types::SpaceRole;
use shared_types::gitvane_account::GitVaneConnectionState;
use team_docs::DeviceId;
use workspace_runtime::space_admin::Removal;

use crate::atoms::{
    ActionHandler, BadgeTone, action_click, badge, mono_text, muted_text, press_if, section_title,
    text_action,
};
use crate::copy;
use crate::element_ids::{
    SPACE_ACCOUNTS_ID, SPACE_ALLOW_GIT_ID, SPACE_CREATE_ID, SPACE_JOIN_ID, SPACE_LINK_ID,
    SPACE_RELOAD_ID, SPACE_UNLINK_ID, space_add_device_id, space_delete_id, space_device_id,
    space_open_recovery_id, space_recovery_id, space_remove_device_id, space_remove_member_id,
};
use crate::model::{
    ManagedPage, SpaceAction, SpaceMember, SpaceRow, SpaceState, SpaceStep, SpacesModel,
};
use crate::molecules::{muted_row, settings_group, settings_groups, settings_row_frame};
use crate::theme;

type Handler = ActionHandler<SpaceAction>;

fn action(
    id: impl Into<SharedString>,
    label: &'static str,
    enabled: bool,
    on_action: &Handler,
    action: SpaceAction,
) -> AnyElement {
    text_action(id.into(), label, press_if(enabled, action_click(on_action, action)))
        .into_any_element()
}

fn row(
    selector: &str,
    title: Div,
    line: Div,
    controls: impl IntoIterator<Item = AnyElement>,
) -> AnyElement {
    settings_row_frame(
        selector.to_owned(),
        [title, line].map(IntoElement::into_any_element),
        controls,
    )
    .into_any_element()
}

fn state_tone(state: SpaceState) -> BadgeTone {
    match state {
        SpaceState::Waiting => BadgeTone::Neutral,
        SpaceState::Synced => BadgeTone::Success,
        SpaceState::Busy => BadgeTone::Warning,
        SpaceState::Failed => BadgeTone::Danger,
    }
}

fn device_row(
    space: &SpaceRow,
    entry: &SpaceMember,
    first_of_member: bool,
    own: Option<DeviceId>,
    on_action: &Handler,
) -> AnyElement {
    let this_device = own == Some(entry.device);
    let yours = space.member_of(own) == Some(entry.member.as_str());
    let hex = entry.device.to_hex();
    let removable =
        own.is_some() && space.admin && !this_device && entry.role != SpaceRole::Recovery;
    let remove = |id: SharedString, label: &'static str, removal: Removal| {
        let step = SpaceStep::Remove {
            space: space.space,
            removal,
            label: entry.label.clone(),
            own: yours,
        };
        action(id, label, true, on_action, SpaceAction::Open(step))
    };
    let device = removable.then(|| {
        let id = space_remove_device_id(&hex);
        remove(id, copy::SPACE_REMOVE_DEVICE, Removal::Device(entry.device))
    });
    let member = (removable && !yours && first_of_member).then(|| {
        let id = space_remove_member_id(&hex);
        remove(id, copy::SPACE_REMOVE_MEMBER, Removal::MemberOf(entry.device))
    });
    let ownership = match (this_device, yours) {
        (true, _) => Some(copy::SPACE_BADGE_THIS_DEVICE),
        (false, true) => Some(copy::SPACE_BADGE_YOURS),
        (false, false) => None,
    };
    let title = layout::inline(layout::NORMAL)
        .child(section_title(entry.label.clone()))
        .child(badge(copy::space_role_label(entry.role), BadgeTone::Neutral))
        .children(ownership.map(|line| badge(line, BadgeTone::Accent)));
    let line = mono_text(copy::space_fingerprint(entry.device), theme::palette().text_muted);
    row(&space_device_id(&hex), title, line, device.into_iter().chain(member))
}

fn space_group(model: &SpacesModel, space: &SpaceRow, on_action: &Handler) -> AnyElement {
    let id = space.space.to_hex();
    let state = model.state(space);
    let own = model.device();
    let ready = own.is_some();
    let admin = ready && space.admin;
    let mut members: Vec<&SpaceMember> = space.devices.iter().collect();
    members.sort_by(|left, right| left.member.cmp(&right.member));
    let rows = members.iter().enumerate().map(|(index, entry)| {
        let first = index == 0 || members[index - 1].member != entry.member;
        device_row(space, entry, first, own, on_action)
    });
    let actions = layout::inline(layout::LOOSE)
        .py_3()
        .child(action(
            space_add_device_id(&id),
            copy::SPACE_ADD_DEVICE,
            admin,
            on_action,
            SpaceAction::Open(SpaceStep::AddDevice { space: space.space }),
        ))
        .child(action(
            space_recovery_id(&id),
            copy::SPACE_NEW_RECOVERY,
            admin,
            on_action,
            SpaceAction::NewRecoveryCode(space.space),
        ))
        .child(action(
            space_delete_id(&id),
            copy::space_delete_label(space.owner),
            ready,
            on_action,
            SpaceAction::Open(SpaceStep::Delete { space: space.space, owner: space.owner }),
        ));
    let summary = copy::space_summary(
        space.devices.iter().filter(|entry| entry.role != SpaceRole::Recovery).count(),
        space.linked_repositories,
        space.has_recovery_code(),
    );
    settings_group(
        copy::space_name(space.space),
        Some(summary.into()),
        Some(badge(copy::space_state_label(state), state_tone(state)).into_any_element()),
        rows.chain([actions.into_any_element()]),
    )
    .into_any_element()
}

fn device_group(
    account: GitVaneConnectionState,
    own: Option<DeviceId>,
    on_action: &Handler,
) -> AnyElement {
    let accounts = action(
        SPACE_ACCOUNTS_ID,
        copy::SPACE_OPEN_ACCOUNTS,
        true,
        on_action,
        SpaceAction::OpenSettings(ManagedPage::GitAccounts),
    );
    let account_row = row(
        copy::SPACE_ACCOUNT_TITLE,
        section_title(copy::SPACE_ACCOUNT_TITLE),
        muted_text(copy::gitvane_state_line(account)),
        [accounts],
    );
    let fingerprint = own.map(|own| {
        row(
            copy::SPACE_FINGERPRINT_TITLE,
            section_title(copy::SPACE_FINGERPRINT_TITLE),
            mono_text(copy::space_fingerprint(own), theme::palette().text),
            [],
        )
    });
    settings_group(
        copy::SPACE_GROUP_DEVICE,
        None,
        None,
        [account_row].into_iter().chain(fingerprint),
    )
    .into_any_element()
}

pub fn space_page(model: &SpacesModel, on_action: &Handler) -> Div {
    let Some(overview) = &model.overview else {
        let reload = (!model.loading).then(|| {
            action(SPACE_RELOAD_ID, copy::SPACE_RETRY, true, on_action, SpaceAction::Reload)
        });
        return muted_row(copy::JOB_SPACE_LOADING).children(reload);
    };
    let ready = overview.device.is_some();
    let open = |id: &'static str, label: &'static str, step: SpaceStep| {
        action(id, label, ready, on_action, SpaceAction::Open(step))
    };
    let controls = layout::inline(layout::LOOSE)
        .child(open(SPACE_CREATE_ID, copy::SPACE_CREATE, SpaceStep::Create))
        .child(open(SPACE_JOIN_ID, copy::SPACE_JOIN, SpaceStep::JoinName));
    let empty = overview.spaces.is_empty().then(|| muted_row(copy::SPACE_NONE).into_any_element());
    let heading =
        settings_group(copy::SPACE_GROUP_SPACES, None, Some(controls.into_any_element()), empty);
    let elsewhere = (!overview.elsewhere.is_empty()).then(|| {
        let rows = overview.elsewhere.iter().map(|space| {
            let id = space_open_recovery_id(&space.to_hex());
            row(
                &id,
                section_title(copy::space_name(*space)),
                muted_text(copy::SPACE_ELSEWHERE_LINE),
                [action(
                    id.clone(),
                    copy::SPACE_USE_RECOVERY,
                    ready,
                    on_action,
                    SpaceAction::Open(SpaceStep::RecoverCode { space: *space }),
                )],
            )
        });
        settings_group(copy::SPACE_GROUP_ELSEWHERE, None, None, rows).into_any_element()
    });
    settings_groups(
        [device_group(overview.account, overview.device, on_action), heading.into_any_element()]
            .into_iter()
            .chain(overview.spaces.iter().map(|space| space_group(model, space, on_action)))
            .chain(elsewhere),
    )
}

pub fn space_link_group(model: &SpacesModel, path: &str, on_action: &Handler) -> Option<Div> {
    let link = model.link(path)?;
    let spaces: Vec<_> = model.spaces().iter().map(|space| space.space).collect();
    let linkable = !spaces.is_empty();
    let start = action(
        SPACE_LINK_ID,
        copy::SPACE_LINK,
        linkable,
        on_action,
        SpaceAction::Open(SpaceStep::Link {
            path: path.to_owned(),
            spaces,
            moves_from: None,
            clones: Vec::new(),
        }),
    );
    let step = |id: &'static str, label: &'static str, step: SpaceStep| {
        action(id, label, true, on_action, SpaceAction::Open(step))
    };
    let path = path.to_owned();
    let (title, line, controls): (SharedString, _, _) = match link {
        RepositoryLink::Linked(space) => (
            copy::space_name(space).into(),
            copy::SPACE_LINKED_LINE,
            vec![step(SPACE_UNLINK_ID, copy::SPACE_UNLINK, SpaceStep::Unlink { path })],
        ),
        RepositoryLink::Unlinked => (
            copy::SPACE_LINK_GROUP.into(),
            copy::SPACE_UNLINKED,
            vec![
                start,
                step(SPACE_ALLOW_GIT_ID, copy::SPACE_ALLOW_GIT, SpaceStep::AllowGit { path }),
            ],
        ),
        RepositoryLink::NotLinked if linkable => {
            (copy::SPACE_LINK_GROUP.into(), copy::SPACE_NOT_LINKED, vec![start])
        }
        RepositoryLink::NotLinked => {
            (copy::SPACE_LINK_GROUP.into(), copy::SPACE_LINK_NEEDS_SPACE, vec![start])
        }
    };
    let row = row(copy::SPACE_LINK_GROUP, section_title(title), muted_text(line), controls);
    Some(settings_group(copy::SPACE_LINK_GROUP, None, None, [row]))
}
