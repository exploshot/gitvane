use agents::RunStartFence;

pub struct AllowRunStartFence;

impl RunStartFence for AllowRunStartFence {
    fn publish(
        &self,
        operation: &mut dyn FnMut() -> shared_errors::Result<()>,
    ) -> shared_errors::Result<()> {
        operation()
    }

    fn cancel_handle(&self) -> git_engine::CloneCancelHandle {
        git_engine::CloneCancelHandle::new()
    }
}
