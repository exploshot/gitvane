use crate::molecules::content_layout as layout;
use crate::organisms::modal_around;
use crate::symbols;
use gpui::prelude::*;
use gpui::{AnyElement, Div, ElementId, div, px};
use gpui_base::v_flex;
use shared_types::agent_tooling::{
    McpServerActivation, McpServerStatus, SavedToolApproval, ToolApprovalScope, ToolCallRecord,
    ToolDecision, ToolDecisionSource, ToolGrantPreviewDecision,
};

use super::consequence_confirmation;
use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, ScrollRegion, TooltipExt, action_click, badge, button,
    info_hint, meta_text, muted_text, press, press_if, secondary_button, skeleton_block, toggle,
};
use crate::copy;
use crate::element_ids::{
    AGENT_TOOLING_APPROVE_ID, AGENT_TOOLING_CALL_PREFIX, AGENT_TOOLING_CONFIRMATION,
    AGENT_TOOLING_PREVIEW_ID, AGENT_TOOLING_REFRESH_ID, AGENT_TOOLING_SAVED_LIST_ID,
    AGENT_TOOLING_TAKE_BACK_ALL_ID, AGENT_TOOLING_TAKE_BACK_REPOSITORY_ID, agent_tooling_scope_id,
    agent_tooling_server_id, agent_tooling_take_back_id, agent_tooling_tool_id, info_hint_id,
};
use crate::messages::escape_control;
use crate::model::{APPROVAL_SCOPES, AgentChannelsModel, ChannelAction};
use crate::molecules::{
    Segment, inspector_field_row, option_row, segmented_control, selectable_tab, titled_section,
};
use crate::theme::{self, ThemeStyle};

type Handler = ActionHandler<ChannelAction>;

fn scope_row(model: &AgentChannelsModel, on_action: &Handler) -> Div {
    let offered = |scope: &ToolApprovalScope| {
        *scope != ToolApprovalScope::PerRun || model.live() || model.scope() == Some(*scope)
    };
    let segments = APPROVAL_SCOPES
        .into_iter()
        .filter(offered)
        .map(|scope| Segment {
            id: agent_tooling_scope_id(&format!("{scope:?}")),
            label: copy::tooling_scope(scope).into(),
            active: model.scope() == Some(scope),
            focus: None,
            on_click: press_if(
                model.scope().is_some(),
                action_click(on_action, ChannelAction::SetScope(scope)),
            ),
        })
        .collect();
    option_row(copy::AGENT_TOOLING_SCOPE, segmented_control(segments))
}

fn tool_row(
    model: &AgentChannelsModel,
    row: &ToolGrantPreviewDecision,
    on_action: &Handler,
) -> Div {
    let decision = copy::tooling_decision(row.decision);
    let control = if row.decision == ToolDecision::Allowed {
        selectable_tab(
            agent_tooling_tool_id(&format!("{:?}", row.tool)),
            decision,
            model.selected_tools().contains(&row.tool),
            action_click(on_action, ChannelAction::ToggleTool(row.tool)),
        )
        .into_any_element()
    } else {
        badge(decision, BadgeTone::Neutral).into_any_element()
    };
    option_row(copy::tooling_tool(row.tool), control)
}

fn server_row(server: &McpServerStatus, on_action: &Handler) -> Div {
    let activation = server.activation.as_ref();
    let active = activation.is_some_and(McpServerActivation::active);
    let (state, tone) = match (&server.definition, activation) {
        (_, None) => (copy::AGENT_TOOLING_UNKNOWN, BadgeTone::Neutral),
        (None, Some(_)) => (copy::AGENT_TOOLING_ORPHANED, BadgeTone::Warning),
        (Some(_), Some(activation))
            if activation.definition_digest() != server.effective_digest =>
        {
            (copy::AGENT_TOOLING_STALE, BadgeTone::Warning)
        }
        (Some(_), Some(_)) if active => (copy::AGENT_TOOLING_ACTIVE, BadgeTone::Success),
        (Some(_), Some(_)) => (copy::AGENT_TOOLING_INACTIVE, BadgeTone::Neutral),
    };
    let digest = activation
        .filter(|_| active)
        .map_or(server.effective_digest.as_str(), McpServerActivation::definition_digest);
    let action = ChannelAction::SetActivation {
        server_id: server.server_id.clone(),
        digest: digest.to_owned(),
        active: !active,
    };
    let executable = server
        .definition
        .as_ref()
        .map(|definition| (copy::AGENT_TOOLING_EXECUTABLE, definition.executable.as_str()));
    let effective = server
        .definition
        .as_ref()
        .map(|_| (copy::AGENT_TOOLING_DEFINITION_DIGEST, server.effective_digest.as_str()));
    let recorded = activation
        .map(|activation| (copy::AGENT_TOOLING_RECORDED_DIGEST, activation.definition_digest()));
    let digests = effective.into_iter().chain(recorded).map(move |(label, value)| {
        let owner = ElementId::from(agent_tooling_server_id(&server.server_id));
        digest_line(owner, label.as_str(), value)
    });
    let executable = executable.map(|(label, value)| {
        let separator = symbols::AGENT_CHANNELS_LABEL_SEPARATOR;
        meta_text(format!("{label}{separator}{}", escape_control(value)))
    });
    let head = layout::inline(layout::NORMAL)
        .child(layout::flexible().truncate().child(escape_control(&server.server_id)))
        .child(badge(state, tone))
        .child(toggle(
            agent_tooling_server_id(&server.server_id),
            active,
            press_if(server.definition.is_some() || active, action_click(on_action, action)),
        ));
    v_flex().child(head).children(executable).children(digests)
}

fn digest_line(owner: ElementId, label: &'static str, value: &str) -> impl IntoElement + use<> {
    meta_text(label).id((owner, label)).hint(escape_control(value))
}

fn saved_row(saved: &SavedToolApproval, on_action: &Handler) -> Div {
    let sep = symbols::AGENT_CHANNELS_SEPARATOR;
    let repository = match &saved.repository_path {
        Some(path) => escape_control(path),
        None => escape_control(&saved.origin_repository_identity),
    };
    let scope = copy::tooling_scope(saved.approval.scope());
    let run = saved.approval.run_id().map(|run| meta_text(run.to_hex()).truncate());
    let headline =
        format!("{}{sep}{scope}{sep}{repository}", copy::tooling_tool(saved.approval.tool()));
    let saved_time = saved.saved_at_seconds.and_then(|seconds| {
        let exact = chrono::DateTime::from_timestamp(seconds, 0)?.to_rfc3339();
        let now = crate::model::times::epoch_seconds(std::time::SystemTime::now());
        Some(
            meta_text(crate::model::times::relative_short(seconds, now))
                .id((gpui::ElementId::from(agent_tooling_take_back_id(&saved.id)), "saved-time"))
                .hint(exact),
        )
    });
    let head = layout::inline(layout::NORMAL)
        .child(layout::flexible().truncate().child(headline))
        .children(saved_time)
        .child(secondary_button(
            agent_tooling_take_back_id(&saved.id),
            copy::AGENT_TOOLING_TAKE_BACK,
            action_click(on_action, ChannelAction::TakeBackOne(saved.id.clone())),
        ));
    v_flex().child(head).children(run)
}

fn saved_section(model: &AgentChannelsModel, on_action: &Handler) -> Div {
    let failed = model.saved.failed();
    let saved = model.saved.ready();
    let any = saved.is_some_and(|rows| !rows.is_empty());
    let buttons = [
        (
            AGENT_TOOLING_TAKE_BACK_REPOSITORY_ID,
            copy::AGENT_TOOLING_TAKE_BACK_REPOSITORY,
            any,
            ChannelAction::TakeBackRepository,
        ),
        (
            AGENT_TOOLING_TAKE_BACK_ALL_ID,
            copy::AGENT_TOOLING_TAKE_BACK_ALL,
            any || failed,
            ChannelAction::TakeBackAll,
        ),
    ]
    .into_iter()
    .filter(|(_, _, offered, _)| *offered)
    .map(|(id, label, _, action)| {
        secondary_button(id, label, action_click(on_action, action)).into_any_element()
    });
    let about = info_hint(
        info_hint_id(AGENT_TOOLING_SAVED_LIST_ID),
        copy::AGENT_TOOLING_SAVED,
        &copy::AGENT_TOOLING_SAVED_ABOUT,
    );
    let header = std::iter::once(about.into_any_element()).chain(buttons);
    let area = match saved {
        Some(rows) if any => {
            let rows = rows.iter().map(|row| saved_row(row, on_action));
            let list = v_flex().size_full().gap_2().scroll_y(AGENT_TOOLING_SAVED_LIST_ID);
            Some(div().flex_1().min_h_0().child(list.children(rows)))
        }
        None if !failed => Some(div().child(skeleton_block(&theme::PR_SKELETON_ROW_WIDTHS))),
        _ => None,
    };
    let empty = if failed {
        copy::AGENT_TOOLING_SAVED_FAILED_DETAIL
    } else {
        copy::AGENT_TOOLING_SAVED_EMPTY
    };
    titled_section(copy::AGENT_TOOLING_SAVED, header, area, empty)
        .flex_none()
        .when(any, |section| section.h(px(theme::AGENT_TOOLING_SAVED_HEIGHT_PX)))
}

fn call_row(call: &ToolCallRecord) -> Div {
    let (sep, unit) = (symbols::AGENT_CHANNELS_SEPARATOR, copy::AGENT_TOOLING_MS_UNIT);
    let (server, tool) = (escape_control(call.server()), escape_control(call.tool()));
    let decision = copy::tooling_decision(call.decision());
    let headline = format!("{}{sep}{server}{sep}{tool}{sep}{decision}", call.sequence());
    let result = if call.result_sha256().is_some() {
        copy::AGENT_TOOLING_RESULT_RECORDED
    } else {
        copy::AGENT_TOOLING_NO_RESULT
    };
    let detail =
        format!("{result}{}{}{unit}", symbols::AGENT_CHANNELS_DETAIL_SEPARATOR, call.elapsed_ms());
    let owner = ElementId::from((AGENT_TOOLING_CALL_PREFIX, call.sequence()));
    let arguments = digest_line(
        owner.clone(),
        copy::AGENT_TOOLING_ARGUMENT_DIGEST.as_str(),
        call.argument_sha256(),
    );
    let output = call
        .result_sha256()
        .map(|digest| digest_line(owner, copy::AGENT_TOOLING_RESULT_DIGEST.as_str(), digest));
    let unanswered = ToolDecision::Denied { source: ToolDecisionSource::Unanswered };
    let next =
        (call.decision() == unanswered).then(|| meta_text(copy::AGENT_TOOLING_UNANSWERED_NEXT));
    v_flex()
        .child(div().type_primary().truncate().child(headline))
        .child(meta_text(detail))
        .children(next)
        .child(arguments)
        .children(output)
}

fn grant_section(model: &AgentChannelsModel, on_action: &Handler) -> Div {
    let rows = model.preview().into_iter().flat_map(|preview| {
        [
            (
                copy::AGENT_TOOLING_ROLE,
                copy::tooling_role(preview.role_template().role()).to_owned(),
            ),
            (copy::AGENT_TOOLING_SERVER, escape_control(preview.server())),
            (copy::AGENT_TOOLING_FENCE, preview.fence().to_string()),
        ]
        .map(|(label, value)| inspector_field_row(label, value, None))
        .into_iter()
        .chain(std::iter::once(div().child(digest_line(
            ElementId::from(AGENT_TOOLING_PREVIEW_ID),
            copy::AGENT_TOOLING_DIGEST.as_str(),
            preview.configuration_digest(),
        ))))
        .chain(preview.policy_decisions().iter().map(move |row| tool_row(model, row, on_action)))
    });
    let about = info_hint(
        info_hint_id(AGENT_TOOLING_APPROVE_ID),
        copy::AGENT_TOOLING_GRANT,
        &copy::AGENT_TOOLING_GRANT_ABOUT,
    );
    let header = [about.into_any_element()];
    titled_section(copy::AGENT_TOOLING_GRANT, header, rows, copy::AGENT_TOOLING_NO_PREVIEW)
        .child(muted_text(model.grant_state()))
        .child(
            layout::row(layout::NORMAL)
                .child(button(
                    ButtonKind::Secondary,
                    AGENT_TOOLING_PREVIEW_ID,
                    copy::AGENT_TOOLING_PREVIEW,
                    press(action_click(on_action, ChannelAction::PreviewGrant)),
                ))
                .child(button(
                    ButtonKind::Primary,
                    AGENT_TOOLING_APPROVE_ID,
                    copy::AGENT_TOOLING_APPROVE,
                    press_if(
                        !model.selected_tools().is_empty(),
                        action_click(on_action, ChannelAction::ApproveGrant),
                    ),
                )),
        )
}

pub fn agent_tooling_panel(model: &AgentChannelsModel, on_action: &Handler) -> AnyElement {
    let panel = v_flex().gap_3();
    let tooling = model.tooling.ready();
    if tooling.is_none() && !model.tooling.failed() {
        return panel.child(skeleton_block(&theme::PR_SKELETON_ROW_WIDTHS)).into_any_element();
    }
    let live = model.live();
    let refresh = live.then(|| {
        secondary_button(
            AGENT_TOOLING_REFRESH_ID,
            copy::REFRESH.as_str(),
            action_click(on_action, ChannelAction::Refresh),
        )
        .into_any_element()
    });
    panel
        .child(scope_row(model, on_action))
        .children(live.then(|| grant_section(model, on_action)))
        .child(saved_section(model, on_action))
        .child(titled_section(
            copy::AGENT_TOOLING_SERVERS,
            [],
            tooling
                .into_iter()
                .flat_map(|snapshot| &snapshot.status.servers)
                .map(|server| server_row(server, on_action)),
            copy::AGENT_TOOLING_SERVERS_EMPTY,
        ))
        .child(titled_section(
            copy::AGENT_TOOLING_CALLS,
            refresh,
            tooling.into_iter().flat_map(|snapshot| &snapshot.calls).map(call_row),
            copy::AGENT_TOOLING_CALLS_EMPTY,
        ))
        .into_any_element()
}

pub fn agent_tooling_confirmation(
    model: &AgentChannelsModel,
    on_action: &Handler,
) -> Option<AnyElement> {
    let (text, consequence) = model.confirmation()?;
    Some(
        modal_around(consequence_confirmation(
            AGENT_TOOLING_CONFIRMATION,
            &text,
            &consequence,
            true,
            Box::new(action_click(on_action, ChannelAction::ConfirmPending)),
            Box::new(action_click(on_action, ChannelAction::DismissPending)),
        ))
        .show(),
    )
}
