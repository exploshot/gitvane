use gitvane_gpui::copy;
use gitvane_gpui::element_ids::DATA_FOLDER_TRY_AGAIN_ID;
use gitvane_gpui::views::DataFolderNotice;
use gpui::{Modifiers, TestAppContext, VisualTestContext};
use shared_errors::Error;
use workspace_runtime::data_folder::{
    DATA_FOLDER_MINIMUM_FREE_BYTES, DataFolderFault, DataFolderState, classify_data_folder,
};

use crate::support;

const HEALTHY: DataFolderState =
    DataFolderState { writable: true, free_bytes: Some(DATA_FOLDER_MINIMUM_FREE_BYTES) };

#[test]
fn a_full_a_read_only_and_a_newer_data_folder_each_give_their_text() {
    let failed =
        Error::Store { operation: "open", table: "engine".to_owned(), detail: String::new() };
    let newer = Error::Migration { version_found: 2, version_expected: 1 };
    let full = DataFolderState { free_bytes: Some(0), ..HEALTHY };
    let read_only = DataFolderState { writable: false, ..HEALTHY };
    let texts =
        |error: &Error, state| classify_data_folder(error, state).map(copy::data_folder_texts);
    assert_eq!(
        texts(&failed, full),
        Some((copy::DATA_FOLDER_FULL_REASON.as_str(), copy::DATA_FOLDER_FULL_ADVICE.as_str()))
    );
    assert_eq!(
        texts(&failed, read_only),
        Some((
            copy::DATA_FOLDER_READ_ONLY_REASON.as_str(),
            copy::DATA_FOLDER_READ_ONLY_ADVICE.as_str()
        ))
    );
    assert_eq!(
        texts(&newer, HEALTHY),
        Some((copy::DATA_FOLDER_NEWER_REASON.as_str(), copy::DATA_FOLDER_NEWER_ADVICE.as_str()))
    );
    assert_eq!(texts(&failed, HEALTHY), None);
}

fn try_again(window: &mut VisualTestContext) {
    support::redraw(window);
    let button = support::bounds(window, DATA_FOLDER_TRY_AGAIN_ID.to_owned()).expect("button");
    window.simulate_click(button.center(), Modifiers::default());
    window.run_until_parked();
}

#[gpui::test]
fn try_again_restarts_only_once_the_data_folder_opens(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let root = tempfile::tempdir().expect("temporary directory");
    let folder = root.path().join("data");
    std::fs::write(&folder, b"in the way").expect("blocking file");
    let mut restart = cx.expect_restart();
    let shown = folder.clone();
    let (_, window) =
        cx.add_window_view(move |_, _| DataFolderNotice::new(shown, DataFolderFault::ReadOnly));
    try_again(window);
    assert!(matches!(restart.try_recv(), Ok(None)));
    std::fs::remove_file(&folder).expect("cause removed");
    try_again(window);
    assert!(matches!(restart.try_recv(), Ok(Some(_))));
}
