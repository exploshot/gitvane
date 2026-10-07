use std::future::{Future, poll_fn};
use std::pin::pin;
use std::task::Poll;

use providers_remote::{ClientCloneProgress, ClientInvalidations, ClientWorkerOutput};
use shared_types::remote_clone::CloneProgressFrame;
use shared_types::remote_events::RepositoryInvalidation;
use shared_types::remote_workers::WorkerOutputFrame;

pub use gitvane_core::remote_workers::{
    MAX_UNACKNOWLEDGED_WORKER_OUTPUTS, OutputOwner, RemoteWorkerLaunch, RemoteWorkerOrigin,
    RemoteWorkerOutcome, RemoteWorkerOutputEvent, RemoteWorkerOutputUpdate, RemoteWorkerProfile,
    RemoteWorkerStream, RemoteWorkerSubscription, SendOutput, project,
};

const STREAMS: usize = 3;

pub(super) trait Source: Send {
    type Item;
    fn next(&mut self) -> impl Future<Output = shared_errors::Result<Self::Item>> + Send;
}
impl Source for ClientInvalidations {
    type Item = RepositoryInvalidation;
    fn next(&mut self) -> impl Future<Output = shared_errors::Result<Self::Item>> + Send {
        ClientInvalidations::next(self)
    }
}
impl Source for ClientCloneProgress {
    type Item = CloneProgressFrame;
    fn next(&mut self) -> impl Future<Output = shared_errors::Result<Self::Item>> + Send {
        ClientCloneProgress::next(self)
    }
}
impl Source for ClientWorkerOutput {
    type Item = WorkerOutputFrame;
    fn next(&mut self) -> impl Future<Output = shared_errors::Result<Self::Item>> + Send {
        ClientWorkerOutput::next(self)
    }
}

pub(super) enum Delivery<I, P, O> {
    Invalidation(shared_errors::Result<I>),
    Progress(shared_errors::Result<P>),
    Output(shared_errors::Result<O>),
}

// see NGG-243
pub(super) struct Streams<I, P, O> {
    invalidations: I,
    progress: P,
    outputs: O,
    turn: usize,
}
impl<I: Source, P: Source, O: Source> Streams<I, P, O> {
    pub(super) fn new(invalidations: I, progress: P, outputs: O) -> Self {
        Self { invalidations, progress, outputs, turn: 0 }
    }

    pub(super) async fn next(&mut self) -> Delivery<I::Item, P::Item, O::Item> {
        let Self { invalidations, progress, outputs, turn } = self;
        let mut invalidation = pin!(invalidations.next());
        let mut frame = pin!(progress.next());
        let mut output = pin!(outputs.next());
        poll_fn(|context| {
            for offset in 0..STREAMS {
                let index = (*turn + offset) % STREAMS;
                let ready = match index {
                    0 => invalidation.as_mut().poll(context).map(Delivery::Invalidation),
                    1 => frame.as_mut().poll(context).map(Delivery::Progress),
                    _ => output.as_mut().poll(context).map(Delivery::Output),
                };
                if ready.is_ready() {
                    *turn = (index + 1) % STREAMS;
                    return ready;
                }
            }
            Poll::Pending
        })
        .await
    }
}
