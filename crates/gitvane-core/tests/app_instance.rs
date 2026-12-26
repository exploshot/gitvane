use std::ffi::OsString;

use gitvane_core::app_instance::{ANSWER_BUDGET, HandOver, hand_over, listen};

#[tokio::test]
async fn a_second_start_hands_its_folder_to_the_running_app() {
    let data = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let mut running = listen(data.path()).unwrap();
    let arguments = [OsString::from(folder.path())];
    let request = HandOver::from_arguments(arguments).unwrap();
    let data_dir = data.path().to_path_buf();
    let second = tokio::task::spawn_blocking(move || hand_over(&data_dir, &request, ANSWER_BUDGET));
    let taken = running.recv().await.unwrap().answer().unwrap();
    assert_eq!(taken, HandOver::Folder(folder.path().to_path_buf()));
    second.await.unwrap().unwrap();
}
