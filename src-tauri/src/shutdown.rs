use std::future::Future;
use std::time::Duration;

pub enum DrainError<E> {
    Operation(E),
    Timeout,
}

pub async fn bounded_history_shutdown<F>(
    shutdown: &mut F,
    deadline: Duration,
) -> Result<F::Output, DrainError<std::convert::Infallible>>
where
    F: Future + Unpin,
{
    tokio::time::timeout(deadline, shutdown).await.map_err(|_| DrainError::Timeout)
}

pub async fn bounded_drain<F, E>(drain: F, deadline: Duration) -> Result<(), DrainError<E>>
where
    F: Future<Output = Result<(), E>>,
{
    match tokio::time::timeout(deadline, drain).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(DrainError::Operation(error)),
        Err(_) => Err(DrainError::Timeout),
    }
}
