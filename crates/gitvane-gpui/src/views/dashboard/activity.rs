use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{ClickEvent, Context, Div, SharedString, div, px};

use super::DashboardView;
use crate::atoms::{SurfaceVariant, badge, meta_text, progress_bar, scroll_column, surface};
use crate::copy;
use crate::element_ids::DASHBOARD_ACTIVITY_SCROLL_ID;
use crate::model::{MultiplanChoice, QueueTarget, RunRow, SourceState};
use crate::molecules::{activity_row, panel_header};
use crate::theme;

const PROGRAMME_SLUG: &str = "programme";
const RUN_SLUG: &str = "run";

impl DashboardView {
    fn activity_note(line: impl Into<SharedString>) -> Div {
        div().px(px(theme::SPACE_16_PX)).pb_3().child(meta_text(line))
    }

    fn programme_rows(&self, choices: &[MultiplanChoice], cx: &Context<Self>) -> Vec<Div> {
        choices
            .iter()
            .take(theme::ACTIVITY_PROGRAMME_LIMIT)
            .enumerate()
            .map(|(index, choice)| {
                let detail = match choice.steps {
                    Some((done, total)) if total > 0 => layout::column(layout::COMPACT)
                        .child(meta_text(SharedString::from(copy::plan_steps(done, total))))
                        .child(progress_bar(
                            (done as f32 * theme::PROGRESS_FULL_PERCENT / total as f32) as u8,
                        )),
                    _ => meta_text(copy::COMMON_ACTIVE),
                };
                let target = QueueTarget::Programme(choice.id.clone());
                activity_row(
                    PROGRAMME_SLUG,
                    index,
                    choice.title.clone(),
                    detail,
                    copy::QUEUE_ACTION_PLAN.as_str(),
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.run_queue_target(target.clone(), cx)
                    }),
                )
            })
            .collect()
    }

    fn run_rows_view(&self, runs: &[RunRow], cx: &Context<Self>) -> Vec<Div> {
        runs.iter()
            .take(theme::ACTIVITY_RUN_LIMIT)
            .enumerate()
            .map(|(index, run)| {
                let run_id = run.id;
                let detail = layout::inline(layout::NORMAL)
                    .child(badge(run.state_label, run.tone))
                    .children(run.progress.percent().map(progress_bar))
                    .child(
                        meta_text(SharedString::from(copy::queue_meta(
                            &run.repository,
                            Some(&run.age),
                        )))
                        .min_w_0()
                        .truncate(),
                    );
                activity_row(
                    RUN_SLUG,
                    index,
                    run.title.clone(),
                    detail,
                    copy::QUEUE_ACTION_RUNS.as_str(),
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.run_queue_target(QueueTarget::Agents(run_id), cx)
                    }),
                )
            })
            .collect()
    }

    pub(super) fn render_activity(&self, cx: &Context<Self>) -> Div {
        let programme_body = match self.programme_state(cx) {
            SourceState::Idle => vec![Self::activity_note(copy::ACTIVITY_PROGRAMMES_UNLOADED)],
            SourceState::Loading => vec![Self::activity_note(copy::ACTIVITY_PROGRAMMES_LOADING)],
            SourceState::Failed => vec![Self::activity_note(copy::ACTIVITY_PROGRAMMES_FAILED)],
            SourceState::Ready(choices) if choices.is_empty() => {
                vec![Self::activity_note(copy::ACTIVITY_PROGRAMMES_EMPTY)]
            }
            SourceState::Ready(choices) => self.programme_rows(&choices, cx),
        };
        let run_body = match &self.agent_runs {
            SourceState::Idle => {
                vec![Self::activity_note(copy::COMMON_OPEN_A_REPOSITORY_TO_SEE_ITS)]
            }
            SourceState::Loading => vec![Self::activity_note(copy::ACTIVITY_RUNS_LOADING)],
            SourceState::Failed => vec![Self::activity_note(copy::ACTIVITY_RUNS_FAILED)],
            SourceState::Ready(runs) if runs.is_empty() => {
                vec![Self::activity_note(copy::ACTIVITY_RUNS_EMPTY)]
            }
            SourceState::Ready(runs) => self.run_rows_view(runs, cx),
        };
        surface(SurfaceVariant::Standard)
            .flex_1()
            .min_h_0()
            .child(panel_header(copy::COMMON_ACTIVITY))
            .child(
                scroll_column(DASHBOARD_ACTIVITY_SCROLL_ID)
                    .child(
                        div()
                            .px(px(theme::SPACE_16_PX))
                            .pb_2()
                            .child(meta_text(copy::COMMON_PROGRAMMES)),
                    )
                    .children(programme_body)
                    .child(
                        div()
                            .px(px(theme::SPACE_16_PX))
                            .py_2()
                            .child(meta_text(copy::COMMON_AGENT_RUNS)),
                    )
                    .children(run_body),
            )
    }
}
