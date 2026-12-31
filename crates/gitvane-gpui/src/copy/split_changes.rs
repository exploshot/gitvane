use shared_types::split_changes::{SplitBlock, SplitBlockKind};

pub fn split_create(count: usize) -> String {
    super::split_create_count(count)
}

pub fn split_created(count: usize) -> String {
    super::split_created_count(count)
}

pub fn split_block(block: &SplitBlock) -> String {
    let kind = match block.kind {
        SplitBlockKind::Hunk => return super::split_kind_line(block.new_start),
        SplitBlockKind::Binary => super::SPLIT_KIND_BINARY,
        SplitBlockKind::File => super::SPLIT_KIND_FILE,
        SplitBlockKind::Mode => super::SPLIT_KIND_MODE,
        SplitBlockKind::Rename => super::SPLIT_KIND_RENAMED,
        SplitBlockKind::Delete => super::SPLIT_KIND_DELETED,
        SplitBlockKind::Untracked => super::SPLIT_KIND_NEW,
    };
    kind.to_owned()
}

pub fn split_path(block: &SplitBlock) -> String {
    match &block.old_path {
        Some(old) => format!("{old} -> {}", block.path),
        None => block.path.clone(),
    }
}

pub fn split_body(subject: &str) -> String {
    super::split_body_of(subject)
}
