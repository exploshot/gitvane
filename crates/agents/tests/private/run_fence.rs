use agents::RunStartFence;

pub struct AllowRunStartFence;

impl RunStartFence for AllowRunStartFence {
    fn publish(
        &self,
        operation: &mut dyn FnMut() -> shared_errors::Result<()>,
    ) -> shared_errors::Result<()> {
        operation()
    }
}
