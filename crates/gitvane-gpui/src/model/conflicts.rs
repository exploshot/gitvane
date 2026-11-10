use shared_types::{
    BranchIntegrationSession, ConflictBlob, ConflictResolution, ConflictResolutionChoice,
    DiffLineOrigin, MergeConflict,
};

use super::operations::OperationRefusal;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictSide {
    Ours,
    Theirs,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConflictScope {
    Repository,
    Session(Box<BranchIntegrationSession>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaneText {
    Lines(Vec<PaneLine>),
    Binary,
    Absent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneLine {
    pub number: Option<u32>,
    pub origin: DiffLineOrigin,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictFile {
    pub path: String,
    pub ours: PaneText,
    pub theirs: PaneText,
    pub choice: Option<ConflictSide>,
}

impl ConflictFile {
    pub fn result(&self) -> Option<&PaneText> {
        self.choice.map(|side| match side {
            ConflictSide::Ours => &self.ours,
            ConflictSide::Theirs => &self.theirs,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictsModel {
    scope: ConflictScope,
    files: Vec<ConflictFile>,
    selected: usize,
}

fn pane(
    blob: Option<&ConflictBlob>,
    ranges: &[(usize, usize)],
    marked: DiffLineOrigin,
) -> PaneText {
    let Some(blob) = blob else {
        return PaneText::Absent;
    };
    let Ok(text) = std::str::from_utf8(&blob.content) else {
        return PaneText::Binary;
    };
    let lines = text
        .lines()
        .enumerate()
        .map(|(index, line)| PaneLine {
            number: u32::try_from(index + 1).ok(),
            origin: if ranges.iter().any(|(start, end)| (*start..*end).contains(&index)) {
                marked
            } else {
                DiffLineOrigin::Context
            },
            text: line.to_owned(),
        })
        .collect();
    PaneText::Lines(lines)
}

fn file(conflict: &MergeConflict) -> ConflictFile {
    let ours: Vec<(usize, usize)> =
        conflict.hunks.iter().map(|hunk| (hunk.ours_start, hunk.ours_end)).collect();
    let theirs: Vec<(usize, usize)> =
        conflict.hunks.iter().map(|hunk| (hunk.theirs_start, hunk.theirs_end)).collect();
    ConflictFile {
        path: conflict.path.clone(),
        ours: pane(conflict.ours.as_ref(), &ours, DiffLineOrigin::Deletion),
        theirs: pane(conflict.theirs.as_ref(), &theirs, DiffLineOrigin::Addition),
        choice: None,
    }
}

impl ConflictsModel {
    pub fn new(scope: ConflictScope, conflicts: &[MergeConflict]) -> Self {
        Self { scope, files: conflicts.iter().map(file).collect(), selected: 0 }
    }

    pub fn scope(&self) -> &ConflictScope {
        &self.scope
    }

    pub fn files(&self) -> &[ConflictFile] {
        &self.files
    }

    pub fn selected(&self) -> Option<&ConflictFile> {
        self.files.get(self.selected)
    }

    pub fn selected_index(&self) -> usize {
        self.selected
    }

    pub fn select(&mut self, index: usize) -> bool {
        let known = index < self.files.len();
        if known {
            self.selected = index;
        }
        known
    }

    pub fn choose(&mut self, side: ConflictSide) -> bool {
        match self.files.get_mut(self.selected) {
            Some(file) => {
                file.choice = Some(side);
                true
            }
            None => false,
        }
    }

    pub fn resolved(&self) -> usize {
        self.files.iter().filter(|file| file.choice.is_some()).count()
    }

    pub fn resolutions(&self) -> Result<Vec<ConflictResolution>, OperationRefusal> {
        if self.files.is_empty() || self.resolved() != self.files.len() {
            return Err(OperationRefusal::Unresolved);
        }
        Ok(self
            .files
            .iter()
            .filter_map(|file| {
                file.choice.map(|side| ConflictResolution {
                    path: file.path.clone(),
                    choice: match side {
                        ConflictSide::Ours => ConflictResolutionChoice::Ours,
                        ConflictSide::Theirs => ConflictResolutionChoice::Theirs,
                    },
                })
            })
            .collect())
    }
}
