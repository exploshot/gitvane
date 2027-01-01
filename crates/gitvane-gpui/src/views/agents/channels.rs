use crate::element_ids;
use gpui::{AnyElement, Context, Window};
use shared_types::{AgentRunId, RunState};
use workspace_runtime::agent_tooling::TakeBack;

use super::AgentsView;
use super::reload_state::RunsJob;
use crate::atoms::SearchInput;
use crate::copy;
use crate::model::{AgentChannelsModel, AgentWindow, Begin, ChannelAction};
use crate::organisms::{agent_bus_panel, agent_tooling_confirmation, agent_tooling_panel};
use crate::runtime::RuntimeFuture;
use crate::views::bind;

#[derive(Default)]
pub(super) struct ChannelsState {
    pub(super) model: AgentChannelsModel,
    steer: Option<SearchInput>,
}

fn act_job(label: &'static str) -> RunsJob {
    RunsJob::new(
        Some(label),
        copy::AGENT_CHANNELS_ACT_FAILED.as_str(),
        element_ids::AGENT_CHANNELS_ACT_GROUP,
    )
}

fn load_job(label: Option<&'static str>) -> RunsJob {
    RunsJob::new(
        label,
        copy::AGENT_CHANNELS_LOAD_FAILED.as_str(),
        element_ids::AGENT_CHANNELS_LOAD_GROUP,
    )
    .of_listed_run()
}

impl AgentsView {
    fn folder_text(&self, run: AgentRunId) -> Option<String> {
        self.runs.folder_of(run)?.to_str().map(str::to_owned)
    }

    pub fn show_thread(
        &mut self,
        run: AgentRunId,
        thread: shared_types::agent_bus::BusThreadId,
        cx: &mut Context<Self>,
    ) {
        self.show_run_with_thread(run, Some(thread), cx);
        self.runs.open_window(AgentWindow::Messages);
    }

    pub(super) fn bus_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let steer = self.channels.steer.get_or_insert_with(|| {
            SearchInput::new(copy::AGENT_BUS_STEER_PLACEHOLDER, window, cx, |view, text, _, cx| {
                view.channels.model.set_draft(text);
                cx.notify();
            })
        });
        steer.relabel(window, cx);
        steer.sync(self.channels.model.draft(), window, cx);
        let steer = steer.state().clone();
        let on_action = bind(&cx.entity(), Self::channel_action);
        agent_bus_panel(&self.channels.model, &steer, &on_action)
    }

    pub(super) fn tooling_panel(&self, cx: &mut Context<Self>) -> (AnyElement, Option<AnyElement>) {
        let on_action = bind(&cx.entity(), Self::channel_action);
        let model = &self.channels.model;
        (agent_tooling_panel(model, &on_action), agent_tooling_confirmation(model, &on_action))
    }

    pub(super) fn channel_tab_opened(&mut self, cx: &mut Context<Self>) {
        let Some(run) = self.selected_run_id() else {
            return;
        };
        self.channels.model.ensure_run(run);
        self.load_bus(run, cx);
        self.load_tooling(run, cx);
    }

    fn load_bus(&mut self, run: AgentRunId, cx: &mut Context<Self>) {
        let label = match self.channels.model.bus.begin(run) {
            Begin::Deferred => return,
            Begin::First => Some(copy::JOB_LOADING_AGENT_BUS),
            Begin::Refresh => None,
        };
        let work = self.runs_backend.bus_snapshot(run, self.channels.model.extra_pages());
        self.runs_job(
            load_job(label.map(|text| text.as_str()))
                .failing(|view| view.channels.model.bus.fail(view.selected_run_id())),
            work,
            move |view, snapshot, cx| {
                let again = view.channels.model.bus.apply(view.channels.model.run, run, snapshot);
                if view.channels.model.run == Some(run) {
                    view.runs.apply_unread_inbox(run, view.channels.model.unread_inbox());
                }
                let more = view.channels.model.seek_thread() || again;
                if more && view.selected_run_id() == Some(run) {
                    view.load_bus(run, cx);
                }
            },
            cx,
        );
    }

    fn load_saved(&mut self, cx: &mut Context<Self>) {
        let label = match self.channels.model.saved.start() {
            Begin::Deferred => return,
            Begin::First => Some(copy::JOB_LOADING_AGENT_TOOLING),
            Begin::Refresh => None,
        };
        let job = RunsJob::new(
            label.map(|text| text.as_str()),
            copy::AGENT_TOOLING_SAVED_FAILED.as_str(),
            element_ids::AGENT_TOOLING_SAVED_GROUP,
        );
        self.runs_job(
            job.failing(|view| {
                view.channels.model.saved.reset();
                view.channels.model.saved.abort();
            }),
            self.runs_backend.saved_tool_approvals(),
            move |view, saved, cx| {
                if view.channels.model.saved.apply(Some(()), (), saved) {
                    view.load_saved(cx);
                }
            },
            cx,
        );
    }

    fn load_tooling(&mut self, run: AgentRunId, cx: &mut Context<Self>) {
        self.load_saved(cx);
        let Some(path) = self.folder_text(run) else {
            return;
        };
        let live =
            self.runs.selected_run().is_some_and(|selected| selected.state == RunState::Running);
        let label = match self.channels.model.tooling.begin(run) {
            Begin::Deferred => return,
            Begin::First => Some(copy::JOB_LOADING_AGENT_TOOLING),
            Begin::Refresh => None,
        };
        let work = self.runs_backend.tooling_snapshot(path, run, live);
        self.runs_job(
            load_job(label.map(|text| text.as_str()))
                .failing(|view| view.channels.model.tooling.fail(view.selected_run_id())),
            work,
            move |view, snapshot, cx| {
                let again =
                    view.channels.model.tooling.apply(view.channels.model.run, run, snapshot);
                if again && view.selected_run_id() == Some(run) {
                    view.load_tooling(run, cx);
                }
            },
            cx,
        );
    }

    fn channel_mutation(
        &mut self,
        label: &'static str,
        work: RuntimeFuture<()>,
        cx: &mut Context<Self>,
    ) {
        self.runs_job(act_job(label), work, |view, (), cx| view.channel_tab_opened(cx), cx);
    }

    fn take_back(&mut self, selection: TakeBack, cx: &mut Context<Self>) {
        self.channels.model.drop_grants();
        let work = self.runs_backend.tool_take_back(selection);
        self.channel_mutation(copy::JOB_TAKING_BACK_AGENT_TOOLS.as_str(), work, cx);
    }

    fn channel_action(&mut self, action: ChannelAction, cx: &mut Context<Self>) {
        let action = match action {
            ChannelAction::ConfirmPending => match self.channels.model.confirm() {
                Some(confirmed) => confirmed,
                None => return,
            },
            ChannelAction::DismissPending => {
                self.channels.model.dismiss();
                cx.notify();
                return;
            }
            requested => match self.channels.model.request(requested) {
                Some(immediate) => immediate,
                None => {
                    cx.notify();
                    return;
                }
            },
        };
        let Some(run) = self.channels.model.run else {
            return;
        };
        let Some(path) = self.folder_text(run) else {
            return;
        };
        match action {
            ChannelAction::SendSteer => {
                if let Some((recipients, body, key)) = self.channels.model.begin_steer() {
                    let work = self.runs_backend.steer(run, recipients, body, key);
                    self.runs_job(
                        act_job(copy::JOB_SENDING_AGENT_STEER.as_str())
                            .failing(|view| view.channels.model.steer_failed()),
                        work,
                        move |view, (), cx| {
                            view.channels.model.steer_sent(run);
                            view.channel_tab_opened(cx);
                        },
                        cx,
                    );
                    cx.notify();
                }
            }
            ChannelAction::SetMode(principal, mode) => {
                let work = self.runs_backend.set_mailbox_mode(run, principal, mode);
                self.channel_mutation(copy::JOB_SETTING_AGENT_MAILBOX.as_str(), work, cx);
            }
            ChannelAction::Release(principal, delivery) => {
                let work = self.runs_backend.release_held(run, principal, delivery);
                self.channel_mutation(copy::JOB_RELEASING_AGENT_DELIVERY.as_str(), work, cx);
            }
            ChannelAction::LoadMore(list) => {
                self.channels.model.load_more(list);
                self.channel_tab_opened(cx);
                cx.notify();
            }
            ChannelAction::PreviewGrant => {
                let work = self.runs_backend.tool_preview(path, run);
                self.runs_job(
                    act_job(copy::JOB_PREVIEWING_AGENT_GRANT.as_str()),
                    work,
                    move |view, preview, _| view.channels.model.apply_preview(run, preview),
                    cx,
                );
            }
            ChannelAction::ToggleTool(tool) => {
                self.channels.model.toggle_tool(tool);
                cx.notify();
            }
            ChannelAction::ApproveGrant => {
                let tools = self.channels.model.selected_tools().to_vec();
                let work = self.runs_backend.tool_approve(path, run, tools);
                self.runs_job(
                    act_job(copy::JOB_APPROVING_AGENT_GRANT.as_str()),
                    work,
                    |view, grant, cx| {
                        let running = view.runs.runs().iter().any(|run| {
                            run.run_id == grant.run_id() && run.state == RunState::Running
                        });
                        if running {
                            view.channels.model.apply_grant(grant);
                        }
                        view.channel_tab_opened(cx);
                    },
                    cx,
                );
            }
            ChannelAction::SetScope(scope) => {
                self.channels.model.drop_grants();
                let work = self.runs_backend.tool_scope(scope);
                self.channel_mutation(copy::JOB_SETTING_AGENT_SCOPE.as_str(), work, cx);
            }
            ChannelAction::SetActivation { server_id, digest, active } => {
                self.channels.model.drop_grants();
                let work = self.runs_backend.tool_activation(path, server_id, digest, active);
                self.channel_mutation(copy::JOB_SETTING_AGENT_ACTIVATION.as_str(), work, cx);
            }
            ChannelAction::TakeBackOne(id) => self.take_back(TakeBack::One(id), cx),
            ChannelAction::TakeBackRepository => self.take_back(TakeBack::Repository(path), cx),
            ChannelAction::TakeBackAll => self.take_back(TakeBack::All, cx),
            ChannelAction::AllThreads => {
                self.channels.model.select_thread(None);
                cx.notify();
            }
            ChannelAction::Refresh => self.channel_tab_opened(cx),
            ChannelAction::ConfirmPending | ChannelAction::DismissPending => {}
        }
    }
}
