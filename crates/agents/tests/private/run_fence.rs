use agents::RunStartFence;

pub struct AllowRunStartFence;

impl RunStartFence for AllowRunStartFence {
    fn publish(
        &self,
        operation: &mut dyn FnMut() -> shared_errors::Result<()>,
    ) -> shared_errors::Result<()> {
        operation()
    }

    fn cancel_handle(&self) -> engine_git::CloneCancelHandle {
        engine_git::CloneCancelHandle::new()
    }
}
