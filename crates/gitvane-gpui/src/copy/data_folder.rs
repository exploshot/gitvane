use workspace_runtime::data_folder::DataFolderFault;

pub const DATA_FOLDER_TITLE: &str = "GitVane cannot start";
pub const DATA_FOLDER_OPEN: &str = "Open folder";
pub const DATA_FOLDER_TRY_AGAIN: &str = "Try again";
pub const DATA_FOLDER_FULL_REASON: &str = "The disk with your GitVane data is full.";
pub const DATA_FOLDER_FULL_ADVICE: &str = "Free some space, then choose Try again.";
pub const DATA_FOLDER_READ_ONLY_REASON: &str = "GitVane cannot write to its data folder.";
pub const DATA_FOLDER_READ_ONLY_ADVICE: &str =
    "Open the folder and allow yourself to write to it, then choose Try again.";
pub const DATA_FOLDER_NEWER_REASON: &str = "A newer version of GitVane saved your data.";
pub const DATA_FOLDER_NEWER_ADVICE: &str = "Update GitVane. Your data stays as it is.";

pub fn data_folder_texts(fault: DataFolderFault) -> (&'static str, &'static str) {
    match fault {
        DataFolderFault::Full => (DATA_FOLDER_FULL_REASON, DATA_FOLDER_FULL_ADVICE),
        DataFolderFault::ReadOnly => (DATA_FOLDER_READ_ONLY_REASON, DATA_FOLDER_READ_ONLY_ADVICE),
        DataFolderFault::Newer => (DATA_FOLDER_NEWER_REASON, DATA_FOLDER_NEWER_ADVICE),
    }
}
