use std::future::Future;
use std::time::Duration;

pub async fn bounded_drain<F, E>(drain: F, deadline: Duration) -> Option<Result<(), E>>
where
    F: Future<Output = Result<(), E>>,
{
    tokio::time::timeout(deadline, drain).await.ok()
}
