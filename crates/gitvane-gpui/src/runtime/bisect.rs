use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;

use shared_errors::{Error, Result};
use shared_types::bisect::BisectState;
use tokio::sync::{mpsc, watch};
use workspace_runtime::bisect_run::{
    self, BisectRunCancellation, BisectRunEnd, BisectRunOutcome, BisectRunProgress, BisectRunSetup,
};
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::flow_execution::FlowProgress;
use workspace_runtime::local_checks::repository_check_guest_at;
use workspace_runtime::mutations::MutationOperation;

use super::{RepositoryRuntime, RuntimeFuture, repository_text, run_on};
use crate::copy;
use crate::model::BisectRunLocation;

const INTERRUPTED_RUN_OPERATION: &str = "bisect_interrupted_run";

#[derive(Debug, Clone)]
pub enum BisectRunEvent {
    StepStarted { commit_oid: String, steps_left: Option<u32> },
    StepFinished { output_excerpt: String },
}

struct ChannelProgress {
    events: mpsc::UnboundedSender<BisectRunEvent>,
}

impl ChannelProgress {
    fn send(&self, event: BisectRunEvent) -> Result<()> {
        self.events
            .send(event)
            .map_err(|_| Error::Ipc { detail: copy::BISECT_RUN_VIEW_CLOSED.to_owned() })
    }
}

impl BisectRunProgress for ChannelProgress {
    fn step_started(&self, commit_oid: &str, steps_left: Option<u32>) -> Result<()> {
        self.send(BisectRunEvent::StepStarted { commit_oid: commit_oid.to_owned(), steps_left })
    }

    fn step_finished(&self, outcome: &BisectRunOutcome) -> Result<()> {
        self.send(BisectRunEvent::StepFinished { output_excerpt: outcome.output_excerpt.clone() })
    }
}

impl RepositoryRuntime {
    pub fn run_bisect_automatic(
        &self,
        path: PathBuf,
        state: BisectState,
        location: BisectRunLocation,
        command: String,
        timeout_secs: u64,
        events: mpsc::UnboundedSender<BisectRunEvent>,
    ) -> (watch::Sender<bool>, RuntimeFuture<BisectRunEnd>) {
        self.runs_ending.send_replace(false);
        let ending = self.runs_ending.subscribe();
        let (sender, cancellation) = BisectRunCancellation::channel(Some(ending.clone()));
        let future = self.on_session(move |session| async move {
            let repository_path = repository_text(&path)?.to_owned();
            let common = session.stack_identity(&path)?;
            let store = session.store();
            let guest = repository_check_guest_at(
                &store,
                &common,
                location,
                gitvane_core::flow_start::installed_worker_backend,
            )?;
            let Some(guest) = guest else {
                return Err(Error::Validation {
                    reason: copy::BISECT_RUN_GUEST_UNAVAILABLE.to_owned(),
                });
            };
            let setup = BisectRunSetup {
                guest: guest.as_ref(),
                repository_path: &repository_path,
                command: &command,
                timeout_secs,
                cancellation: cancellation as Arc<dyn FlowProgress>,
            };
            let progress = ChannelProgress { events };
            let worktree = state.worktree_path.clone();
            git_engine::mark_bisect_run(&worktree)?;
            let end = bisect_run::run(
                &setup,
                state,
                &progress,
                |worktree_path, expected_commit_oid, verdict| {
                    let session = Arc::clone(&session);
                    let path = path.clone();
                    async move {
                        session
                            .mutate(
                                path,
                                MutationOperation::StepBisect {
                                    worktree_path,
                                    expected_commit_oid,
                                    verdict,
                                },
                            )
                            .await
                            .and_then(|result| result.into_step_bisect())
                    }
                },
            )
            .await;
            if !*ending.borrow() {
                git_engine::take_bisect_run_mark(&worktree)?;
            }
            end
        });
        (sender, future)
    }

    pub fn end_bisect_runs(&self) -> impl Future<Output = ()> + Send + use<> {
        let ending = Arc::clone(&self.runs_ending);
        ending.send_replace(true);
        async move { ending.closed().await }
    }

    pub fn take_interrupted_bisect_run(&self, worktree_path: String) -> RuntimeFuture<bool> {
        let running = self.runs_ending.receiver_count() > 0;
        run_on(
            &self.handle,
            run_blocking(INTERRUPTED_RUN_OPERATION, move || {
                Ok(!running && git_engine::take_bisect_run_mark(&worktree_path)?)
            }),
        )
    }
}
