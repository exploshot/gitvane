use tokio::sync::Semaphore;

use crate::error::IpcError;

const READ_CAPACITY: usize = 2;
const HEAVY_READ_CAPACITY: usize = 1;
const MUTATION_CAPACITY: usize = 1;
const CLOSED_DISPATCHER: &str = "Git command dispatcher is closed";
const FAILED_BLOCKING_TASK: &str = "Git command worker did not complete";

static READ_SLOTS: Semaphore = Semaphore::const_new(READ_CAPACITY);
static HEAVY_READ_SLOTS: Semaphore = Semaphore::const_new(HEAVY_READ_CAPACITY);
static MUTATION_SLOTS: Semaphore = Semaphore::const_new(MUTATION_CAPACITY);

pub enum GitOperationKind {
    Read,
    HeavyRead,
    Mutation,
}

pub async fn run_git_operation<T, F>(kind: GitOperationKind, operation: F) -> Result<T, IpcError>
where
    T: Send + 'static,
    F: FnOnce() -> shared_errors::Result<T> + Send + 'static,
{
    let slots = match kind {
        GitOperationKind::Read => &READ_SLOTS,
        GitOperationKind::HeavyRead => &HEAVY_READ_SLOTS,
        GitOperationKind::Mutation => &MUTATION_SLOTS,
    };
    let permit = slots
        .acquire()
        .await
        .map_err(|_| shared_errors::Error::Ipc { detail: CLOSED_DISPATCHER.to_string() })?;
    tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        operation()
    })
    .await
    .map_err(|_| shared_errors::Error::Ipc { detail: FAILED_BLOCKING_TASK.to_string() })?
    .map_err(IpcError::from)
}
