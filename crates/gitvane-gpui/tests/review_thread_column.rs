use std::sync::Arc;

use gitvane_gpui::model::{
    DiffLayout, ReviewThread, ReviewThreadState, ThreadAnchor, ThreadBlock, ThreadColumn,
    ThreadDisplay, ThreadSlot,
};
use shared_types::DiffSide;

fn block(slot: Option<ThreadSlot>) -> ThreadBlock {
    ThreadBlock {
        id: 0,
        thread: Arc::new(ReviewThread {
            id: None,
            root_comment_id: None,
            can_reply: None,
            can_resolve: None,
            state: ReviewThreadState::Unresolved,
            location: "a.rs:3".into(),
            path: Some("a.rs".to_owned()),
            line: Some(3),
            outdated: false,
            anchor: slot.map(|slot| ThreadAnchor { path: "a.rs".to_owned(), slot }),
            hunk: None,
            hunk_emphases: Vec::new(),
            raw_original: None,
            comments: Vec::new(),
        }),
        open: true,
        grouped: false,
        rows: 4,
        truncated: false,
        view: ThreadDisplay::default(),
    }
}

fn line(side: DiffSide) -> Option<ThreadSlot> {
    Some(ThreadSlot::spanning(side, 3, 3))
}

#[test]
fn split_threads_stay_in_their_own_column() {
    assert_eq!(block(line(DiffSide::Old)).column(DiffLayout::Split), ThreadColumn::Old);
    assert_eq!(block(line(DiffSide::New)).column(DiffLayout::Split), ThreadColumn::New);
    assert_eq!(block(Some(ThreadSlot::File)).column(DiffLayout::Split), ThreadColumn::Full);
    assert_eq!(block(line(DiffSide::Old)).column(DiffLayout::Unified), ThreadColumn::Full);
    assert_eq!(block(line(DiffSide::New)).column(DiffLayout::Unified), ThreadColumn::Full);
}
