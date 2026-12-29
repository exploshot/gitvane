use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use shared_types::{DiffFile, DiffSide};

use crate::model::thread_anchor::{block_rows, estimated_rows};
use crate::model::{
    DiffLayout, DiffRow, ReviewThread, ThreadAnchor, ThreadDisplay, ThreadSlot, ThreadUi,
};
use crate::theme;

#[derive(Debug, PartialEq, Eq)]
pub struct ThreadBlock {
    pub id: usize,
    pub thread: Arc<ReviewThread>,
    pub open: bool,
    pub grouped: bool,
    pub rows: usize,
    pub truncated: bool,
    pub view: ThreadDisplay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadColumn {
    Full,
    Old,
    New,
}

impl ThreadBlock {
    pub fn column(&self, layout: DiffLayout) -> ThreadColumn {
        let slot = self.thread.anchor.as_ref().map(|anchor| &anchor.slot);
        if self.grouped {
            return ThreadColumn::Full;
        }
        match (layout, slot) {
            (DiffLayout::Split, Some(ThreadSlot::Line { side: DiffSide::Old, .. })) => {
                ThreadColumn::Old
            }
            (DiffLayout::Split, Some(ThreadSlot::Line { side: DiffSide::New, .. })) => {
                ThreadColumn::New
            }
            _ => ThreadColumn::Full,
        }
    }
}

pub type LineKey = (usize, bool, u32);

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Spot {
    Top(usize),
    Row(usize),
    Outdated(usize),
}

type Placement = HashMap<Spot, Vec<Arc<ThreadBlock>>>;

fn line_index(rows: &[DiffRow], files: &[Arc<DiffFile>]) -> HashMap<LineKey, usize> {
    let mut index = HashMap::new();
    for (position, row) in rows.iter().enumerate() {
        let (old, new) = match row {
            DiffRow::Unified(view) => (Some(view), Some(view)),
            DiffRow::Split { old, new } => (old.as_ref(), new.as_ref()),
            _ => continue,
        };
        let source = |view: &&crate::model::DiffLineView| {
            files.get(view.file).is_some_and(|file| file.has_provider_line_numbers())
        };
        let old = old.filter(source).and_then(|view| Some((view.file, true, view.old_lineno?)));
        let new = new.filter(source).and_then(|view| Some((view.file, false, view.new_lineno?)));
        for key in [old, new].into_iter().flatten() {
            index.entry(key).or_insert(position);
        }
    }
    index
}

pub(super) fn file_path(file: &DiffFile) -> Option<&str> {
    file.new_path.as_deref().or(file.old_path.as_deref())
}

fn block(
    id: usize,
    thread: &Arc<ReviewThread>,
    grouped: bool,
    wrap_chars: usize,
    ui: &ThreadUi,
) -> Arc<ThreadBlock> {
    let open = ui.is_open(thread, id);
    let view = ui.view(id, thread);
    let estimated = estimated_rows(thread, grouped, open, wrap_chars, &view);
    Arc::new(ThreadBlock {
        id,
        thread: Arc::clone(thread),
        open,
        grouped,
        rows: block_rows(estimated),
        truncated: estimated > block_rows(estimated),
        view,
    })
}

pub fn card_thread_block(id: usize, thread: &Arc<ReviewThread>, ui: &ThreadUi) -> Arc<ThreadBlock> {
    block(id, thread, false, theme::INLINE_THREAD_CARD_WRAP_CHARS, ui)
}

fn file_of(files: &[Arc<DiffFile>], anchor: &ThreadAnchor) -> Option<usize> {
    files.iter().position(|file| file_path(file) == Some(anchor.path.as_str()))
}

fn spot_of(
    index: &HashMap<LineKey, usize>,
    files: &[Arc<DiffFile>],
    anchor: &ThreadAnchor,
) -> Option<Spot> {
    let file = file_of(files, anchor)?;
    let spot = match anchor.slot {
        ThreadSlot::File => Spot::Top(file),
        ThreadSlot::Outdated => Spot::Outdated(file),
        ThreadSlot::Line { side, line, .. } => {
            match index.get(&(file, side == DiffSide::Old, line)) {
                Some(row) => Spot::Row(*row),
                None if files[file].has_provider_line_numbers() => Spot::Outdated(file),
                None => Spot::Top(file),
            }
        }
    };
    Some(spot)
}

pub fn marked_lines<'a>(
    rows: &[DiffRow],
    files: &[Arc<DiffFile>],
    marks: impl Iterator<Item = &'a ThreadAnchor>,
) -> HashSet<LineKey> {
    let index = line_index(rows, files);
    let ranges: Vec<_> = marks
        .filter_map(|anchor| match (file_of(files, anchor), anchor.slot) {
            (Some(file), ThreadSlot::Line { side, first, line }) => {
                Some((file, side == DiffSide::Old, first..=line))
            }
            _ => None,
        })
        .collect();
    index
        .into_keys()
        .filter(|(file, old, number)| {
            ranges.iter().any(|(mark_file, mark_old, span)| {
                mark_file == file && mark_old == old && span.contains(number)
            })
        })
        .collect()
}

fn place_threads(
    rows: &[DiffRow],
    files: &[Arc<DiffFile>],
    threads: &[Arc<ReviewThread>],
    ui: &ThreadUi,
) -> Placement {
    let index = line_index(rows, files);
    let tabled: HashSet<usize> = rows
        .iter()
        .filter_map(|row| match row {
            DiffRow::Table { file, .. } => Some(*file),
            _ => None,
        })
        .collect();
    let mut placement = Placement::new();
    for (id, thread) in threads.iter().enumerate() {
        let Some(anchor) = &thread.anchor else {
            continue;
        };
        if file_of(files, anchor).is_some_and(|file| tabled.contains(&file)) {
            continue;
        }
        let Some(spot) = spot_of(&index, files, anchor) else {
            continue;
        };
        let grouped = matches!(
            (spot, anchor.slot),
            (Spot::Outdated(_), _) | (Spot::Top(_), ThreadSlot::Line { .. })
        );
        let placed = block(id, thread, grouped, theme::INLINE_THREAD_WRAP_CHARS, ui);
        placement.entry(spot).or_default().push(placed);
    }
    placement
}

fn push_block(rows: &mut Vec<DiffRow>, block: &Arc<ThreadBlock>) {
    rows.extend((0..block.rows).map(|slice| DiffRow::Thread { slice, block: Arc::clone(block) }));
}

fn push_file_group(rows: &mut Vec<DiffRow>, placement: &Placement, file: usize) {
    for block in placement.get(&Spot::Top(file)).into_iter().flatten() {
        push_block(rows, block);
    }
    if let Some(grouped) = placement.get(&Spot::Outdated(file)) {
        rows.push(DiffRow::OutdatedHeading { count: grouped.len() });
        for block in grouped {
            push_block(rows, block);
        }
    }
}

fn push_composer(rows: &mut Vec<DiffRow>) {
    rows.extend((0..theme::DIFF_COMPOSER_ROWS).map(|slice| DiffRow::Composer { slice }));
}

pub fn weave_threads(
    rows: Vec<DiffRow>,
    files: &[Arc<DiffFile>],
    threads: &[Arc<ReviewThread>],
    ui: &ThreadUi,
    composer: Option<&ThreadAnchor>,
) -> Vec<DiffRow> {
    if threads.is_empty() && composer.is_none() {
        return rows;
    }
    let placement = place_threads(&rows, files, threads, ui);
    let composer_spot = composer
        .and_then(|anchor| spot_of(&line_index(&rows, files), files, anchor))
        .map(|spot| match spot {
            Spot::Outdated(file) => Spot::Top(file),
            other => other,
        });
    let mut woven = Vec::with_capacity(rows.len());
    let mut file = 0;
    for (position, row) in rows.into_iter().enumerate() {
        let starts_file = matches!(row, DiffRow::File(_));
        woven.push(row);
        if starts_file {
            push_file_group(&mut woven, &placement, file);
            if composer_spot == Some(Spot::Top(file)) {
                push_composer(&mut woven);
            }
            file += 1;
        }
        for block in placement.get(&Spot::Row(position)).into_iter().flatten() {
            push_block(&mut woven, block);
        }
        if composer_spot == Some(Spot::Row(position)) {
            push_composer(&mut woven);
        }
    }
    woven
}
