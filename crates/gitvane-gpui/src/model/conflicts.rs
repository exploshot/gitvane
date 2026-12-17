use std::ops::Range;
use std::path::PathBuf;

use shared_types::{
    BranchIntegrationSession, ConflictBlob, ConflictResolution, ConflictResolutionChoice,
    DiffLineOrigin, MergeConflict,
};

use super::diff_syntax::{Emphasis, SyntaxLanguage, syntax_language, text_emphases};
use super::operations::OperationRefusal;

const LINE_BREAK: char = '\n';

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictSide {
    Ours,
    Theirs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictCase {
    BothModified,
    AddAdd,
    ModifyDelete,
    DeleteModify,
}

impl ConflictCase {
    fn of(conflict: &MergeConflict) -> Self {
        match (&conflict.ours, &conflict.theirs, &conflict.ancestor) {
            (None, _, _) => Self::DeleteModify,
            (_, None, _) => Self::ModifyDelete,
            (_, _, None) => Self::AddAdd,
            _ => Self::BothModified,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConflictScope {
    Repository,
    Worktree(PathBuf),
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
    pub emphasis: Emphasis,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictFile {
    pub path: String,
    pub ancestor: PaneText,
    pub ours: PaneText,
    pub theirs: PaneText,
    pub choice: Option<ConflictSide>,
    pub editor: Option<ResultEditor>,
    pub case: ConflictCase,
    pub ancestor_present: bool,
    hunk: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultEditor {
    base: Vec<String>,
    ranges: Vec<Range<usize>>,
    theirs: Vec<Vec<String>>,
    picks: Vec<Option<ConflictSide>>,
    edited: Option<String>,
}

fn lines_of(bytes: &[u8]) -> Option<Vec<String>> {
    let text = std::str::from_utf8(bytes).ok()?;
    Some(text.split_inclusive(LINE_BREAK).map(str::to_owned).collect())
}

impl ResultEditor {
    fn new(conflict: &MergeConflict) -> Option<Self> {
        let editor = conflict.editor.as_ref()?;
        let base = lines_of(&editor.content)?;
        let ranges: Vec<Range<usize>> =
            editor.hunks.iter().map(|hunk| hunk.start_line..hunk.end_line).collect();
        if ranges.len() != conflict.hunks.len()
            || ranges.iter().any(|range| range.start > range.end || range.end > base.len())
            || ranges
                .windows(2)
                .any(|pair| matches!(pair, [previous, next] if next.start < previous.end))
        {
            return None;
        }
        let theirs =
            conflict.hunks.iter().map(|hunk| lines_of(&hunk.theirs)).collect::<Option<Vec<_>>>()?;
        Some(Self { picks: vec![None; ranges.len()], base, ranges, theirs, edited: None })
    }

    fn composed(&self) -> String {
        let mut text = String::new();
        let mut next = 0;
        for ((range, theirs), pick) in self.ranges.iter().zip(&self.theirs).zip(&self.picks) {
            self.base[next..range.start].iter().for_each(|line| text.push_str(line));
            match pick {
                Some(ConflictSide::Theirs) => theirs.iter().for_each(|line| text.push_str(line)),
                _ => self.base[range.clone()].iter().for_each(|line| text.push_str(line)),
            }
            next = range.end;
        }
        self.base[next..].iter().for_each(|line| text.push_str(line));
        text
    }

    pub fn text(&self) -> String {
        match &self.edited {
            Some(text) => text.clone(),
            None => self.composed(),
        }
    }

    pub fn hunk_state(&self, index: usize) -> Option<HunkState> {
        let pick = self.picks.get(index)?;
        Some(match (&self.edited, pick) {
            (Some(_), _) => HunkState::Edited,
            (None, Some(ConflictSide::Ours)) => HunkState::Ours,
            (None, Some(ConflictSide::Theirs)) => HunkState::Theirs,
            (None, None) => HunkState::Unresolved,
        })
    }

    pub fn hunks(&self) -> usize {
        self.picks.len()
    }

    fn settled(&self) -> bool {
        self.edited.is_some() || (!self.picks.is_empty() && self.picks.iter().all(Option::is_some))
    }

    fn cursor_after(&self, resolved: usize) -> usize {
        let total = self.picks.len();
        (1..total).rev().map(|offset| (resolved + offset) % total).fold(
            resolved,
            |target, index| {
                if matches!(self.picks.get(index), Some(None)) { index } else { target }
            },
        )
    }

    fn pick(&mut self, hunk: usize, side: ConflictSide) -> bool {
        let Some(slot) = self.picks.get_mut(hunk) else {
            return false;
        };
        *slot = Some(side);
        self.edited = None;
        true
    }

    fn pick_all(&mut self, side: ConflictSide) {
        self.picks.iter_mut().for_each(|slot| *slot = Some(side));
        self.edited = None;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HunkState {
    Unresolved,
    Ours,
    Theirs,
    Edited,
}

impl ConflictFile {
    pub fn result(&self) -> Option<&PaneText> {
        self.choice.map(|side| match side {
            ConflictSide::Ours => &self.ours,
            ConflictSide::Theirs => &self.theirs,
        })
    }

    pub fn hunk_cursor(&self) -> usize {
        self.hunk
    }

    pub fn hunk_position(&self) -> Option<(usize, usize)> {
        let total = self.editor.as_ref()?.hunks();
        (total > 0).then_some((self.hunk + 1, total))
    }

    pub fn is_resolved(&self) -> bool {
        self.choice.is_some() || self.editor.as_ref().is_some_and(ResultEditor::settled)
    }

    fn resolution(&self) -> Option<ConflictResolutionChoice> {
        match (self.choice, &self.editor) {
            (Some(ConflictSide::Ours), _) => Some(ConflictResolutionChoice::Ours),
            (Some(ConflictSide::Theirs), _) => Some(ConflictResolutionChoice::Theirs),
            (None, Some(editor)) if editor.settled() => {
                Some(ConflictResolutionChoice::Merged { content: editor.text().into_bytes() })
            }
            (None, _) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictsModel {
    scope: ConflictScope,
    files: Vec<ConflictFile>,
    selected: usize,
    ancestor_shown: bool,
}

fn pane(
    language: Option<SyntaxLanguage>,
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
        .zip(text_emphases(language, text.lines()))
        .enumerate()
        .map(|(index, (line, emphasis))| PaneLine {
            number: u32::try_from(index + 1).ok(),
            origin: if ranges.iter().any(|(start, end)| (*start..*end).contains(&index)) {
                marked
            } else {
                DiffLineOrigin::Context
            },
            text: line.to_owned(),
            emphasis,
        })
        .collect();
    PaneText::Lines(lines)
}

fn file(conflict: &MergeConflict) -> ConflictFile {
    let language = syntax_language(&conflict.path);
    let ours: Vec<(usize, usize)> =
        conflict.hunks.iter().map(|hunk| (hunk.ours_start, hunk.ours_end)).collect();
    let theirs: Vec<(usize, usize)> =
        conflict.hunks.iter().map(|hunk| (hunk.theirs_start, hunk.theirs_end)).collect();
    ConflictFile {
        path: conflict.path.clone(),
        ancestor: pane(language, conflict.ancestor.as_ref(), &[], DiffLineOrigin::Context),
        ours: pane(language, conflict.ours.as_ref(), &ours, DiffLineOrigin::Deletion),
        theirs: pane(language, conflict.theirs.as_ref(), &theirs, DiffLineOrigin::Addition),
        choice: None,
        editor: ResultEditor::new(conflict),
        case: ConflictCase::of(conflict),
        ancestor_present: conflict.ancestor.is_some(),
        hunk: 0,
    }
}

impl ConflictsModel {
    pub fn new(scope: ConflictScope, conflicts: &[MergeConflict]) -> Self {
        Self {
            scope,
            files: conflicts.iter().map(file).collect(),
            selected: 0,
            ancestor_shown: false,
        }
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
                if let Some(editor) = file.editor.as_mut() {
                    editor.pick_all(side);
                }
                true
            }
            None => false,
        }
    }

    pub fn choose_hunk(&mut self, hunk: usize, side: ConflictSide) -> bool {
        let Some(file) = self.files.get_mut(self.selected) else {
            return false;
        };
        let Some(editor) = file.editor.as_mut() else {
            return false;
        };
        let known = editor.pick(hunk, side);
        if known {
            file.choice = None;
            file.hunk = editor.cursor_after(hunk);
        }
        known
    }

    pub fn edit_result(&mut self, text: String) -> bool {
        let Some(file) = self.files.get_mut(self.selected) else {
            return false;
        };
        let Some(editor) = file.editor.as_mut() else {
            return false;
        };
        if editor.text() != text {
            editor.edited = Some(text);
            file.choice = None;
        }
        true
    }

    pub fn step_hunk(&mut self, forward: bool) -> bool {
        let Some(file) = self.files.get_mut(self.selected) else {
            return false;
        };
        let Some((_, total)) = file.hunk_position() else {
            return false;
        };
        let target = if forward { file.hunk.checked_add(1) } else { file.hunk.checked_sub(1) };
        match target {
            Some(index) if index < total => {
                file.hunk = index;
                true
            }
            _ => false,
        }
    }

    pub fn toggle_ancestor(&mut self) {
        self.ancestor_shown = !self.ancestor_shown;
    }

    pub fn ancestor_shown(&self) -> bool {
        self.ancestor_shown
    }

    pub fn resolved(&self) -> usize {
        self.files.iter().filter(|file| file.is_resolved()).count()
    }

    pub fn resolutions(&self) -> Result<Vec<ConflictResolution>, OperationRefusal> {
        if self.files.is_empty() || self.resolved() != self.files.len() {
            return Err(OperationRefusal::Unresolved);
        }
        Ok(self
            .files
            .iter()
            .filter_map(|file| {
                file.resolution()
                    .map(|choice| ConflictResolution { path: file.path.clone(), choice })
            })
            .collect())
    }
}
