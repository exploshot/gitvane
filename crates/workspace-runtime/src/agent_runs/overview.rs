use shared_types::RepositoryAgentChoice;

use super::*;
use crate::automatic_review::is_automatic_review;

const GIT_DIRECTORY: &str = ".git";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentRunRepository {
    pub id: String,
    pub folder: Option<PathBuf>,
    pub choice: Option<RepositoryAgentChoice>,
}

#[derive(Debug, Clone)]
pub struct AgentRunOverview {
    pub runs: Vec<AgentRun>,
    pub repositories: Vec<AgentRunRepository>,
    pub home: Option<String>,
}

pub fn repository_folder(repository_id: &str) -> Option<PathBuf> {
    let common = Path::new(repository_id);
    let folder = match common.file_name() {
        Some(name) if name == GIT_DIRECTORY => common.parent()?,
        _ => common,
    };
    common.is_dir().then(|| folder.to_path_buf())
}

impl RunServices {
    pub async fn list_all(&self, cursor: Option<String>, limit: u32) -> Result<AgentRunPage> {
        let (rows, next) = self.store.list_all_agent_runs(cursor, limit).await?.into_parts();
        let mut reconciled = Vec::with_capacity(rows.len());
        for run in rows {
            reconciled.push(if repository_folder(&run.repository_id).is_some() {
                let record = self.store.get_agent_run(run.run_id).await?;
                self.reconcile_idle_flow_run(record).await?
            } else {
                run
            });
        }
        AgentRunPage::new(reconciled, next)
    }

    pub async fn overview(&self, home_path: Option<String>) -> Result<AgentRunOverview> {
        let mut runs = self.list_all(None, AGENT_RUN_PAGE_LIMIT).await?.into_parts().0;
        let home = match home_path {
            Some(path) => match self.admit_path(&path) {
                Ok(id) => Some((id, path)),
                Err(error) if shared_errors::is_repository_unavailable_code(error.code()) => None,
                Err(error) => return Err(error),
            },
            None => None,
        };
        if let Some((_, path)) = &home {
            let own = self.list(path.clone(), None, AGENT_RUN_PAGE_LIMIT).await?.into_parts().0;
            let listed: HashSet<AgentRunId> = runs.iter().map(|run| run.run_id).collect();
            runs.extend(own.into_iter().filter(|run| !listed.contains(&run.run_id)));
        }
        self.take_over_left_behind().await;
        for run in &mut runs {
            if !control::has_owner(run.state) {
                continue;
            }
            let record = self.store.get_agent_run(run.run_id).await?;
            if self.admit_record(&record).is_err()
                || self.backend.borrow().runner_for(record.run.required_isolation).is_none()
            {
                continue;
            }
            match self.settle_lost(run.run_id).await {
                Ok(Some(settled)) => *run = settled,
                Ok(None) => {}
                Err(error) => tracing::warn!(%error, "a lost agent run could not be settled"),
            }
        }
        self.release_ended_accounts().await;
        let mut ids: Vec<&str> = runs.iter().map(|run| run.repository_id.as_str()).collect();
        ids.extend(home.iter().map(|(id, _)| id.as_str()));
        ids.sort_unstable();
        ids.dedup();
        let mut repositories = Vec::with_capacity(ids.len());
        for id in ids {
            let folder = match &home {
                Some((home_id, path)) if home_id == id => Some(PathBuf::from(path)),
                _ => repository_folder(id),
            };
            let choice = match folder {
                Some(_) => show_repository_choice(self.store.as_ref(), Path::new(id))?,
                None => None,
            };
            repositories.push(AgentRunRepository { id: id.to_owned(), folder, choice });
        }
        Ok(AgentRunOverview { home: home.map(|(id, _)| id), repositories, runs })
    }

    pub async fn take_over_left_behind(&self) {
        let mut cursor = None;
        loop {
            let listed =
                self.store.list_agent_runs_for_reconcile(cursor, AGENT_RUN_PAGE_LIMIT).await;
            let page = match listed {
                Ok(page) => page,
                Err(error) => {
                    tracing::warn!(%error, "the waiting agent runs could not be listed");
                    return;
                }
            };
            for record in page.rows {
                let taken = match is_automatic_review(&record.task_ref) {
                    Ok(true) => Ok(()),
                    Ok(false) => self.take_over_waiting(&record).await,
                    Err(error) => Err(error),
                };
                if let Err(error) = taken {
                    tracing::warn!(%error, "a waiting agent run could not be taken over");
                }
            }
            match page.next_cursor {
                Some(next) => cursor = Some(next),
                None => return,
            }
        }
    }

    pub(crate) async fn take_over_waiting(&self, record: &AgentRunRecord) -> Result<()> {
        let Some(own) = &self.command_run_ids else { return Ok(()) };
        let run_id = record.run.run_id;
        if !is_waiting(record.run.state)
            || own.lock().map_err(|_| persistence())?.contains(&run_id)
            || !self.in_reconciliation_scope(record)
        {
            return Ok(());
        }
        if let Err(error) = self.admit_record(record).and_then(|()| self.admit_source(record)) {
            tracing::info!(%error, %run_id, "a waiting agent run is skipped");
            return Ok(());
        }
        if !self.is_left_behind(record).await {
            return Ok(());
        }
        own.lock().map_err(|_| persistence())?.insert(run_id);
        self.start_queue_worker();
        self.queue_notify.notify_one();
        Ok(())
    }

    pub async fn replay_all_events_since(&self, sequence: u64) -> Result<AgentRunReplay> {
        let events =
            self.store.all_agent_run_events_since(sequence, AGENT_RUN_REPLAY_CAPACITY).await?;
        Ok(classify_run_replay(sequence, events))
    }

    pub async fn metrics_across(
        &self,
        run_ids: Vec<AgentRunId>,
    ) -> Result<Vec<(AgentRunId, AgentRunMetrics)>> {
        let mut by_repository: HashMap<String, Vec<AgentRunId>> = HashMap::new();
        for run_id in run_ids {
            let record = self.store.get_agent_run(run_id).await?;
            by_repository.entry(record.run.repository_id).or_default().push(run_id);
        }
        let mut metrics = Vec::new();
        for (repository_id, run_ids) in by_repository {
            metrics.extend(self.store.list_agent_run_metrics(repository_id, run_ids).await?);
        }
        Ok(metrics)
    }
}
