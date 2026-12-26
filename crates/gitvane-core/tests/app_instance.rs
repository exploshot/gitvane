use gitvane_core::app_instance::{claim, listen};
use shared_errors::{AgentBusRejection, Error};

#[tokio::test]
async fn a_second_start_reaches_the_running_app_and_opens_nothing() {
    let data = tempfile::tempdir().unwrap();
    let mut running = listen(data.path()).unwrap();
    let data_dir = data.path().to_path_buf();
    let second = tokio::task::spawn_blocking(move || {
        claim(&data_dir, || {
            Err::<(), _>(Error::AgentBus { reason: AgentBusRejection::GuiOwnerBusy })
        })
    });
    drop(running.recv().await.unwrap());
    running.recv().await.unwrap().answer();
    assert!(second.await.unwrap().unwrap().is_none());
}
