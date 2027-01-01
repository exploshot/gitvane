use std::cell::Cell;

use shared_errors::Error;
use shared_types::{DiffFile, DiffFileStats, DiffFileSummary, DiffLine, DiffLineOrigin};

type Checkpoint<'a> = &'a dyn Fn() -> Result<(), Error>;

const LINE_BREAK: u8 = b'\n';
const DIFF_OPERATION: &str = "read_foreign_diff";
const MAX_DIFF_LINE_BYTES: usize = 128 * 1024 * 1024;

pub(crate) struct DiffBudget<'a> {
    checkpoint: Checkpoint<'a>,
    held: Cell<usize>,
}

impl<'a> DiffBudget<'a> {
    pub(crate) fn new(checkpoint: Checkpoint<'a>) -> Self {
        Self { checkpoint, held: Cell::new(0) }
    }

    fn room_for(&self, lines: usize) -> Result<usize, Error> {
        let bytes = lines.saturating_mul(size_of::<DiffLine>()).saturating_add(self.held.get());
        if bytes > MAX_DIFF_LINE_BYTES {
            return Err(Error::OutputLimitExceeded {
                operation: DIFF_OPERATION,
                limit: MAX_DIFF_LINE_BYTES,
            });
        }
        Ok(bytes)
    }

    fn line(&self) -> Result<(), Error> {
        self.held.set(self.room_for(1)?);
        (self.checkpoint)()
    }
}

pub(crate) fn empty_diff_file(summary: DiffFileSummary) -> DiffFile {
    DiffFile {
        context: None,
        context_unavailable_reason: None,
        old_path: summary.old_path,
        new_path: summary.new_path,
        status: summary.status,
        binary: false,
        old_blob: None,
        new_blob: None,
        encoding: None,
        hunks: Vec::new(),
        content_unchanged: false,
    }
}

pub(crate) fn diff_file(
    summary: DiffFileSummary,
    sides: [Option<&[u8]>; 2],
    budget: &DiffBudget<'_>,
) -> Result<DiffFile, Error> {
    let mut file = empty_diff_file(summary);
    file.content_unchanged = sides[0] == sides[1];
    if file.content_unchanged {
        return Ok(file);
    }
    let sides = sides.map(side);
    budget.room_for(sides.into_iter().flatten().filter(|byte| **byte == LINE_BREAK).count())?;
    match engine_shared::text_hunks(sides[0], sides[1], &|| budget.line())? {
        Some(hunks) => file.hunks = hunks,
        None => file.binary = true,
    }
    Ok(file)
}

pub(crate) fn stats_of(
    path: String,
    summary: DiffFileSummary,
    sides: [Option<&[u8]>; 2],
    checkpoint: Checkpoint<'_>,
) -> Result<DiffFileStats, Error> {
    let file = match diff_file(summary, sides, &DiffBudget::new(checkpoint)) {
        Err(error @ Error::OutputLimitExceeded { .. }) => {
            return Ok(DiffFileStats::Unavailable { path, reason: error.to_string() });
        }
        file => file?,
    };
    let count = |origin: DiffLineOrigin| {
        file.hunks.iter().flat_map(|hunk| &hunk.lines).filter(|line| line.origin == origin).count()
            as u32
    };
    let [old_bytes, new_bytes] = sides.map(|content| side(content).len() as u64);
    Ok(DiffFileStats::Ready {
        path,
        additions: count(DiffLineOrigin::Addition),
        deletions: count(DiffLineOrigin::Deletion),
        binary: file.binary,
        old_bytes,
        new_bytes,
    })
}

fn side(content: Option<&[u8]>) -> &[u8] {
    match content {
        Some(content) => content,
        None => &[],
    }
}
