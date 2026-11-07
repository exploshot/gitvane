use std::sync::Mutex;
use std::time::Duration;

use tauri::async_runtime::JoinHandle;
use tokio::sync::watch;

pub const RETENTION_TASK_SHUTDOWN_DEADLINE: Duration = Duration::from_secs(10);

pub struct RetentionTask {
    handle: JoinHandle<()>,
    stop: watch::Sender<bool>,
    label: &'static str,
}

pub struct AgentHistoryRetentionTask(pub Mutex<Option<RetentionTask>>);

pub struct AgentBusRetentionTask(pub Mutex<Option<RetentionTask>>);

pub struct AgentBusReconcilerTask(pub Mutex<Option<RetentionTask>>);

impl RetentionTask {
    pub fn new(handle: JoinHandle<()>, stop: watch::Sender<bool>, label: &'static str) -> Self {
        Self { handle, stop, label }
    }

    pub async fn stop(mut self) {
        if let Err(error) = self.stop.send(true) {
            eprintln!("{} cancellation failed: {error}", self.label);
        }
        match tokio::time::timeout(RETENTION_TASK_SHUTDOWN_DEADLINE, &mut self.handle).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => eprintln!("{} task failed: {error}", self.label),
            Err(error) => {
                eprintln!("{} shutdown timed out: {error}", self.label);
                self.handle.abort();
                match self.handle.await {
                    Ok(()) => {}
                    Err(tauri::Error::JoinError(error)) if error.is_cancelled() => {}
                    Err(error) => eprintln!("{} task failed: {error}", self.label),
                }
            }
        }
    }
}
