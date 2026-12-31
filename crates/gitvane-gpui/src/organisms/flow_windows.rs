use crate::organisms::modal;
use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle, SharedString, Stateful, div, px};
use shared_types::flow::{FlowDefinition, FlowNode, FlowNodeType};
use shared_types::release_flow::{FlowReleaseSettings, PromotionMode};
use workspace_runtime::flows::{FLOW_AGENT_CHOICES, FlowAgent};

use crate::atoms::{
    ActionHandler, ButtonKind, InfoHint, ScrollRegion, action_press, action_press_if, button,
    edit_action, info_hint, mono_text, muted_text, text_input,
};
use crate::copy;
use crate::element_ids::{
    FLOW_ADD_HINT_ID, FLOW_CREATE_ID, FLOW_DIALOG_CANCEL_ID, FLOW_DIALOG_SELECTOR,
    FLOW_IMPORT_FILE_ID, FLOW_IMPORT_SUBMIT_ID, FLOW_IMPORT_TEXT_ID, FLOW_LABEL_ID, FLOW_NAME_ID,
    FLOW_PROVIDER_ID, FLOW_ROLE_ID, FLOW_RUN_BRANCH_ID, FLOW_RUN_BRIEF_ID, FLOW_RUN_CANCEL_ID,
    FLOW_RUN_DIALOG_SELECTOR, FLOW_RUN_ISOLATION_ID, FLOW_RUN_PLAN_ID, FLOW_RUN_REPOSITORY_ID,
    FLOW_RUN_START_ID, FLOW_RUN_TITLE_ID, FLOW_STEPPER_ATTEMPTS_KEY, FLOW_STEPPER_CONCURRENCY_KEY,
    FLOW_STEPPER_PARALLEL_KEY, FLOW_STEPPER_STEPS_KEY, FLOW_WINDOW_APPLY_ID, FLOW_WINDOW_BODY_ID,
    FLOW_WINDOW_CLOSE_ID, FLOW_YAML_APPLY_ID, FLOW_YAML_ID, flow_action_id,
};
use crate::messages::escape_control;
use crate::model::{
    FlowAction, FlowField, FlowLibraryModel, FlowStepper, FlowWindow, ReleaseField, RunField,
    agent_name, flow_step_name, run_step_rows, stepper_state,
};
use crate::molecules::content_layout as layout;
use crate::molecules::{
    SelectState, branch_select, flow_stepper_row, inspector_field_row, labeled_input, select_row,
};
use crate::organisms::modal_bar;
use crate::theme;

const AGENT_STEPS: [(::texts::Text, &[FlowNodeType]); 3] = [
    (
        copy::FLOW_GROUP_AGENTS,
        &[FlowNodeType::AgentsPlan, FlowNodeType::AgentsRun, FlowNodeType::AgentsReview],
    ),
    (copy::FLOW_GROUP_WRONG, &[FlowNodeType::ControlRetry, FlowNodeType::ControlAttention]),
    (
        copy::FLOW_GROUP_FINISH,
        &[
            FlowNodeType::DeliveryHarvest,
            FlowNodeType::DeliveryIntegrate,
            FlowNodeType::DeliveryCleanup,
        ],
    ),
];
const RELEASE_STEPS: [(::texts::Text, &[FlowNodeType]); 1] = [(
    copy::RELEASE_FLOW_TITLE,
    &[
        FlowNodeType::ReleaseFetch,
        FlowNodeType::ReleasePromote,
        FlowNodeType::ReleaseTag,
        FlowNodeType::ReleasePush,
        FlowNodeType::ReleaseCommand,
    ],
)];

const TRIGGER_STEPS: [(::texts::Text, &[FlowNodeType]); 1] =
    [(copy::FLOW_GROUP_START, &[FlowNodeType::PackageReceived])];
const RELEASE_FINISH_STEPS: [(::texts::Text, &[FlowNodeType]); 1] =
    [(copy::FLOW_GROUP_FINISH, &[FlowNodeType::DeliveryCleanup])];

struct Sheet {
    title: SharedString,
    info: Option<InfoHint>,
    size: (f32, f32),
    selector: &'static str,
    body: Div,
    footer: Div,
    close: FlowAction,
}

fn sheet(title: impl Into<SharedString>, body: Div, footer: Div) -> Sheet {
    Sheet {
        title: title.into(),
        info: None,
        size: (theme::AGENT_WINDOW_WIDTH_PX, theme::AGENT_WINDOW_HEIGHT_PX),
        selector: FLOW_DIALOG_SELECTOR,
        body,
        footer,
        close: FlowAction::CloseWindow,
    }
}

fn shell(window: Sheet, focus: &FocusHandle, on_action: &ActionHandler<FlowAction>) -> AnyElement {
    let body = div()
        .flex_1()
        .min_h_0()
        .child(window.body.p(px(theme::SPACE_16_PX)).scroll_y_fit(FLOW_WINDOW_BODY_ID));
    modal(window.selector, focus)
        .size(window.size.0, window.size.1)
        .title(window.title)
        .header_extra(window.info)
        .close(on_action, [FLOW_WINDOW_CLOSE_ID, copy::FLOW_STEP_CLOSE.as_str()], window.close)
        .body(body)
        .footer(window.footer)
        .show()
}

fn footer(
    cancel: &'static str,
    action: Option<Stateful<Div>>,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    modal_bar()
        .child(div().flex_1())
        .child(button(
            ButtonKind::Secondary,
            FLOW_DIALOG_CANCEL_ID,
            cancel,
            action_press(on_action, FlowAction::CloseWindow),
        ))
        .children(action)
}

fn primary(
    id: &'static str,
    label: &'static str,
    enabled: bool,
    taken: FlowAction,
    on_action: &ActionHandler<FlowAction>,
) -> Stateful<Div> {
    button(ButtonKind::Primary, id, label, action_press_if(enabled, on_action, taken))
}

fn field(
    model: &FlowLibraryModel,
    field: FlowField,
    id: &'static str,
    label: &'static str,
    placeholder: &'static str,
    height_px: Option<f32>,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    let input = text_input(
        id,
        model.text(field),
        placeholder,
        edit_action(on_action, move |text| FlowAction::Edit(field, text)),
    )
    .on_focus_action(on_action, FlowAction::Focus(field));
    let input = match height_px {
        Some(height_px) => input.multiline(height_px),
        None => input,
    };
    labeled_input(label, input)
}

fn steps(
    definition: &FlowDefinition,
    node: Option<&FlowNode>,
    entries: &[(FlowStepper, &'static str, &'static str)],
    on_action: &ActionHandler<FlowAction>,
) -> Vec<Div> {
    entries
        .iter()
        .copied()
        .filter_map(|(stepper, label, key)| {
            let state = stepper_state(stepper, definition, node)?;
            Some(flow_stepper_row(label, key, stepper, state, on_action))
        })
        .collect()
}

fn add_step(model: &FlowLibraryModel, on_action: &ActionHandler<FlowAction>) -> Option<Sheet> {
    let nodes = &model.working()?.nodes;
    let releases = nodes.iter().any(|node| node.settings.release.is_some());
    let neutral = [FlowNodeType::PackageReceived, FlowNodeType::DeliveryCleanup];
    let agents = !releases && nodes.iter().any(|node| !neutral.contains(&node.kind));
    let untriggered = nodes.iter().all(|node| node.kind != FlowNodeType::PackageReceived);
    let groups = untriggered
        .then_some(TRIGGER_STEPS)
        .into_iter()
        .flatten()
        .chain((!releases).then_some(AGENT_STEPS).into_iter().flatten())
        .chain((!agents).then_some(RELEASE_STEPS).into_iter().flatten())
        .chain(releases.then_some(RELEASE_FINISH_STEPS).into_iter().flatten());
    let body = layout::column(layout::LOOSE).children(groups.map(|(title, kinds)| {
        let choices = kinds.iter().map(|&kind| {
            let label = flow_step_name(kind);
            button(
                ButtonKind::Secondary,
                flow_action_id(label.as_str(), copy::FLOW_PALETTE_TITLE.as_str()),
                label,
                action_press(on_action, FlowAction::AddNode(kind)),
            )
        });
        layout::column(layout::COMPACT)
            .child(muted_text(title))
            .child(layout::wrap(layout::NORMAL).children(choices))
    }));
    let mut window =
        sheet(copy::FLOW_PALETTE_TITLE, body, footer(copy::CANCEL.as_str(), None, on_action));
    window.info = Some(info_hint(FLOW_ADD_HINT_ID, copy::FLOW_PALETTE_TITLE, copy::FLOW_ADD_HINT));
    Some(window)
}

fn release_field(field: ReleaseField) -> (&'static str, &'static str) {
    match field {
        ReleaseField::Remote => ("flow-release-remote", copy::FLOW_RELEASE_REMOTE.as_str()),
        ReleaseField::From => ("flow-release-from", copy::FLOW_RELEASE_FROM.as_str()),
        ReleaseField::To => ("flow-release-to", copy::FLOW_RELEASE_TO.as_str()),
        ReleaseField::Branch => ("flow-release-branch", copy::FLOW_RELEASE_BRANCH.as_str()),
        ReleaseField::Command => ("flow-release-command", copy::FLOW_RELEASE_COMMAND.as_str()),
        ReleaseField::Message => ("flow-release-message", copy::FLOW_RELEASE_MESSAGE.as_str()),
        ReleaseField::Timeout => ("flow-release-timeout", copy::FLOW_RELEASE_TIMEOUT.as_str()),
    }
}

fn release_fields(
    model: &FlowLibraryModel,
    release: &FlowReleaseSettings,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    let fields =
        ReleaseField::ALL.into_iter().filter(|item| item.value(release).is_some()).map(|item| {
            let (id, label) = release_field(item);
            field(model, FlowField::Release(item), id, label, label, None, on_action)
        });
    let mode = match release {
        FlowReleaseSettings::Promote { mode, .. } => Some(match mode {
            PromotionMode::FastForwardOnly => copy::FLOW_RELEASE_FAST_FORWARD_ONLY,
            PromotionMode::MergeCommit => copy::FLOW_RELEASE_MERGE_COMMIT,
        }),
        _ => None,
    };
    layout::column(layout::NORMAL).children(fields).children(mode.map(|label| {
        button(
            ButtonKind::Secondary,
            "flow-release-mode",
            label,
            action_press(on_action, FlowAction::TogglePromotionMode),
        )
    }))
}

fn settings(model: &FlowLibraryModel, on_action: &ActionHandler<FlowAction>) -> Option<Sheet> {
    let definition = model.working()?;
    let step = model.step()?;
    let node = definition.nodes.iter().find(|node| node.id == step)?;
    let runs_agents = node.kind == FlowNodeType::AgentsRun;
    let provider = match node.settings.provider.as_deref() {
        Some(provider) => agent_name(provider, &model.accounts),
        None => copy::FLOW_INSPECTOR_PROVIDER_NONE.as_str(),
    };
    let agent = runs_agents.then(|| {
        let agents = FLOW_AGENT_CHOICES.iter().map(|agent| {
            (copy::flow_agent_label(agent).to_owned(), FlowAction::PickAgent((*agent).to_owned()))
        });
        let accounts = model.accounts.iter().map(|account| {
            let value = FlowAgent::account_value(&account.id);
            (account.name.clone(), FlowAction::PickAgent(value))
        });
        select_row(
            FLOW_PROVIDER_ID,
            copy::FLOW_INSPECTOR_PROVIDER.as_str(),
            provider.to_owned(),
            SelectState { open: model.agent_menu, enabled: true },
            FlowAction::SetAgentMenu,
            agents.chain(accounts).collect(),
            on_action,
        )
    });
    let role = runs_agents.then(|| {
        field(
            model,
            FlowField::NodeRole,
            FLOW_ROLE_ID,
            copy::FLOW_INSPECTOR_ROLE.as_str(),
            copy::FLOW_INSPECTOR_ROLE_PLACEHOLDER.as_str(),
            None,
            on_action,
        )
    });
    let entries = [
        (
            FlowStepper::Concurrency,
            copy::FLOW_DETAIL_CONCURRENCY.as_str(),
            FLOW_STEPPER_CONCURRENCY_KEY,
        ),
        (FlowStepper::Attempts, copy::FLOW_DETAIL_ATTEMPTS.as_str(), FLOW_STEPPER_ATTEMPTS_KEY),
    ];
    let body = layout::column(layout::NORMAL)
        .child(field(
            model,
            FlowField::NodeLabel,
            FLOW_LABEL_ID,
            copy::FLOW_INSPECTOR_LABEL.as_str(),
            copy::FLOW_INSPECTOR_LABEL_PLACEHOLDER.as_str(),
            None,
            on_action,
        ))
        .children(agent)
        .children(role)
        .children(steps(definition, Some(node), &entries, on_action))
        .children(
            node.settings.release.as_ref().map(|release| release_fields(model, release, on_action)),
        );
    let apply = primary(
        FLOW_WINDOW_APPLY_ID,
        copy::FLOW_APPLY.as_str(),
        true,
        FlowAction::ApplyWindow,
        on_action,
    );
    Some(sheet(
        copy::FLOW_STEP_SETTINGS.as_str(),
        body,
        footer(copy::CANCEL.as_str(), Some(apply), on_action),
    ))
}

fn limits(model: &FlowLibraryModel, on_action: &ActionHandler<FlowAction>) -> Option<Sheet> {
    let entries = [
        (
            FlowStepper::MaxParallel,
            copy::FLOW_DETAIL_MAX_PARALLEL.as_str(),
            FLOW_STEPPER_PARALLEL_KEY,
        ),
        (FlowStepper::MaxSteps, copy::FLOW_DETAIL_MAX_STEPS.as_str(), FLOW_STEPPER_STEPS_KEY),
    ];
    let body =
        layout::column(layout::NORMAL).children(steps(model.working()?, None, &entries, on_action));
    let apply = primary(
        FLOW_WINDOW_APPLY_ID,
        copy::FLOW_APPLY.as_str(),
        true,
        FlowAction::ApplyWindow,
        on_action,
    );
    Some(sheet(
        copy::FLOW_INSPECTOR_LIMITS_TITLE.as_str(),
        body,
        footer(copy::CANCEL.as_str(), Some(apply), on_action),
    ))
}

fn connect(
    model: &FlowLibraryModel,
    outcome: &str,
    on_action: &ActionHandler<FlowAction>,
) -> Option<Sheet> {
    let step = model.step()?;
    let targets = model
        .working()?
        .nodes
        .iter()
        .filter(|node| node.id != step && node.kind != FlowNodeType::PackageReceived);
    let body = layout::column(layout::COMPACT).children(targets.map(|node| {
        button(
            ButtonKind::Secondary,
            flow_action_id(&node.id, copy::FLOW_CONNECT.as_str()),
            copy::step_name(&node.id, &node.label),
            action_press(on_action, FlowAction::ConnectTo(node.id.clone())),
        )
    }));
    Some(sheet(
        copy::flow_connect_title(outcome),
        body,
        footer(copy::CANCEL.as_str(), None, on_action),
    ))
}

fn new_flow(model: &FlowLibraryModel, on_action: &ActionHandler<FlowAction>) -> Sheet {
    let name = text_input(
        FLOW_NAME_ID,
        model.text(FlowField::NewName),
        copy::FLOW_NAME_PLACEHOLDER,
        edit_action(on_action, |text| FlowAction::Edit(FlowField::NewName, text)),
    )
    .on_focus_action(on_action, FlowAction::Focus(FlowField::NewName))
    .on_enter_action(on_action, FlowAction::Create)
    .autofocus(true);
    let body =
        layout::column(layout::NORMAL).child(labeled_input(copy::FLOW_NAME_PLACEHOLDER, name));
    let create = primary(
        FLOW_CREATE_ID,
        copy::FLOW_CREATE.as_str(),
        model.can_create(),
        FlowAction::Create,
        on_action,
    );
    sheet(copy::FLOWS_NEW, body, footer(copy::CANCEL.as_str(), Some(create), on_action))
}

fn import(model: &FlowLibraryModel, on_action: &ActionHandler<FlowAction>) -> Sheet {
    let input = field(
        model,
        FlowField::ImportText,
        FLOW_IMPORT_TEXT_ID,
        copy::FLOWS_IMPORT_TEXT_LABEL.as_str(),
        copy::FLOWS_IMPORT_TEXT_PLACEHOLDER.as_str(),
        Some(theme::FLOW_IMPORT_TEXT_MIN_HEIGHT_PX),
        on_action,
    );
    let file = button(
        ButtonKind::Secondary,
        FLOW_IMPORT_FILE_ID,
        copy::FLOWS_IMPORT_FILE,
        action_press_if(!model.pending, on_action, FlowAction::PickImportFile),
    );
    let submit = primary(
        FLOW_IMPORT_SUBMIT_ID,
        copy::FLOWS_IMPORT.as_str(),
        model.can_import(),
        FlowAction::SubmitImport,
        on_action,
    );
    let body = layout::column(layout::NORMAL).child(input).child(layout::row(px(0.0)).child(file));
    sheet(copy::FLOW_IMPORT_TITLE, body, footer(copy::CANCEL.as_str(), Some(submit), on_action))
}

fn text_view(
    model: &FlowLibraryModel,
    number: u32,
    on_action: &ActionHandler<FlowAction>,
) -> Sheet {
    let color = theme::palette().text;
    let lines = model.text(FlowField::Yaml).lines().map(|line| mono_text(line.to_owned(), color));
    let body = layout::column(px(0.0)).children(lines);
    let mut window = sheet(
        copy::flow_text_title(number),
        body,
        footer(copy::FLOW_STEP_CLOSE.as_str(), None, on_action),
    );
    window.size = (theme::AGENT_WIDE_WINDOW_WIDTH_PX, theme::AGENT_WIDE_WINDOW_HEIGHT_PX);
    window
}

fn text_edit(model: &FlowLibraryModel, on_action: &ActionHandler<FlowAction>) -> Sheet {
    let input = field(
        model,
        FlowField::Yaml,
        FLOW_YAML_ID,
        copy::FLOWS_IMPORT_TEXT_LABEL.as_str(),
        copy::FLOWS_IMPORT_TEXT_PLACEHOLDER.as_str(),
        Some(theme::FLOW_YAML_HEIGHT_PX),
        on_action,
    );
    let apply = primary(
        FLOW_YAML_APPLY_ID,
        copy::FLOW_APPLY.as_str(),
        true,
        FlowAction::ApplyYaml,
        on_action,
    );
    let mut window = sheet(
        copy::FLOW_YAML_SHOW,
        layout::column(layout::NORMAL).child(input),
        footer(copy::CANCEL.as_str(), Some(apply), on_action),
    );
    window.size = (theme::AGENT_WIDE_WINDOW_WIDTH_PX, theme::AGENT_WIDE_WINDOW_HEIGHT_PX);
    window
}

fn details(model: &FlowLibraryModel, on_action: &ActionHandler<FlowAction>) -> Option<Sheet> {
    let execution = model.runs().opened()?;
    let package = &execution.package;
    let fact = |label, value: String| inspector_field_row(label, value, None);
    let started_from = match model.runs().started_from(&execution.id) {
        Some(starter) => starter,
        None => copy::FLOW_THIS_COMPUTER.to_owned(),
    };
    let plan =
        execution.plan.iter().enumerate().map(|(index, task)| {
            muted_text(copy::flow_plan_line(index + 1, &escape_control(task)))
        });
    let rows = run_step_rows(execution).into_iter().map(|row| {
        layout::inline(layout::NORMAL)
            .child(div().flex_1().min_w_0().truncate().child(row.step))
            .child(div().flex_1().min_w_0().truncate().child(muted_text(row.state)))
            .child(muted_text(row.attempts.to_string()))
            .child(div().flex_1().min_w_0().truncate().child(muted_text(row.result)))
    });
    let body = layout::column(layout::NORMAL)
        .child(fact(copy::FLOW_RUN_TITLE_LABEL, escape_control(&package.title)))
        .child(fact(copy::FLOW_RUN_BRIEF_LABEL, escape_control(&package.brief)))
        .child(fact(copy::FLOW_RUN_BRANCH_LABEL, escape_control(&package.target_branch)))
        .child(fact(copy::FLOW_RUN_DETAIL_VERSION, execution.version.to_string()))
        .child(fact(copy::FLOW_STARTED_FROM, started_from))
        .child(muted_text(copy::FLOW_PLAN_TITLE))
        .children(plan)
        .child(muted_text(copy::FLOW_ALL_EVENTS))
        .children(rows);
    Some(sheet(
        copy::FLOW_DETAILS_TITLE,
        body,
        footer(copy::FLOW_STEP_CLOSE.as_str(), None, on_action),
    ))
}

fn run_branch(model: &FlowLibraryModel, on_action: &ActionHandler<FlowAction>) -> Div {
    let run = model.run();
    let chosen = run.text(RunField::TargetBranch);
    branch_select(
        (FLOW_RUN_BRANCH_ID, Some(copy::FLOW_RUN_BRANCH_LABEL.into())),
        (Some(chosen), None),
        run.branches(),
        SelectState { open: run.branch_menu, enabled: true },
        (FlowAction::SetRunBranchMenu, FlowAction::PickRunBranch),
        on_action,
    )
}

fn run_field(
    item: RunField,
    model: &FlowLibraryModel,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    let (id, label, placeholder, height_px) = match item {
        RunField::Title => (
            FLOW_RUN_TITLE_ID,
            copy::FLOW_RUN_TITLE_LABEL.as_str(),
            copy::FLOW_RUN_TITLE_PLACEHOLDER.as_str(),
            None,
        ),
        RunField::Brief => (
            FLOW_RUN_BRIEF_ID,
            copy::FLOW_RUN_BRIEF_LABEL.as_str(),
            copy::FLOW_RUN_BRIEF_PLACEHOLDER.as_str(),
            Some(theme::FLOW_RUN_BRIEF_MIN_HEIGHT_PX),
        ),
        RunField::TargetBranch => return run_branch(model, on_action),
        RunField::Plan => (
            FLOW_RUN_PLAN_ID,
            copy::FLOW_RUN_PLAN_LABEL.as_str(),
            copy::FLOW_RUN_PLAN_PLACEHOLDER.as_str(),
            Some(theme::FLOW_RUN_PLAN_MIN_HEIGHT_PX),
        ),
    };
    field(model, FlowField::Run(item), id, label, placeholder, height_px, on_action)
}

pub(super) fn repository_choices(
    model: &FlowLibraryModel,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    let run = model.run();
    let chosen =
        model.repositories().iter().find(|choice| run.repository() == Some(choice.path.as_path()));
    let value = match chosen {
        Some(choice) => escape_control(&choice.label),
        None => copy::FLOW_RUN_NEEDS_REPOSITORY.to_owned(),
    };
    let choices = model.repositories().iter().enumerate().map(|(index, choice)| {
        (escape_control(&choice.label), FlowAction::SelectRepository(index))
    });
    select_row(
        FLOW_RUN_REPOSITORY_ID,
        copy::FLOW_RUN_REPOSITORY_LABEL,
        value,
        SelectState { open: run.repository_menu, enabled: !model.repositories().is_empty() },
        FlowAction::SetRunRepositoryMenu,
        choices.collect(),
        on_action,
    )
}

fn run_dialog(model: &FlowLibraryModel, on_action: &ActionHandler<FlowAction>) -> Sheet {
    let body = layout::column(layout::NORMAL)
        .child(repository_choices(model, on_action))
        .children(
            [RunField::Title, RunField::Brief, RunField::TargetBranch]
                .map(|item| run_field(item, model, on_action)),
        )
        .child(run_field(RunField::Plan, model, on_action))
        .children(model.spending_notice().map(muted_text))
        .children(model.start_blocker().map(muted_text))
        .children(model.needs_guest().then(|| {
            layout::row(px(0.0)).child(button(
                ButtonKind::Secondary,
                FLOW_RUN_ISOLATION_ID,
                copy::FLOW_ISOLATION_PREPARE_GUEST,
                action_press(on_action, FlowAction::PrepareGuest),
            ))
        }));
    let footer = modal_bar()
        .child(div().flex_1())
        .child(button(
            ButtonKind::Secondary,
            FLOW_RUN_CANCEL_ID,
            copy::CANCEL.as_str(),
            action_press(on_action, FlowAction::CloseRun),
        ))
        .child(primary(
            FLOW_RUN_START_ID,
            copy::FLOW_RUN_START.as_str(),
            model.can_start(),
            FlowAction::StartRun,
            on_action,
        ));
    let name = model.selected().map(|summary| copy::flow_name(&summary.id, &summary.name));
    let mut window = sheet(copy::flow_run_title(name.as_deref()), body, footer);
    window.size = (theme::AGENT_WINDOW_WIDTH_PX, theme::AGENT_WIDE_WINDOW_HEIGHT_PX);
    window.selector = FLOW_RUN_DIALOG_SELECTOR;
    window.close = FlowAction::HideRun;
    window
}

pub fn flow_window(
    model: &FlowLibraryModel,
    focus: &FocusHandle,
    on_action: &ActionHandler<FlowAction>,
) -> Option<AnyElement> {
    let window = if model.run().is_open() {
        Some(run_dialog(model, on_action))
    } else {
        match model.window()? {
            FlowWindow::AddStep => add_step(model, on_action),
            FlowWindow::Settings => settings(model, on_action),
            FlowWindow::Limits => limits(model, on_action),
            FlowWindow::Connect(outcome) => connect(model, outcome, on_action),
            FlowWindow::NewFlow => Some(new_flow(model, on_action)),
            FlowWindow::Import => Some(import(model, on_action)),
            FlowWindow::Text(number) => Some(text_view(model, number, on_action)),
            FlowWindow::EditText => Some(text_edit(model, on_action)),
            FlowWindow::Details => details(model, on_action),
            FlowWindow::Discard => None,
        }
    };
    window.map(|window| shell(window, focus, on_action))
}
