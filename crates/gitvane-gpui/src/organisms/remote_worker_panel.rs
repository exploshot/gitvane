use gitvane_core::remote_workers::{RemoteWorkerProfile, RemoteWorkerStream};
use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div, px, rgb};
use shared_types::remote_consent::ResourceBundleStatus;

use crate::atoms::{
    ActionHandler, action_button, action_click, muted_text, section_title, text_input,
};
use crate::copy;
use crate::element_ids::{
    WORKER_EMPTY_SELECTOR, WORKER_INPUT_ID, WORKER_INPUT_SELECTOR, WORKER_LAUNCH_ID,
    WORKER_LAUNCH_SELECTOR, WORKER_LOGS_ID, WORKER_LOGS_SELECTOR, WORKER_PANEL_SELECTOR,
    WORKER_PROFILE_SELECTOR, WORKER_TRUNCATED_SELECTOR, WORKER_UNAVAILABLE_SELECTOR,
};
use crate::model::{WorkerRun, bundle_line, outcome_label};
use crate::molecules::{empty_state, muted_row, select_row};
use crate::theme;

const INPUT_MIN_HEIGHT_PX: f32 = 72.0;
const LOGS_MAX_HEIGHT_PX: f32 = 256.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkerAction {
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
    pub input_focused: bool,
    pub loading: bool,
    pub load_failed: bool,
    pub pending: bool,
    pub blocked: bool,
    pub launchable: bool,
    pub bundle: ResourceBundleStatus,
    pub run: Option<&'a WorkerRun>,
}

fn log_view(run: &WorkerRun) -> Stateful<Div> {
    div()
        .id(WORKER_LOGS_ID)
        .debug_selector(|| WORKER_LOGS_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .max_h(px(LOGS_MAX_HEIGHT_PX))
        .overflow_y_scroll()
        .p_2()
        .rounded_md()
        .bg(rgb(theme::palette().surface))
        .font_family(theme::MONO_FONT_FAMILY)
        .text_xs()
        .children(run.logs.iter().map(|log| {
            let color = match log.stream {
                RemoteWorkerStream::Stdout => theme::palette().text_muted,
                RemoteWorkerStream::Stderr => theme::palette().warning,
            };
            div().text_color(rgb(color)).child(SharedString::from(log.text.clone()))
        }))
}

fn run_view(run: &WorkerRun, blocked: bool) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .children(
            run.outcome
                .filter(|_| run.succeeded())
                .map(|outcome| div().child(SharedString::from(outcome_label(outcome)))),
        )
        .children(
            (run.outcome.is_some() && blocked).then(|| muted_text(copy::WORKER_AWAITING_RELEASE)),
        )
        .children(run.truncated.then(|| {
            div()
                .debug_selector(|| WORKER_TRUNCATED_SELECTOR.to_owned())
                .child(muted_text(copy::WORKER_TRUNCATED))
        }))
        .child(log_view(run))
}

pub fn remote_worker_panel(panel: &WorkerPanel, on_action: &WorkerHandler) -> Div {
    let failed = panel.bundle == ResourceBundleStatus::FailedVerification;
    let selected_label = panel
        .profiles
        .iter()
        .find(|profile| Some(profile.profile_id.as_str()) == panel.selected)
        .map(|profile| profile.label.clone());
    let editable = !panel.pending && !panel.blocked;
    let empty = !failed && !panel.loading && !panel.load_failed && panel.profiles.is_empty();
    let form = (!failed && !panel.profiles.is_empty()).then(|| {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .children(selected_label.map(|label| {
                select_row(
                    WORKER_PROFILE_SELECTOR,
                    copy::WORKER_PROFILE,
                    label,
                    panel.menu_open && editable,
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
                        panel.input_focused && editable,
                        INPUT_MIN_HEIGHT_PX,
                    )
                    .when(editable, |input| input.cursor_text()),
                ),
            )
            .children(panel.blocked.then(|| muted_row(copy::WORKER_BUSY)))
            .child(div().debug_selector(|| WORKER_LAUNCH_SELECTOR.to_owned()).child(action_button(
                WORKER_LAUNCH_ID,
                copy::WORKER_LAUNCH,
                panel.launchable && editable,
                action_click(on_action, WorkerAction::Launch),
            )))
    });
    div()
        .debug_selector(|| WORKER_PANEL_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .pt_2()
        .border_t_1()
        .border_color(rgb(theme::palette().border))
        .child(section_title(copy::WORKER_HEADING))
        .children((panel.bundle != ResourceBundleStatus::Available).then(|| {
            div()
                .debug_selector(|| WORKER_UNAVAILABLE_SELECTOR.to_owned())
                .child(muted_text(bundle_line(panel.bundle)))
        }))
        .children(empty.then(|| empty_state(copy::WORKER_EMPTY, None, WORKER_EMPTY_SELECTOR)))
        .children(form)
        .children(panel.run.map(|run| run_view(run, panel.blocked)))
}
