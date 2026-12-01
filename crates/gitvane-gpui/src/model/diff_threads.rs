use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use shared_types::{DiffFile, DiffSide};

use crate::model::thread_anchor::{block_rows, estimated_rows, is_open};
use crate::model::{DiffRow, ReviewThread, ThreadSlot};

#[derive(Debug, PartialEq, Eq)]
pub struct ThreadBlock {
    pub id: usize,
    pub thread: ReviewThread,
    pub open: bool,
    pub grouped: bool,
    pub rows: usize,
    pub truncated: bool,
}

#[derive(Default)]
struct LineIndex {
    old: HashMap<(usize, u32), usize>,
    new: HashMap<(usize, u32), usize>,
}

impl LineIndex {
    fn of(rows: &[DiffRow]) -> Self {
        let mut index = Self::default();
        for (position, row) in rows.iter().enumerate() {
            let (old, new) = match row {
                DiffRow::Unified(view) => (Some(view), Some(view)),
                DiffRow::Split { old, new } => (old.as_ref(), new.as_ref()),
                _ => continue,
            };
            let old = old.and_then(|view| Some((view.file, view.old_lineno?)));
            let new = new.and_then(|view| Some((view.file, view.new_lineno?)));
            if let Some(key) = old {
                index.old.entry(key).or_insert(position);
            }
            if let Some(key) = new {
                index.new.entry(key).or_insert(position);
            }
        }
        index
    }

    fn row_of(&self, file: usize, side: DiffSide, line: u32) -> Option<usize> {
        let lines = match side {
            DiffSide::Old => &self.old,
            DiffSide::New => &self.new,
        };
        lines.get(&(file, line)).copied()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Target {
    Top,
    Row(usize),
    Outdated,
}

#[derive(Default)]
struct Placement {
    inline: HashMap<usize, Vec<Arc<ThreadBlock>>>,
    top: HashMap<usize, Vec<Arc<ThreadBlock>>>,
    outdated: HashMap<usize, Vec<Arc<ThreadBlock>>>,
}

fn file_path(file: &DiffFile) -> Option<&str> {
    file.new_path.as_deref().or(file.old_path.as_deref())
}

fn block(
    id: usize,
    thread: &ReviewThread,
    grouped: bool,
    flipped: &BTreeSet<usize>,
) -> Arc<ThreadBlock> {
    let open = is_open(thread, id, flipped);
    let estimated = estimated_rows(thread, grouped, open);
    Arc::new(ThreadBlock {
        id,
        thread: thread.clone(),
        open,
        grouped,
        rows: block_rows(estimated),
        truncated: estimated > block_rows(estimated),
    })
}

pub fn card_thread_block(
    id: usize,
    thread: &ReviewThread,
    flipped: &BTreeSet<usize>,
) -> Arc<ThreadBlock> {
    let open = is_open(thread, id, flipped);
    Arc::new(ThreadBlock {
        id,
        thread: thread.clone(),
        open,
        grouped: false,
        rows: estimated_rows(thread, false, open),
        truncated: false,
    })
}

impl Placement {
    fn of(
        rows: &[DiffRow],
        files: &[DiffFile],
        threads: &[ReviewThread],
        flipped: &BTreeSet<usize>,
    ) -> Self {
        let index = LineIndex::of(rows);
        let mut placement = Self::default();
        for (id, thread) in threads.iter().enumerate() {
            let Some(anchor) = &thread.anchor else {
                continue;
            };
            let Some(file) =
                files.iter().position(|file| file_path(file) == Some(anchor.path.as_str()))
            else {
                continue;
            };
            let target = match anchor.slot {
                ThreadSlot::File => Target::Top,
                ThreadSlot::Outdated => Target::Outdated,
                ThreadSlot::Line { side, line, .. } => match index.row_of(file, side, line) {
                    Some(row) => Target::Row(row),
                    None => Target::Outdated,
                },
            };
            let grouped = target == Target::Outdated;
            let placed = block(id, thread, grouped, flipped);
            match target {
                Target::Top => placement.top.entry(file).or_default().push(placed),
                Target::Row(row) => placement.inline.entry(row).or_default().push(placed),
                Target::Outdated => placement.outdated.entry(file).or_default().push(placed),
            }
        }
        placement
    }
}

fn push_block(rows: &mut Vec<DiffRow>, block: &Arc<ThreadBlock>) {
    rows.extend((0..block.rows).map(|slice| DiffRow::Thread { slice, block: Arc::clone(block) }));
}

fn push_file_group(rows: &mut Vec<DiffRow>, placement: &Placement, file: usize) {
    for block in placement.top.get(&file).into_iter().flatten() {
        push_block(rows, block);
    }
    if let Some(grouped) = placement.outdated.get(&file) {
        rows.push(DiffRow::OutdatedHeading { count: grouped.len() });
        for block in grouped {
            push_block(rows, block);
        }
    }
}

pub fn weave_threads(
    rows: Vec<DiffRow>,
    files: &[DiffFile],
    threads: &[ReviewThread],
    flipped: &BTreeSet<usize>,
) -> Vec<DiffRow> {
    if threads.is_empty() {
        return rows;
    }
    let placement = Placement::of(&rows, files, threads, flipped);
    let mut woven = Vec::with_capacity(rows.len());
    let mut file = 0;
    for (position, row) in rows.into_iter().enumerate() {
        let starts_file = matches!(row, DiffRow::File(_));
        woven.push(row);
        if starts_file {
            push_file_group(&mut woven, &placement, file);
            file += 1;
        }
        for block in placement.inline.get(&position).into_iter().flatten() {
            push_block(&mut woven, block);
        }
    }
    woven
}
