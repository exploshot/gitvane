use shared_errors::{Error, Result};

const BLOCKING_TASK_FAILED: &str = "blocking task did not complete";

pub async fn run_blocking<T, F>(operation: &'static str, task: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T> + Send + 'static,
{
    tokio::task::spawn_blocking(task).await.map_err(|error| Error::Repo {
        operation,
        path: None,
        detail: format!("{BLOCKING_TASK_FAILED}: {error}"),
    })?
}
