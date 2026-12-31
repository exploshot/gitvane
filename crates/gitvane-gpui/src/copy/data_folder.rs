use super::{
    DATA_FOLDER_FULL_ADVICE, DATA_FOLDER_FULL_REASON, DATA_FOLDER_NEWER_ADVICE,
    DATA_FOLDER_NEWER_REASON, DATA_FOLDER_READ_ONLY_ADVICE, DATA_FOLDER_READ_ONLY_REASON,
};

use workspace_runtime::data_folder::DataFolderFault;

pub fn data_folder_texts(fault: DataFolderFault) -> (&'static str, &'static str) {
    match fault {
        DataFolderFault::Full => {
            (DATA_FOLDER_FULL_REASON.as_str(), DATA_FOLDER_FULL_ADVICE.as_str())
        }
        DataFolderFault::ReadOnly => {
            (DATA_FOLDER_READ_ONLY_REASON.as_str(), DATA_FOLDER_READ_ONLY_ADVICE.as_str())
        }
        DataFolderFault::Newer => {
            (DATA_FOLDER_NEWER_REASON.as_str(), DATA_FOLDER_NEWER_ADVICE.as_str())
        }
    }
}
