use std::ops::Range;
use std::path::PathBuf;

use shared_types::{
    BranchIntegrationSession, ConflictBlob, ConflictResolution, ConflictResolutionChoice,
    DiffLineOrigin, MergeConflict,
};

use super::diff_syntax::{Emphasis, SyntaxLanguage, syntax_language, text_emphases};
use super::operations::OperationRefusal;
use crate::copy;
use crate::theme::CONFLICT_HISTORY_LIMIT;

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
    ours_label: Option<String>,
    theirs_label: Option<String>,
    hunk: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineSelection {
    pub ours: Vec<bool>,
    pub theirs: Vec<bool>,
}

impl LineSelection {
    fn new(ours_len: usize, theirs_len: usize) -> Self {
        Self { ours: vec![false; ours_len], theirs: vec![false; theirs_len] }
    }

    fn is_empty(&self) -> bool {
        self.ours.iter().chain(&self.theirs).all(|picked| !picked)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HunkChoice {
    Side(ConflictSide),
    Both(ConflictSide),
    Neither,
    Lines(LineSelection),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultEditor {
    base: Vec<String>,
    ranges: Vec<Range<usize>>,
    theirs: Vec<Vec<String>>,
    picks: Vec<Option<HunkChoice>>,
    edited: Option<String>,
}

fn lines_of(bytes: &[u8]) -> Option<Vec<String>> {
    let text = std::str::from_utf8(bytes).ok()?;
    Some(text.split_inclusive(LINE_BREAK).map(str::to_owned).collect())
}

fn append_lines(text: &mut String, lines: &[String]) {
    if lines.is_empty() {
        return;
    }
    if !text.is_empty() && !text.ends_with(LINE_BREAK) {
        text.push(LINE_BREAK);
    }
    lines.iter().for_each(|line| text.push_str(line));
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

    fn ours_lines(&self, hunk: usize) -> &[String] {
        match self.ranges.get(hunk).and_then(|range| self.base.get(range.start..range.end)) {
            Some(lines) => lines,
            None => &[],
        }
    }

    fn theirs_lines(&self, hunk: usize) -> &[String] {
        match self.theirs.get(hunk) {
            Some(lines) => lines,
            None => &[],
        }
    }

    pub fn lines(&self, hunk: usize) -> (&[String], &[String]) {
        (self.ours_lines(hunk), self.theirs_lines(hunk))
    }

    pub fn line_selection(&self, hunk: usize) -> Option<&LineSelection> {
        match self.picks.get(hunk) {
            Some(Some(HunkChoice::Lines(selection))) => Some(selection),
            _ => None,
        }
    }

    fn composed(&self) -> String {
        let mut text = String::new();
        let mut next = 0;
        for (index, (range, pick)) in self.ranges.iter().zip(&self.picks).enumerate() {
            append_lines(&mut text, &self.base[next..range.start]);
            let ours = self.ours_lines(index);
            let theirs = self.theirs_lines(index);
            match pick {
                None | Some(HunkChoice::Side(ConflictSide::Ours)) => append_lines(&mut text, ours),
                Some(HunkChoice::Side(ConflictSide::Theirs)) => append_lines(&mut text, theirs),
                Some(HunkChoice::Both(ConflictSide::Ours)) => {
                    append_lines(&mut text, ours);
                    append_lines(&mut text, theirs);
                }
                Some(HunkChoice::Both(ConflictSide::Theirs)) => {
                    append_lines(&mut text, theirs);
                    append_lines(&mut text, ours);
                }
                Some(HunkChoice::Neither) => {}
                Some(HunkChoice::Lines(selection)) => {
                    for (line, picked) in ours.iter().zip(&selection.ours) {
                        if *picked {
                            append_lines(&mut text, std::slice::from_ref(line));
                        }
                    }
                    for (line, picked) in theirs.iter().zip(&selection.theirs) {
                        if *picked {
                            append_lines(&mut text, std::slice::from_ref(line));
                        }
                    }
                }
            }
            next = range.end;
        }
        append_lines(&mut text, &self.base[next..]);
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
            (None, None) => HunkState::Unresolved,
            (None, Some(HunkChoice::Side(ConflictSide::Ours))) => HunkState::Ours,
            (None, Some(HunkChoice::Side(ConflictSide::Theirs))) => HunkState::Theirs,
            (None, Some(HunkChoice::Both(_))) => HunkState::Both,
            (None, Some(HunkChoice::Neither)) => HunkState::Neither,
            (None, Some(HunkChoice::Lines(selection))) => {
                if selection.is_empty() {
                    HunkState::Neither
                } else {
                    HunkState::Lines
                }
            }
        })
    }

    pub fn hunks(&self) -> usize {
        self.picks.len()
    }

    fn any_pick(&self) -> bool {
        self.picks.iter().any(Option::is_some)
    }

    fn settled(&self) -> bool {
        self.edited.is_some() || (!self.picks.is_empty() && self.picks.iter().all(Option::is_some))
    }

    fn first_unresolved(&self) -> Option<usize> {
        (0..self.picks.len()).find(|&index| self.picks[index].is_none())
    }

    fn next_unresolved_after(&self, cursor: usize) -> Option<usize> {
        (cursor + 1..self.picks.len()).find(|&index| self.picks[index].is_none())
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

    fn set_pick(&mut self, hunk: usize, choice: HunkChoice) -> bool {
        let Some(slot) = self.picks.get_mut(hunk) else {
            return false;
        };
        *slot = Some(choice);
        self.edited = None;
        true
    }

    fn toggle_line(&mut self, hunk: usize, side: ConflictSide, line: usize) -> bool {
        let ours_len = self.ours_lines(hunk).len();
        let theirs_len = self.theirs_lines(hunk).len();
        let Some(slot) = self.picks.get_mut(hunk) else {
            return false;
        };
        let mut selection = match slot.take() {
            Some(HunkChoice::Lines(selection)) => selection,
            Some(HunkChoice::Side(ConflictSide::Ours)) => {
                let mut selection = LineSelection::new(ours_len, theirs_len);
                selection.ours.iter_mut().for_each(|picked| *picked = true);
                selection
            }
            Some(HunkChoice::Side(ConflictSide::Theirs)) => {
                let mut selection = LineSelection::new(ours_len, theirs_len);
                selection.theirs.iter_mut().for_each(|picked| *picked = true);
                selection
            }
            Some(HunkChoice::Both(_)) => {
                LineSelection { ours: vec![true; ours_len], theirs: vec![true; theirs_len] }
            }
            Some(HunkChoice::Neither) | None => LineSelection::new(ours_len, theirs_len),
        };
        let picked = match side {
            ConflictSide::Ours => selection.ours.get_mut(line),
            ConflictSide::Theirs => selection.theirs.get_mut(line),
        };
        let known = picked.is_some();
        if let Some(picked) = picked {
            *picked = !*picked;
        }
        *slot = Some(HunkChoice::Lines(selection));
        self.edited = None;
        known
    }

    fn pick_all(&mut self, side: ConflictSide) {
        self.picks.iter_mut().for_each(|slot| *slot = Some(HunkChoice::Side(side)));
        self.edited = None;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HunkState {
    Unresolved,
    Ours,
    Theirs,
    Both,
    Neither,
    Lines,
    Edited,
}

impl ConflictFile {
    pub fn result(&self) -> Option<&PaneText> {
        self.choice.map(|side| match side {
            ConflictSide::Ours => &self.ours,
            ConflictSide::Theirs => &self.theirs,
        })
    }

    pub fn ours_title(&self) -> &str {
        match &self.ours_label {
            Some(label) => label,
            None => copy::CONFLICT_OURS,
        }
    }

    pub fn theirs_title(&self) -> &str {
        match &self.theirs_label {
            Some(label) => label,
            None => copy::CONFLICT_THEIRS,
        }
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

    fn has_choice(&self) -> bool {
        self.choice.is_some()
            || self
                .editor
                .as_ref()
                .is_some_and(|editor| editor.edited.is_some() || editor.any_pick())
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

fn label_of(
    conflict: &MergeConflict,
    label: impl Fn(&shared_types::ConflictHunk) -> &str,
) -> Option<String> {
    conflict
        .hunks
        .iter()
        .map(|hunk| label(hunk).trim())
        .find(|label| !label.is_empty())
        .map(str::to_owned)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ConflictsSnapshot {
    files: Vec<ConflictFile>,
    selected: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictsModel {
    scope: ConflictScope,
    files: Vec<ConflictFile>,
    selected: usize,
    ancestor_shown: bool,
    undo: Vec<ConflictsSnapshot>,
    redo: Vec<ConflictsSnapshot>,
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
        ours_label: label_of(conflict, |hunk| hunk.ours_label.as_str()),
        theirs_label: label_of(conflict, |hunk| hunk.theirs_label.as_str()),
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
            undo: Vec::new(),
            redo: Vec::new(),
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

    pub fn has_choices(&self) -> bool {
        self.files.iter().any(ConflictFile::has_choice)
    }

    fn snapshot(&self) -> ConflictsSnapshot {
        ConflictsSnapshot { files: self.files.clone(), selected: self.selected }
    }

    fn push_undo(&mut self) {
        self.redo.clear();
        self.undo.push(self.snapshot());
        if self.undo.len() > CONFLICT_HISTORY_LIMIT {
            self.undo.remove(0);
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        let Some(previous) = self.undo.pop() else {
            return false;
        };
        self.redo.push(self.snapshot());
        self.files = previous.files;
        self.selected = previous.selected;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else {
            return false;
        };
        self.undo.push(self.snapshot());
        self.files = next.files;
        self.selected = next.selected;
        true
    }

    pub fn choose(&mut self, side: ConflictSide) -> bool {
        if self.files.get(self.selected).is_none() {
            return false;
        }
        self.push_undo();
        let Some(file) = self.files.get_mut(self.selected) else {
            return false;
        };
        file.choice = Some(side);
        if let Some(editor) = file.editor.as_mut() {
            editor.pick_all(side);
        }
        true
    }

    fn mutate_hunk(
        &mut self,
        hunk: usize,
        advance: bool,
        apply: impl FnOnce(&mut ResultEditor) -> bool,
    ) -> bool {
        let has_editor = self.files.get(self.selected).is_some_and(|file| file.editor.is_some());
        if !has_editor {
            return false;
        }
        self.push_undo();
        let Some(file) = self.files.get_mut(self.selected) else {
            return false;
        };
        let Some(editor) = file.editor.as_mut() else {
            return false;
        };
        let known = apply(editor);
        if known {
            file.choice = None;
            if advance {
                file.hunk = editor.cursor_after(hunk);
            }
        }
        known
    }

    pub fn choose_hunk(&mut self, hunk: usize, side: ConflictSide) -> bool {
        self.mutate_hunk(hunk, true, |editor| editor.set_pick(hunk, HunkChoice::Side(side)))
    }

    pub fn choose_hunk_both(&mut self, hunk: usize, first: ConflictSide) -> bool {
        self.mutate_hunk(hunk, true, |editor| editor.set_pick(hunk, HunkChoice::Both(first)))
    }

    pub fn choose_hunk_neither(&mut self, hunk: usize) -> bool {
        self.mutate_hunk(hunk, true, |editor| editor.set_pick(hunk, HunkChoice::Neither))
    }

    pub fn toggle_hunk_line(&mut self, hunk: usize, side: ConflictSide, line: usize) -> bool {
        self.mutate_hunk(hunk, false, |editor| editor.toggle_line(hunk, side, line))
    }

    pub fn select_hunk(&mut self, hunk: usize) -> bool {
        let Some(file) = self.files.get_mut(self.selected) else {
            return false;
        };
        let valid = file.editor.as_ref().is_some_and(|editor| hunk < editor.hunks());
        if valid {
            file.hunk = hunk;
        }
        valid
    }

    pub fn edit_result(&mut self, text: String) -> bool {
        let unchanged = match self.files.get(self.selected).and_then(|file| file.editor.as_ref()) {
            Some(editor) => editor.text() == text,
            None => return false,
        };
        if unchanged {
            return true;
        }
        self.push_undo();
        let Some(file) = self.files.get_mut(self.selected) else {
            return false;
        };
        let Some(editor) = file.editor.as_mut() else {
            return false;
        };
        editor.edited = Some(text);
        file.choice = None;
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

    pub fn next_open(&mut self) -> bool {
        let cursor = match self.files.get(self.selected) {
            Some(file) => file.hunk,
            None => return false,
        };
        if let Some(index) = self
            .files
            .get(self.selected)
            .and_then(|file| file.editor.as_ref())
            .and_then(|editor| editor.next_unresolved_after(cursor))
        {
            self.files[self.selected].hunk = index;
            return true;
        }
        let total = self.files.len();
        if total == 0 {
            return false;
        }
        for offset in 1..=total {
            let index = (self.selected + offset) % total;
            let Some(file) = self.files.get(index) else {
                continue;
            };
            if file.is_resolved() {
                continue;
            }
            let hunk = match file.editor.as_ref().and_then(ResultEditor::first_unresolved) {
                Some(hunk) => hunk,
                None => 0,
            };
            self.selected = index;
            self.files[index].hunk = hunk;
            return true;
        }
        false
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
