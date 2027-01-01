use gpui::prelude::*;
use gpui::{AnyElement, Div, Entity, MouseButton, ScrollHandle, SharedString, Stateful, div, px};
use gpui_component::input::InputState;
use shared_types::flow::FlowSummary;

use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, IconName, ScrollRegion, SurfaceVariant, TooltipExt,
    action_click, action_press_if, badge, button, caps_title, icon, info_hint, input_field,
    meta_text, muted_text, section_title, surface,
};
use crate::copy;
use crate::element_ids::{
    FLOW_ARCHIVE_ID, FLOW_ARCHIVED_ID, FLOW_COPY_OWN_ID, FLOW_DISCARD_ID, FLOW_DUPLICATE_ID,
    FLOW_EDIT_ID, FLOW_EMPTY_SELECTOR, FLOW_IMPORT_ID, FLOW_LIST_ID, FLOW_NEW_ID, FLOW_OWN_NEW_ID,
    FLOW_PAGE_BACK_ID, FLOW_RESTORE_ID, FLOW_RUN_ID, FLOW_SAVE_DRAFT_ID, FLOW_SAVE_VERSION_ID,
    FLOW_SEARCH_ID, FLOW_TAB_DESIGNER_ID, FLOW_TAB_RUNS_ID, FLOW_TAB_SIMULATE_ID, FLOW_VALIDATE_ID,
    FLOW_VERSION_HINT_ID, FLOW_VIEW_TEXT_ID, FLOW_WORKSPACE_EMPTY_SELECTOR, flow_row_selector,
};
use crate::model::{
    AgentRunAction, AgentsMode, FlowAction, FlowField, FlowLibraryModel, FlowTab, FlowWindow,
    is_included_flow,
};
use crate::molecules::content_layout as layout;
use crate::molecules::{RailRowView, empty_state, flow_rail_row, selectable_tab};
use crate::organisms::FlowDesigner;
use crate::organisms::flow_runs::flow_runs;
use crate::organisms::flow_simulation_panel::flow_simulation;
use crate::organisms::flow_steps::flow_steps;
use crate::theme;

pub struct FlowPage<'a> {
    pub model: &'a FlowLibraryModel,
    pub now_seconds: i64,
    pub designer: FlowDesigner<'a>,
    pub search: &'a Entity<InputState>,
    pub runs_scroll: &'a ScrollHandle,
    pub repository: Option<SharedString>,
    pub on_action: &'a ActionHandler<FlowAction>,
    pub on_page: &'a ActionHandler<AgentRunAction>,
}

fn action(
    kind: ButtonKind,
    id: &'static str,
    label: &'static str,
    enabled: bool,
    action: FlowAction,
    on_action: &ActionHandler<FlowAction>,
) -> Stateful<Div> {
    button(kind, id, label, action_press_if(enabled, on_action, action))
}

fn header(page: &FlowPage<'_>) -> Div {
    let back = button(
        ButtonKind::Ghost,
        FLOW_PAGE_BACK_ID,
        copy::COMMON_RUNS,
        action_press_if(true, page.on_page, AgentRunAction::SetMode(AgentsMode::Runs)),
    );
    let idle = !page.model.pending;
    layout::inline(layout::NORMAL)
        .flex_none()
        .px(px(theme::SPACE_14_PX))
        .py(px(theme::SPACE_8_PX))
        .child(back)
        .child(section_title(copy::COMMON_FLOWS))
        .children(page.repository.clone().map(meta_text))
        .child(div().flex_1())
        .child(action(
            ButtonKind::Ghost,
            FLOW_IMPORT_ID,
            copy::COMMON_IMPORT.as_str(),
            idle,
            FlowAction::ShowWindow(FlowWindow::Import),
            page.on_action,
        ))
        .child(action(
            ButtonKind::Secondary,
            FLOW_NEW_ID,
            copy::FLOWS_NEW.as_str(),
            idle,
            FlowAction::ShowWindow(FlowWindow::NewFlow),
            page.on_action,
        ))
}

fn row(
    model: &FlowLibraryModel,
    summary: &FlowSummary,
    on_action: &ActionHandler<FlowAction>,
) -> AnyElement {
    let selected = model.selected_id() == Some(summary.id.as_str());
    let meta = copy::flow_row_meta(
        model.step_count(&summary.id),
        summary.latest_version,
        selected && model.unsaved(),
    );
    flow_rail_row(
        RailRowView {
            selector: flow_row_selector(&summary.id).into(),
            label: SharedString::from(copy::flow_name(&summary.id, &summary.name)),
            meta: None,
            detail: Some(meta.into()),
            selected,
        },
        icon(IconName::ListTree, theme::palette().text_muted),
        action_click(on_action, FlowAction::Open(summary.id.clone())),
    )
    .into_any_element()
}

fn group(title: &'static str, rows: Vec<AnyElement>) -> Div {
    let head = layout::inline(layout::NORMAL)
        .justify_between()
        .px(px(theme::SPACE_12_PX))
        .py(px(theme::SPACE_4_PX))
        .child(caps_title(title))
        .child(meta_text(rows.len().to_string()));
    layout::column(layout::COMPACT).flex_none().child(head).children(rows)
}

fn own_empty(on_action: &ActionHandler<FlowAction>) -> Div {
    layout::column(layout::NORMAL)
        .px(px(theme::SPACE_12_PX))
        .child(muted_text(copy::FLOWS_OWN_EMPTY))
        .child(action(
            ButtonKind::Secondary,
            FLOW_OWN_NEW_ID,
            copy::FLOWS_NEW.as_str(),
            true,
            FlowAction::ShowWindow(FlowWindow::NewFlow),
            on_action,
        ))
}

fn groups(model: &FlowLibraryModel, on_action: &ActionHandler<FlowAction>) -> Vec<Div> {
    let visible = model.visible();
    let rows = |included: bool| -> Vec<AnyElement> {
        visible
            .iter()
            .filter(|summary| is_included_flow(&summary.id) == included)
            .map(|summary| row(model, summary, on_action))
            .collect()
    };
    if model.archived_view() {
        let all = visible.iter().map(|summary| row(model, summary, on_action)).collect();
        return vec![group(copy::FLOW_STATE_ARCHIVED.as_str(), all)];
    }
    let own = rows(false);
    let empty = own.is_empty() && model.loaded() && model.query().is_empty();
    let mut own = group(copy::FLOWS_OWN.as_str(), own);
    own = own.children(empty.then(|| own_empty(on_action)));
    vec![own, group(copy::FLOWS_INCLUDED.as_str(), rows(true))]
}

fn list(page: &FlowPage<'_>) -> Div {
    let model = page.model;
    let focus = page.on_action.clone();
    let footer = if model.archived_view() {
        Some((copy::FLOWS_BACK.to_owned(), false))
    } else {
        let count = model.archived_count();
        (count > 0).then(|| (copy::flow_archived(count), true))
    };
    let empty = (model.loaded() && model.visible().is_empty() && !model.query().is_empty())
        .then(|| empty_state(copy::FLOWS_EMPTY_LIBRARY, None, FLOW_EMPTY_SELECTOR).px_3());
    surface(SurfaceVariant::Island)
        .flex_none()
        .h_full()
        .w(px(model.panes.rail().rendered_width()))
        .child(
            div().flex_none().p(px(theme::SPACE_8_PX)).child(
                input_field(page.search)
                    .id(FLOW_SEARCH_ID)
                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                        focus(FlowAction::Focus(FlowField::Search), cx)
                    }),
            ),
        )
        .child(
            div().flex_1().min_h_0().child(
                layout::column(layout::NORMAL)
                    .children(groups(model, page.on_action))
                    .children(empty)
                    .scroll_y(FLOW_LIST_ID),
            ),
        )
        .children(footer.map(|(label, show)| {
            div().flex_none().p(px(theme::SPACE_8_PX)).child(button(
                ButtonKind::Ghost,
                FLOW_ARCHIVED_ID,
                label,
                action_press_if(true, page.on_action, FlowAction::ShowArchived(show)),
            ))
        }))
}

fn state_line(model: &FlowLibraryModel, summary: &FlowSummary) -> Div {
    let version = summary.latest_version;
    let included = is_included_flow(&summary.id);
    let (label, tone, why) = if summary.archived {
        (
            copy::FLOW_STATE_ARCHIVED.to_owned(),
            BadgeTone::Neutral,
            copy::FLOW_WHY_ARCHIVED.to_owned(),
        )
    } else if let Some(reason) = model.invalid_reason().filter(|_| model.editing()) {
        (copy::FLOW_NOT_VALID.to_owned(), BadgeTone::Danger, reason)
    } else if model.unsaved() {
        let why = if version == 0 {
            copy::FLOW_WHY_NO_VERSION.to_owned()
        } else {
            copy::flow_version_stays(version)
        };
        (copy::COMMON_UNSAVED_CHANGES.to_owned(), BadgeTone::Warning, why)
    } else {
        let why = if included { copy::FLOW_WHY_INCLUDED } else { copy::COMMON_SAVED };
        (copy::flow_version_label(version), BadgeTone::Success, why.to_owned())
    };
    let shape = model.working().map(|definition| {
        let releases = definition.nodes.iter().any(|node| node.settings.release.is_some());
        meta_text(if releases {
            copy::flow_release_shape(definition.nodes.len())
        } else {
            copy::flow_shape(definition.nodes.len(), &definition.limits)
        })
    });
    layout::wrap(layout::NORMAL)
        .items_center()
        .child(badge(label, tone))
        .child(muted_text(why))
        .child(info_hint(
            FLOW_VERSION_HINT_ID,
            copy::FLOW_VERSION_HINT_TITLE,
            copy::FLOW_VERSION_HINT,
        ))
        .children(shape)
}

fn actions(
    model: &FlowLibraryModel,
    summary: &FlowSummary,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    let idle = !model.pending;
    let id = summary.id.clone();
    let button = |kind, key, label, enabled, taken| {
        action(kind, key, label, enabled && idle, taken, on_action)
    };
    let row = layout::wrap(layout::NORMAL).items_center();
    let guarded = |kind, key, label, blocker: Option<&'static str>, taken| {
        let control = button(kind, key, label, blocker.is_none(), taken);
        match blocker {
            Some(reason) => control.hint(reason),
            None => control,
        }
    };
    let unsaved_draft = model.dirty().then_some(copy::FLOW_NEEDS_SAVED_DRAFT);
    let duplicate = |kind, key, label| {
        guarded(
            kind,
            key,
            label,
            unsaved_draft.map(|text| text.as_str()),
            FlowAction::Duplicate(id.clone()),
        )
    };
    if summary.archived {
        let restore = FlowAction::SetArchived { id: id.clone(), archived: false };
        return row
            .child(button(
                ButtonKind::Primary,
                FLOW_RESTORE_ID,
                copy::COMMON_RESTORE.as_str(),
                true,
                restore,
            ))
            .child(duplicate(
                ButtonKind::Secondary,
                FLOW_DUPLICATE_ID,
                copy::FLOW_DUPLICATE.as_str(),
            ));
    }
    let changed = model.unsaved() || model.yaml_unapplied();
    let row = row.when(changed, |row| {
        row.child(button(
            ButtonKind::Primary,
            FLOW_SAVE_VERSION_ID,
            copy::FLOW_SAVE_VERSION.as_str(),
            model.can_save_version(),
            FlowAction::SaveVersion,
        ))
        .child(button(
            ButtonKind::Secondary,
            FLOW_SAVE_DRAFT_ID,
            copy::FLOW_SAVE_DRAFT.as_str(),
            model.can_save_draft(),
            FlowAction::SaveDraft,
        ))
        .child(button(
            ButtonKind::Secondary,
            FLOW_VALIDATE_ID,
            copy::FLOW_VALIDATE.as_str(),
            true,
            FlowAction::Validate,
        ))
        .child(button(
            ButtonKind::Ghost,
            FLOW_DISCARD_ID,
            copy::COMMON_DISCARD.as_str(),
            model.can_discard(),
            FlowAction::Discard,
        ))
    });
    let unversioned = summary.latest_version == 0;
    let run_blocker = unsaved_draft.or(unversioned.then_some(copy::FLOW_RUN_NEEDS_VERSION));
    let fresh = is_included_flow(&summary.id) && !model.has_own_flows();
    let run_kind = if fresh || changed { ButtonKind::Secondary } else { ButtonKind::Primary };
    let edit_kind = if model.editing() { ButtonKind::Pressed } else { ButtonKind::Secondary };
    let copy_kind = if changed { ButtonKind::Secondary } else { ButtonKind::Primary };
    let view = FlowAction::ViewVersionYaml(summary.latest_version);
    let archive = FlowAction::SetArchived { id: id.clone(), archived: true };
    row.children(
        fresh.then(|| duplicate(copy_kind, FLOW_COPY_OWN_ID, copy::FLOW_MAKE_OWN_COPY.as_str())),
    )
    .child(guarded(
        run_kind,
        FLOW_RUN_ID,
        copy::FLOW_RUN.as_str(),
        run_blocker.map(|text| text.as_str()),
        FlowAction::OpenRun,
    ))
    .children((!fresh).then(|| {
        button(edit_kind, FLOW_EDIT_ID, copy::COMMON_EDIT.as_str(), true, FlowAction::StartEditing)
    }))
    .children((!fresh).then(|| {
        duplicate(ButtonKind::Secondary, FLOW_DUPLICATE_ID, copy::FLOW_DUPLICATE.as_str())
    }))
    .child(guarded(
        ButtonKind::Ghost,
        FLOW_VIEW_TEXT_ID,
        copy::FLOW_VERSION_YAML.as_str(),
        unversioned.then_some(copy::FLOW_VERSIONS_EMPTY.as_str()),
        view,
    ))
    .child(guarded(
        ButtonKind::Ghost,
        FLOW_ARCHIVE_ID,
        copy::FLOW_ARCHIVE.as_str(),
        unsaved_draft.map(|text| text.as_str()),
        archive,
    ))
}

fn tabs(active: FlowTab, on_action: &ActionHandler<FlowAction>) -> Div {
    let entries = [
        (FLOW_TAB_DESIGNER_ID, copy::FLOW_TAB_DESIGNER, FlowTab::Designer),
        (FLOW_TAB_RUNS_ID, copy::COMMON_RUNS, FlowTab::Runs),
        (FLOW_TAB_SIMULATE_ID, copy::FLOW_TAB_SIMULATE, FlowTab::Simulate),
    ];
    layout::inline(layout::COMPACT).flex_none().children(entries.into_iter().map(
        |(id, label, tab)| {
            let pick = action_click(on_action, FlowAction::SelectTab(tab));
            selectable_tab(id.into(), label, tab == active, pick)
        },
    ))
}

fn detail(page: &FlowPage<'_>) -> Div {
    let model = page.model;
    let workspace = surface(SurfaceVariant::Island)
        .flex_1()
        .min_w_0()
        .h_full()
        .gap_3()
        .p(px(theme::SPACE_16_PX));
    let Some(summary) = model.selected() else {
        return workspace.child(empty_state(
            copy::FLOWS_SELECT_PROMPT,
            None,
            FLOW_WORKSPACE_EMPTY_SELECTOR,
        ));
    };
    let tab = model.runs().tab();
    let in_run = tab == FlowTab::Runs && model.runs().opened().is_some();
    let head = layout::inline(layout::NORMAL)
        .flex_none()
        .justify_between()
        .child(
            div()
                .min_w_0()
                .truncate()
                .child(section_title(copy::flow_name(&summary.id, &summary.name))),
        )
        .child(tabs(tab, page.on_action));
    let designing = tab == FlowTab::Designer;
    let body = match tab {
        FlowTab::Designer => flow_steps(model, &page.designer, page.now_seconds, page.on_action),
        FlowTab::Runs => {
            flow_runs(model, &page.designer, page.now_seconds, page.runs_scroll, page.on_action)
        }
        FlowTab::Simulate => flow_simulation(model, &page.designer, page.on_action),
    };
    workspace
        .child(head)
        .children((!in_run).then(|| state_line(model, summary)))
        .children(designing.then(|| actions(model, summary, page.on_action)))
        .child(body)
}

pub fn flow_page(page: &FlowPage<'_>, handle: Stateful<Div>) -> Div {
    layout::column(px(0.0)).size_full().child(header(page)).child(
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .child(list(page))
            .child(crate::atoms::split_gutter(Some(handle)))
            .child(detail(page)),
    )
}
