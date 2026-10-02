use std::future::Future;
use std::time::Duration;

pub enum DrainError<E> {
    Operation(E),
    Timeout,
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
