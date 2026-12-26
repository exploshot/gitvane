#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorktreeAddRefusal {
    FolderInUse,
    ParentUnavailable,
    PermissionDenied,
    DiskFull,
    ReadOnly,
    VolumeUnavailable,
    Failed(String),
}

pub(crate) fn worktree_add_message(reason: &WorktreeAddRefusal, path: &str) -> String {
    match reason {
        WorktreeAddRefusal::FolderInUse => format!(
            "The folder {path} already exists and is not an empty directory. \
             Use another name, or empty the folder."
        ),
        WorktreeAddRefusal::ParentUnavailable => {
            format!("{path} cannot be created: a folder on the way to it is missing or is a file.")
        }
        WorktreeAddRefusal::PermissionDenied => {
            format!("You have no permission to create the folder {path}.")
        }
        WorktreeAddRefusal::DiskFull => {
            format!("The disk is full, so {path} could not be created.")
        }
        WorktreeAddRefusal::ReadOnly => {
            format!("The disk is read-only, so {path} could not be created.")
        }
        WorktreeAddRefusal::VolumeUnavailable => {
            format!("The disk that should hold {path} is not connected.")
        }
        WorktreeAddRefusal::Failed(detail) => {
            format!("Git could not create a working tree at {path}: {detail}")
        }
    }
}
