use crate::molecules::content_layout as layout;
use gitvane_core::space_service::{CodeSharing, RepositoryLink};
use gpui::prelude::*;
use gpui::{AnyElement, Div};
use shared_types::gitvane_account::GitVaneConnectionState;
use shared_types::{SpaceDevice, SpaceRole};
use team_docs::DeviceId;
use workspace_runtime::space_admin::Removal;

use crate::atoms::{
    ActionHandler, BadgeTone, TooltipExt, action_click, badge, info_hint, mono_text, muted_text,
    press, press_if, text_action, toggle,
};
use crate::copy;
use crate::element_ids::info_hint_id;
use crate::element_ids::space_control_id;
use crate::element_ids::{CODE_SHARING_ROW_ID, CODE_SHARING_SWITCH_ID};
use crate::messages::escape_control;
use crate::model::{
    LinkBlock, ManagedPage, SpaceAction, SpaceRow, SpaceState, SpaceStep, SpacesModel,
};
use crate::molecules::{
    RowHeading, described_group, explained_group, muted_row, settings_group, settings_groups,
    settings_row_frame,
};
use crate::theme;

type Handler = ActionHandler<SpaceAction>;

fn control(
    label: &'static str,
    target: &str,
    enabled: bool,
    on_action: &Handler,
    action: SpaceAction,
) -> AnyElement {
    let press = press_if(enabled, action_click(on_action, action));
    text_action(space_control_id(label, target), label, press).into_any_element()
}

fn row(
    selector: &str,
    heading: RowHeading,
    state: Option<AnyElement>,
    controls: impl IntoIterator<Item = AnyElement>,
) -> AnyElement {
    settings_row_frame(selector.to_owned(), heading, state, controls).into_any_element()
}

fn device_row(
    space: &SpaceRow,
    (device, entry): &(DeviceId, SpaceDevice),
    first_of_member: bool,
    own: Option<DeviceId>,
    on_action: &Handler,
) -> AnyElement {
    let this_device = own == Some(*device);
    let yours = space.member_of(own) == Some(entry.member_id.as_str());
    let removable =
        own.is_some() && space.admin && !this_device && entry.role != SpaceRole::Recovery;
    let removals = [
        (removable, copy::SPACE_REMOVE_DEVICE, Removal::Device(*device)),
        (
            removable && !yours && first_of_member,
            copy::SPACE_REMOVE_MEMBER,
            Removal::MemberOf(*device),
        ),
    ];
    let controls =
        removals.into_iter().filter(|(offered, ..)| *offered).map(|(_, label, removal)| {
            let step = SpaceStep::Remove {
                space: space.space,
                removal,
                label: copy::space_device(&entry.label, *device),
                own: yours,
            };
            control(label.as_str(), &entry.device_id, true, on_action, SpaceAction::Open(step))
        });
    let ownership = match (this_device, yours) {
        (true, _) => Some(copy::SPACE_GROUP_DEVICE),
        (false, true) => Some(copy::SPACE_BADGE_YOURS),
        (false, false) => None,
    };
    let role = badge(copy::space_role_label(entry.role), BadgeTone::Neutral);
    let owner = ownership.map(|line| badge(line, BadgeTone::Accent));
    let heading = RowHeading {
        badges: std::iter::once(role).chain(owner).map(IntoElement::into_any_element).collect(),
        ..RowHeading::new(entry.label.clone(), &copy::ABOUT_ROW_SPACE_DEVICE)
    };
    let account = space
        .accounts
        .get(&entry.device_id)
        .map(|account| escape_control(&copy::space_account_name(account)));
    let line = copy::space_device_line(*device, account);
    let line = mono_text(line, theme::palette().text_muted);
    row(&entry.device_id, heading, Some(line.into_any_element()), controls)
}

fn open_items(space: &SpaceRow, ready: bool, on_action: &Handler) -> Vec<AnyElement> {
    let conflicts = space.conflicts.iter().map(|conflict| {
        let scope = escape_control(&conflict.scope);
        let step = SpaceStep::TakeVersion {
            space: space.space,
            document: conflict.name.clone(),
            scope: scope.clone(),
        };
        let label = copy::SPACE_TAKE_VERSION;
        let take =
            control(label.as_str(), &conflict.name, ready, on_action, SpaceAction::Open(step));
        let heading = RowHeading::new(scope, &copy::ABOUT_ROW_SPACE_CONFLICT);
        let state = muted_text(copy::SPACE_CONFLICT_LINE).into_any_element();
        row(&conflict.name, heading, Some(state), [take])
    });
    let trusted = space.removed_trusted.iter().map(|(device, entry)| {
        let step = SpaceStep::DropTrust {
            space: space.space,
            device: *device,
            label: copy::space_device(&entry.label, *device),
        };
        let label = copy::SPACE_DROP_TRUST;
        let forget =
            control(label.as_str(), &entry.device_id, ready, on_action, SpaceAction::Open(step));
        let heading = RowHeading::new(entry.label.clone(), &copy::ABOUT_ROW_SPACE_TRUSTED);
        let state = muted_text(copy::SPACE_TRUSTED_LINE).into_any_element();
        row(&entry.device_id, heading, Some(state), [forget])
    });
    conflicts.chain(trusted).collect()
}

fn removed_rows(space: &SpaceRow) -> impl Iterator<Item = AnyElement> {
    let kept = |device: &DeviceId| space.removed_trusted.iter().all(|(known, _)| known != device);
    space.removed_members.iter().filter(move |(device, _)| kept(device)).map(|(device, entry)| {
        let removed = Some(copy::SPACE_REMOVED_MEMBER.to_owned());
        let line = copy::space_device_line(*device, removed);
        let line = mono_text(line, theme::palette().text_muted);
        let heading = RowHeading {
            name: Some(muted_text(entry.label.clone()).into_any_element()),
            ..RowHeading::new(entry.label.clone(), &copy::ABOUT_ROW_SPACE_REMOVED)
        };
        row(&entry.device_id, heading, Some(line.into_any_element()), [])
    })
}

fn code_sharing_row(space: &SpaceRow, ready: bool, on_action: &Handler) -> AnyElement {
    let (state, on) = match space.code_index {
        CodeSharing::Off => (copy::COMMON_OFF, false),
        CodeSharing::On => (copy::COMMON_ON, true),
        CodeSharing::Unavailable => (copy::SPACE_CODE_INDEX_UNAVAILABLE, true),
    };
    let action = SpaceAction::ShareCodeIndex(space.space, !on);
    let id = format!("{CODE_SHARING_SWITCH_ID}-{}", space.space.to_hex());
    let press = press_if(ready, action_click(on_action, action));
    row(
        CODE_SHARING_ROW_ID,
        RowHeading::new(copy::SPACE_CODE_INDEX_LABEL, &copy::ABOUT_ROW_SPACE_CODE_INDEX),
        Some(muted_text(state).into_any_element()),
        [toggle(gpui::SharedString::from(id), on, press).into_any_element()],
    )
}

fn space_group(model: &SpacesModel, space: &SpaceRow, on_action: &Handler) -> AnyElement {
    let (state, tone) = match model.states.get(&space.space) {
        None | Some(SpaceState::Waiting) => (SpaceState::Waiting, BadgeTone::Neutral),
        Some(SpaceState::Synced) => (SpaceState::Synced, BadgeTone::Success),
        Some(SpaceState::Busy) => (SpaceState::Busy, BadgeTone::Warning),
        Some(SpaceState::Failed) => (SpaceState::Failed, BadgeTone::Danger),
    };
    let (id, own) = (space.space.to_hex(), model.device());
    let mut entries: Vec<_> = space.devices.iter().collect();
    entries.sort_by(|(_, left), (_, right)| left.member_id.cmp(&right.member_id));
    let rows = entries.iter().enumerate().map(|(index, entry)| {
        let first = index == 0 || entries[index - 1].1.member_id != entry.1.member_id;
        device_row(space, entry, first, own, on_action)
    });
    let admin = own.is_some() && space.admin;
    let add =
        SpaceAction::Open(SpaceStep::AddDevice { space: space.space, seats: space.seats(own) });
    let actions = layout::inline(layout::LOOSE).py_3().children([
        control(copy::SPACE_ADD_DEVICE.as_str(), &id, admin, on_action, add),
        control(
            copy::SPACE_NEW_RECOVERY.as_str(),
            &id,
            admin,
            on_action,
            SpaceAction::NewRecoveryCode(space.space),
        ),
        control(
            copy::SPACE_DELETE_OR_LEAVE.as_str(),
            &id,
            own.is_some(),
            on_action,
            SpaceAction::Delete(space.space),
        ),
    ]);
    let codes = space.devices.iter().filter(|(_, entry)| entry.role == SpaceRole::Recovery).count();
    let devices = space.devices.len() - codes;
    let summary = copy::space_summary(devices, space.linked_repositories, codes > 0);
    let state_line = match codes {
        0 => copy::SPACE_NO_RECOVERY.to_owned(),
        _ => copy::space_devices(devices),
    };
    let name = copy::space_name(space.space);
    let hint = info_hint(info_hint_id(&name), name.clone(), &copy::ABOUT_GROUP_SPACE)
        .noted(Some(summary.into()));
    explained_group(
        name,
        Some(hint.into_any_element()),
        Some(
            layout::inline(layout::LOOSE)
                .child(muted_text(state_line))
                .child(badge(copy::space_state_label(state), tone))
                .into_any_element(),
        ),
        std::iter::once(code_sharing_row(space, own.is_some(), on_action))
            .chain(rows)
            .chain(open_items(space, own.is_some(), on_action))
            .chain(removed_rows(space))
            .chain([actions.into_any_element()]),
    )
    .into_any_element()
}

fn device_group(
    account: GitVaneConnectionState,
    own: Option<DeviceId>,
    on_action: &Handler,
) -> AnyElement {
    let open = SpaceAction::OpenSettings(ManagedPage::GitAccounts);
    let control = match account {
        GitVaneConnectionState::Unconfigured => None,
        GitVaneConnectionState::Disconnected
        | GitVaneConnectionState::Denied
        | GitVaneConnectionState::Expired
        | GitVaneConnectionState::Cancelled => Some(control(
            copy::ACCOUNT_GITVANE_CONNECT.as_str(),
            copy::COMMON_GITVANE_ACCOUNT.as_str(),
            true,
            on_action,
            open,
        )),
        GitVaneConnectionState::Pending
        | GitVaneConnectionState::Connected
        | GitVaneConnectionState::Revoked => Some(control(
            copy::SPACE_OPEN_ACCOUNTS.as_str(),
            copy::COMMON_GITVANE_ACCOUNT.as_str(),
            true,
            on_action,
            open,
        )),
    };
    let account_row = row(
        copy::COMMON_GITVANE_ACCOUNT.as_str(),
        RowHeading::new(copy::COMMON_GITVANE_ACCOUNT, &copy::ABOUT_ROW_SPACE_ACCOUNT),
        Some(muted_text(copy::gitvane_state_line(account)).into_any_element()),
        control,
    );
    let fingerprint = own.map(|own| {
        row(
            copy::SPACE_FINGERPRINT_TITLE.as_str(),
            RowHeading::new(copy::SPACE_FINGERPRINT_TITLE, &copy::ABOUT_ROW_SPACE_FINGERPRINT),
            Some(mono_text(copy::space_fingerprint(own), theme::palette().text).into_any_element()),
            [],
        )
    });
    let rows = [account_row].into_iter().chain(fingerprint);
    settings_group(copy::SPACE_GROUP_DEVICE, None, rows).into_any_element()
}

pub fn space_page(model: &SpacesModel, on_action: &Handler) -> Div {
    let page = copy::SPACE_GROUP_SPACES;
    let Some(overview) = &model.overview else {
        let retry = !model.loading;
        return muted_row(copy::JOB_SPACE_LOADING.as_str()).child(control(
            copy::COMMON_TRY_AGAIN.as_str(),
            page.as_str(),
            retry,
            on_action,
            SpaceAction::Reload,
        ));
    };
    let ready = overview.device.is_some();
    let open = |label: &'static str, target: &str, step: SpaceStep| {
        control(label, target, ready, on_action, SpaceAction::Open(step))
    };
    let controls = layout::inline(layout::LOOSE)
        .child(open(copy::SPACE_CREATE.as_str(), page.as_str(), SpaceStep::Create))
        .child(open(copy::SPACE_JOIN.as_str(), page.as_str(), SpaceStep::JoinName))
        .child(space_link_offer(model, on_action));
    let empty = overview.spaces.is_empty().then(|| muted_row(copy::SPACE_NONE).into_any_element());
    let heading =
        described_group(page, &copy::ABOUT_GROUP_SPACES, Some(controls.into_any_element()), empty);
    let elsewhere = overview.elsewhere.as_ref().filter(|spaces| !spaces.is_empty()).map(|spaces| {
        let rows = spaces.iter().map(|space| {
            let (id, step) = (space.to_hex(), SpaceStep::RecoverCode { space: *space });
            row(
                &id,
                RowHeading::new(copy::space_name(*space), &copy::ABOUT_ROW_SPACE_ELSEWHERE),
                None,
                [open(copy::SPACE_USE_RECOVERY.as_str(), &id, step)],
            )
        });
        settings_group(copy::SPACE_GROUP_ELSEWHERE, None, rows).into_any_element()
    });
    settings_groups(
        [device_group(overview.account, overview.device, on_action), heading.into_any_element()]
            .into_iter()
            .chain(overview.spaces.iter().map(|space| space_group(model, space, on_action)))
            .chain(elsewhere),
    )
}

pub fn space_link_offer(model: &SpacesModel, on_action: &Handler) -> AnyElement {
    let label = copy::SPACE_LINK_OPEN;
    let id = space_control_id(&label, &label);
    let reason = match model.link_offer() {
        Ok(step) => {
            let press = press(action_click(on_action, SpaceAction::Open(step)));
            return text_action(id, label, press).into_any_element();
        }
        Err(LinkBlock::NoRepository) => copy::COMMON_NO_REPOSITORY_OPEN,
        Err(LinkBlock::NoSpace) => copy::SPACE_NONE,
        Err(LinkBlock::Reading) => copy::JOB_SPACE_LINK_LOADING,
        Err(LinkBlock::Linked) => copy::SPACE_LINK_LINKED,
    };
    text_action(id, label, None).hint(reason.as_str()).into_any_element()
}

pub fn space_link_group(model: &SpacesModel, path: &str, on_action: &Handler) -> Option<Div> {
    let spaces = model.space_ids();
    let linkable = !spaces.is_empty();
    let step = |label: &'static str, enabled: bool, step: SpaceStep| {
        control(label, path, enabled, on_action, SpaceAction::Open(step))
    };
    let unlink = |allow_git| SpaceStep::Unlink { path: path.to_owned(), allow_git };
    let link = step(copy::SPACE_LINK.as_str(), linkable, SpaceStep::link(path, spaces));
    let (title, about, controls) = match model.links.get(path)? {
        RepositoryLink::Linked { space, programmes } => {
            let unlink = step(copy::SPACE_UNLINK.as_str(), true, unlink(false));
            let (about, label) = match programmes {
                true => (&copy::ABOUT_SPACE_LINKED, copy::SPACE_WITHDRAW_PROGRAMMES),
                false => (&copy::ABOUT_SPACE_LINKED_REVIEWS, copy::SPACE_SHARE_PROGRAMMES),
            };
            let share = SpaceAction::ShareProgrammes {
                space: *space,
                path: path.to_owned(),
                shared: !programmes,
            };
            let share = control(label.as_str(), path, true, on_action, share);
            (copy::space_name(*space), about, vec![share, unlink])
        }
        RepositoryLink::Unlinked => (
            copy::COMMON_TEAM_SPACE.to_owned(),
            &copy::ABOUT_SPACE_UNLINKED,
            vec![link, step(copy::SPACE_ALLOW_GIT.as_str(), true, unlink(true))],
        ),
        RepositoryLink::NotLinked => (
            copy::COMMON_TEAM_SPACE.to_owned(),
            if linkable { &copy::ABOUT_SPACE_NOT_LINKED } else { &copy::ABOUT_SPACE_NEEDS_SPACE },
            vec![link],
        ),
    };
    let heading = RowHeading::new(title, about);
    let row = row(copy::COMMON_TEAM_SPACE.as_str(), heading, None, controls);
    Some(settings_group(copy::COMMON_TEAM_SPACE, None, [row]))
}
