use std::rc::Rc;

use gpui::{Context, Window};

use super::AgentsView;
use super::reload_state::RunsJob;
use crate::atoms::{ActionHandler, SearchInput};
use crate::copy;
use crate::model::{ChannelAction, DETAIL_TAB_BUS, DETAIL_TAB_TOOLING};
use crate::organisms::{DetailPanel, agent_bus_panel, agent_tooling_panel};
use crate::runtime::RuntimeFuture;

fn act_job(label: &'static str) -> RunsJob {
    RunsJob::new(Some(label), copy::AGENT_CHANNELS_ACT_FAILED, copy::AGENT_CHANNELS_ACT_GROUP)
}

fn load_job(label: &'static str) -> RunsJob {
    RunsJob::new(Some(label), copy::AGENT_CHANNELS_LOAD_FAILED, copy::AGENT_CHANNELS_LOAD_GROUP)
}

impl AgentsView {
    pub(super) fn channel_panels(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<DetailPanel> {
        let steer = self.steer_input.get_or_insert_with(|| {
            SearchInput::new(copy::AGENT_BUS_STEER_PLACEHOLDER, window, cx, |view, text, _, cx| {
                view.channels.set_draft(text);
                cx.notify();
            })
        });
        steer.sync(self.channels.draft(), window, cx);
        let steer = steer.state().clone();
        let entity = cx.entity();
        let on_action: ActionHandler<ChannelAction> =
            Rc::new(move |action, cx| entity.update(cx, |view, cx| view.channel_action(action, cx)));
        vec![
            DetailPanel {
                id: DETAIL_TAB_BUS,
                label: copy::AGENT_CHANNEL_TAB_BUS,
                body: agent_bus_panel(&self.channels, &steer, &on_action),
            },
            DetailPanel {
                id: DETAIL_TAB_TOOLING,
                label: copy::AGENT_CHANNEL_TAB_TOOLING,
                body: agent_tooling_panel(&self.channels, &on_action),
            },
        ]
    }

    pub(super) fn channel_tab_opened(&mut self, cx: &mut Context<Self>) {
        let Some(run) = self.selected_run_id() else {
            return;
        };
        match self.runs.detail_tab() {
            DETAIL_TAB_BUS => {
                self.channels.open(run);
                self.load_bus(run, cx);
            }
            DETAIL_TAB_TOOLING => {
                self.channels.open(run);
                self.load_tooling(run, cx);
            }
            _ => {}
        }
    }

    fn load_bus(&mut self, run: shared_types::AgentRunId, cx: &mut Context<Self>) {
        let work = self.runs_backend.bus_snapshot(run);
        self.runs_job(
            load_job(copy::JOB_LOADING_AGENT_BUS),
            work,
            move |view, snapshot, _| view.channels.apply_bus(run, snapshot),
            cx,
        );
    }

    fn load_tooling(&mut self, run: shared_types::AgentRunId, cx: &mut Context<Self>) {
        let Some(path) = self.repository_key() else {
            return;
        };
        let work = self.runs_backend.tooling_snapshot(path, run);
        self.runs_job(
            load_job(copy::JOB_LOADING_AGENT_TOOLING),
            work,
            move |view, snapshot, _| view.channels.apply_tooling(run, snapshot),
            cx,
        );
    }

    fn reload_channel(&mut self, cx: &mut Context<Self>) {
        self.channel_tab_opened(cx);
    }

    fn channel_mutation(
        &mut self,
        label: &'static str,
        work: RuntimeFuture<()>,
        cx: &mut Context<Self>,
    ) {
        self.runs_job(act_job(label), work, |view, (), cx| view.reload_channel(cx), cx);
    }

    fn channel_action(&mut self, action: ChannelAction, cx: &mut Context<Self>) {
        let (Some(run), Some(path)) = (self.selected_run_id(), self.repository_key()) else {
            return;
        };
        match action {
            ChannelAction::Refresh => self.reload_channel(cx),
            ChannelAction::SendSteer => {
                if let Some((recipients, body)) = self.channels.take_steer() {
                    let key = format!(
                        "gui-steer-{}-{}",
                        run.to_hex(),
                        chrono::Utc::now().timestamp_micros()
                    );
                    let work = self.runs_backend.steer(run, recipients, body, key);
                    self.channel_mutation(copy::JOB_SENDING_AGENT_STEER, work, cx);
                }
            }
            ChannelAction::SetMode(principal, mode) => {
                let work = self.runs_backend.set_mailbox_mode(run, principal, mode);
                self.channel_mutation(copy::JOB_SETTING_AGENT_MAILBOX, work, cx);
            }
            ChannelAction::Release(principal, delivery) => {
                let work = self.runs_backend.release_held(run, principal, delivery);
                self.runs_job(
                    act_job(copy::JOB_RELEASING_AGENT_DELIVERY),
                    work,
                    |view, _, cx| view.reload_channel(cx),
                    cx,
                );
            }
            ChannelAction::PreviewGrant => {
                let work = self.runs_backend.tool_preview(path, run);
                self.runs_job(
                    act_job(copy::JOB_PREVIEWING_AGENT_GRANT),
                    work,
                    move |view, preview, _| view.channels.apply_preview(run, preview),
                    cx,
                );
            }
            ChannelAction::ToggleTool(tool) => {
                self.channels.toggle_tool(tool);
                cx.notify();
            }
            ChannelAction::ApproveGrant => {
                let tools = self.channels.selected_tools().to_vec();
                let work = self.runs_backend.tool_approve(path, run, tools);
                self.runs_job(
                    act_job(copy::JOB_APPROVING_AGENT_GRANT),
                    work,
                    |view, _, cx| view.reload_channel(cx),
                    cx,
                );
            }
            ChannelAction::SetScope(scope) => {
                let work = self.runs_backend.tool_scope(scope);
                self.runs_job(
                    act_job(copy::JOB_SETTING_AGENT_SCOPE),
                    work,
                    |view, _, cx| view.reload_channel(cx),
                    cx,
                );
            }
            ChannelAction::SetActivation { server_id, digest, active } => {
                let work = self.runs_backend.tool_activation(path, server_id, digest, active);
                self.runs_job(
                    act_job(copy::JOB_SETTING_AGENT_ACTIVATION),
                    work,
                    |view, _, cx| view.reload_channel(cx),
                    cx,
                );
            }
        }
    }
}
