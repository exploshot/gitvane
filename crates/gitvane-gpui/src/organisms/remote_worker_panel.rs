use crate::molecules::content_layout as layout;
use gitvane_core::remote_workers::{RemoteWorkerProfile, RemoteWorkerStream};
use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div, px, rgb};

use crate::atoms::{
    ActionHandler, ButtonKind, ScrollRegion, TooltipExt, action_press_if, button, edit_action,
    muted_text, section_title, text_input,
};
use crate::copy;
use crate::element_ids::{
    WORKER_EMPTY_SELECTOR, WORKER_INPUT_ID, WORKER_INPUT_SELECTOR, WORKER_LAUNCH_ID,
    WORKER_LOGS_ID, WORKER_LOGS_SELECTOR, WORKER_PROFILE_SELECTOR,
};
use crate::model::{WorkerRun, outcome_label};
use crate::molecules::{
    LogLine, RowHeading, SelectState, empty_state, explained_select_row, log_box, muted_row,
};
use crate::theme;

use gpui_component::scroll::Scrollable;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkerAction {
    Type(String),
    ProfileMenu(bool),
    PickProfile(usize),
    Launch,
}

pub type WorkerHandler = ActionHandler<WorkerAction>;

pub struct WorkerPanel<'a> {
    pub profiles: &'a [RemoteWorkerProfile],
    pub selected: Option<&'a str>,
    pub menu_open: bool,
    pub input: &'a str,
    pub loading: bool,
    pub load_failed: bool,
    pub pending: bool,
    pub blocked: bool,
    pub refused: Option<SharedString>,
    pub launchable: bool,
    pub run: Option<&'a WorkerRun>,
}

fn log_view(run: &WorkerRun) -> Scrollable<Stateful<Div>> {
    log_box(
        WORKER_LOGS_ID,
        WORKER_LOGS_SELECTOR,
        run.logs.iter().map(|log| LogLine {
            text: SharedString::from(log.text.clone()),
            color: match log.stream {
                RemoteWorkerStream::Stdout => theme::palette().text_muted,
                RemoteWorkerStream::Stderr => theme::palette().warning,
            },
        }),
    )
    .max_h(px(theme::REMOTE_WORKER_LOGS_MAX_HEIGHT_PX))
    .scroll_y_fit(WORKER_LOGS_ID)
}

fn run_view(run: &WorkerRun, blocked: bool) -> Div {
    layout::column(layout::COMPACT)
        .children(
            run.outcome
                .filter(|_| run.succeeded())
                .map(|outcome| div().child(SharedString::from(outcome_label(outcome)))),
        )
        .children(
            (run.outcome.is_some() && blocked).then(|| muted_text(copy::WORKER_AWAITING_RELEASE)),
        )
        .child(log_view(run))
}

pub fn remote_worker_panel(panel: &WorkerPanel, on_action: &WorkerHandler) -> Div {
    let selected_label = panel
        .profiles
        .iter()
        .find(|profile| Some(profile.profile_id.as_str()) == panel.selected)
        .map(|profile| profile.label.clone());
    let editable = !panel.pending && !panel.blocked;
    let empty = !panel.loading && !panel.load_failed && panel.profiles.is_empty();
    let form = (!panel.profiles.is_empty()).then(|| {
        layout::column(layout::NORMAL)
            .children(selected_label.map(|label| {
                explained_select_row(
                    WORKER_PROFILE_SELECTOR,
                    RowHeading::new(copy::WORKER_PROFILE, &copy::ABOUT_ROW_WORKER_PROFILE),
                    label,
                    SelectState { open: panel.menu_open, enabled: editable },
                    WorkerAction::ProfileMenu,
                    panel
                        .profiles
                        .iter()
                        .enumerate()
                        .map(|(index, profile)| {
                            (
                                SharedString::from(profile.label.clone()),
                                WorkerAction::PickProfile(index),
                            )
                        })
                        .collect(),
                    on_action,
                )
            }))
            .child(muted_text(copy::WORKER_TASK))
            .child(
                div().debug_selector(|| WORKER_INPUT_SELECTOR.to_owned()).child(
                    text_input(
                        WORKER_INPUT_ID,
                        panel.input,
                        copy::WORKER_TASK_PLACEHOLDER,
                        edit_action(on_action, WorkerAction::Type),
                    )
                    .multiline(theme::REMOTE_WORKER_INPUT_MIN_HEIGHT_PX),
                ),
            )
            .children(panel.blocked.then(|| muted_row(copy::WORKER_BUSY)))
            .child(
                button(
                    ButtonKind::Secondary,
                    WORKER_LAUNCH_ID,
                    copy::WORKER_LAUNCH,
                    action_press_if(
                        panel.launchable && editable && panel.refused.is_none(),
                        on_action,
                        WorkerAction::Launch,
                    ),
                )
                .when_some(panel.refused.clone(), |button, reason| button.hint(reason)),
            )
    });
    div()
        .flex()
        .flex_col()
        .gap_2()
        .pt_2()
        .border_t_1()
        .border_color(rgb(theme::palette().border))
        .child(section_title(copy::WORKER_HEADING))
        .children(empty.then(|| empty_state(copy::WORKER_EMPTY, None, WORKER_EMPTY_SELECTOR)))
        .children(form)
        .children(panel.run.map(|run| run_view(run, panel.blocked)))
}
