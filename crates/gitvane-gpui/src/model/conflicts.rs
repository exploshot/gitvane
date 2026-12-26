use std::ops::Range;
use std::path::PathBuf;

use shared_errors::Error;
use shared_types::{
    BranchIntegrationOperation, BranchIntegrationSession, ConflictBlob, ConflictHunk,
    ConflictResolution, ConflictResolutionChoice, ConflictSidesOnly, DiffLineOrigin, MergeConflict,
};

use super::diff_syntax::{Emphasis, SyntaxLanguage, syntax_language, text_emphases};
use super::operations::OperationRefusal;
use super::repository::OperationKind;
use crate::copy;
use crate::theme::CONFLICT_HISTORY_LIMIT;

const LINE_BREAK: char = '\n';
pub const KEPT_FOR_REPOSITORY: &str = "repository";
pub const KEPT_FOR_STASH: &str = "stash";
const KEPT_FOR_SESSION: &str = "session";

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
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
    Stash(String),
    Worktree(PathBuf),
    Session(Box<BranchIntegrationSession>),
}

impl ConflictScope {
    pub fn kept_as(&self) -> &'static str {
        match self {
            Self::Repository | Self::Worktree(_) => KEPT_FOR_REPOSITORY,
            Self::Stash(_) => KEPT_FOR_STASH,
            Self::Session(_) => KEPT_FOR_SESSION,
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
struct SideStamp {
    oid: String,
    mode: u32,
}

fn stamp(blob: &Option<ConflictBlob>) -> Option<SideStamp> {
    blob.as_ref().map(|blob| SideStamp { oid: blob.oid.clone(), mode: blob.mode })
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
struct HunkPanes {
    ancestor: PaneText,
    ours: PaneText,
    theirs: PaneText,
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
    workdir_oid: Option<String>,
    sides: [Option<SideStamp>; 3],
    titles: [String; 2],
    hunk: usize,
    hunk_panes: Vec<HunkPanes>,
    pub unverified: bool,
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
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

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub enum HunkChoice {
    Side(ConflictSide),
    Both(ConflictSide),
    Neither,
    Lines(LineSelection),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HunkPick {
    Ours,
    Theirs,
    BothOursFirst,
    BothTheirsFirst,
    Neither,
}

impl HunkPick {
    pub fn into_choice(self) -> HunkChoice {
        match self {
            Self::Ours => HunkChoice::Side(ConflictSide::Ours),
            Self::Theirs => HunkChoice::Side(ConflictSide::Theirs),
            Self::BothOursFirst => HunkChoice::Both(ConflictSide::Ours),
            Self::BothTheirsFirst => HunkChoice::Both(ConflictSide::Theirs),
            Self::Neither => HunkChoice::Neither,
        }
    }
}

fn pick_is_open(pick: &Option<HunkChoice>) -> bool {
    match pick {
        None => true,
        Some(HunkChoice::Lines(selection)) => selection.is_empty(),
        Some(_) => false,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultEditor {
    base: Vec<String>,
    ranges: Vec<Range<usize>>,
    theirs: Vec<Vec<String>>,
    unterminated: [bool; 2],
    picks: Vec<Option<HunkChoice>>,
    edited: Option<HandEdit>,
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
struct HandEdit {
    text: String,
    places: Vec<Option<Range<usize>>>,
}

fn shift(range: &mut Range<usize>, from: usize, to: usize) {
    *range = range.start - from + to..range.end - from + to;
}

fn touches(range: &Range<usize>, changed: &Range<usize>) -> bool {
    if range.is_empty() {
        let inserted_here = changed.is_empty() && changed.start == range.start;
        inserted_here || (changed.start < range.start && range.start < changed.end)
    } else {
        changed.start < range.end && changed.end > range.start
    }
}

fn last_line(text: &str) -> Option<&str> {
    text.split_inclusive(LINE_BREAK).next_back()
}

fn shared_length<'a>(
    before: impl Iterator<Item = &'a str>,
    after: impl Iterator<Item = &'a str>,
) -> usize {
    before.zip(after).take_while(|(old, new)| old == new).map(|(line, _)| line.len()).sum()
}

impl HandEdit {
    fn fits(&self, blocks: usize) -> bool {
        self.places.len() == blocks
            && self
                .places
                .iter()
                .flatten()
                .try_fold(0, |end, place| {
                    (place.start >= end && self.text.get(place.clone()).is_some())
                        .then_some(place.end)
                })
                .is_some()
    }

    fn retype(&mut self, text: String) {
        let start =
            shared_length(self.text.split_inclusive(LINE_BREAK), text.split_inclusive(LINE_BREAK));
        let tail = shared_length(
            self.text[start..].split_inclusive(LINE_BREAK).rev(),
            text[start..].split_inclusive(LINE_BREAK).rev(),
        );
        let mut changed = start..self.text.len() - tail;
        let mut changed_end = text.len() - tail;
        let one_sided = changed.is_empty() || changed_end == start;
        let (longer, end) = if changed.is_empty() {
            (text.as_str(), changed_end)
        } else {
            (self.text.as_str(), changed.end)
        };
        let clear_of_blocks = std::iter::successors(Some(0), |offset| {
            let line = last_line(&longer[start - offset..end - offset])?;
            (one_sided && last_line(&longer[..start - offset]) == Some(line))
                .then_some(offset + line.len())
        })
        .find(|offset| {
            let moved = changed.start - offset..changed.end - offset;
            !self.places.iter().flatten().any(|range| touches(range, &moved))
        });
        if let Some(offset) = clear_of_blocks {
            changed = changed.start - offset..changed.end - offset;
            changed_end -= offset;
        }
        let mut claimed = false;
        for place in &mut self.places {
            let Some(range) = place else {
                continue;
            };
            if !claimed && touches(range, &changed) {
                claimed = changed.is_empty();
                if changed.start < range.start || changed.end > range.end {
                    *place = None;
                } else {
                    range.end = range.end - changed.end + changed_end;
                }
            } else if changed.end <= range.start {
                shift(range, changed.end, changed_end);
            }
        }
        self.text = text;
    }

    fn replace_block(&mut self, block: usize, content: &str) -> bool {
        let Some(Some(range)) = self.places.get_mut(block) else {
            return false;
        };
        let replaced = range.clone();
        range.end = replaced.start + content.len();
        let end = range.end;
        self.text.replace_range(replaced.clone(), content);
        for later in self.places.iter_mut().skip(block + 1).flatten() {
            shift(later, replaced.end, end);
        }
        true
    }
}

fn chosen_text(ours: &[String], theirs: &[String], pick: Option<&HunkChoice>) -> String {
    match pick {
        None | Some(HunkChoice::Side(ConflictSide::Ours)) => ours.concat(),
        Some(HunkChoice::Side(ConflictSide::Theirs)) => theirs.concat(),
        Some(HunkChoice::Both(ConflictSide::Ours)) => ours.concat() + &theirs.concat(),
        Some(HunkChoice::Both(ConflictSide::Theirs)) => theirs.concat() + &ours.concat(),
        Some(HunkChoice::Neither) => String::new(),
        Some(HunkChoice::Lines(selection)) => {
            let ours = ours.iter().zip(&selection.ours);
            let theirs = theirs.iter().zip(&selection.theirs);
            ours.chain(theirs)
                .filter(|(_, picked)| **picked)
                .map(|(line, _)| line.as_str())
                .collect()
        }
    }
}

fn last_taken(
    theirs: &[String],
    ours: &[String],
    pick: Option<&HunkChoice>,
) -> Option<ConflictSide> {
    match pick? {
        HunkChoice::Side(side) => Some(*side),
        HunkChoice::Both(ConflictSide::Ours) if theirs.is_empty() => Some(ConflictSide::Ours),
        HunkChoice::Both(ConflictSide::Ours) => Some(ConflictSide::Theirs),
        HunkChoice::Both(ConflictSide::Theirs) if ours.is_empty() => Some(ConflictSide::Theirs),
        HunkChoice::Both(ConflictSide::Theirs) => Some(ConflictSide::Ours),
        HunkChoice::Neither => None,
        HunkChoice::Lines(selection) if selection.theirs.contains(&true) => {
            Some(ConflictSide::Theirs)
        }
        HunkChoice::Lines(selection) => {
            selection.ours.contains(&true).then_some(ConflictSide::Ours)
        }
    }
}

fn lacks_final_newline(blob: &Option<ConflictBlob>) -> bool {
    content(blob).and_then(<[u8]>::last).is_some_and(|byte| *byte != b'\n')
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
        let unterminated =
            [lacks_final_newline(&conflict.ours), lacks_final_newline(&conflict.theirs)];
        let picks = vec![None; ranges.len()];
        Some(Self { picks, base, ranges, theirs, unterminated, edited: None })
    }

    fn taken_text(
        &self,
        range: &Range<usize>,
        theirs: &[String],
        pick: Option<&HunkChoice>,
    ) -> String {
        let ours = &self.base[range.clone()];
        let mut text = chosen_text(ours, theirs, pick);
        let ends_the_file = range.end == self.base.len();
        let open_end =
            last_taken(theirs, ours, pick).is_some_and(|side| self.unterminated[side_index(side)]);
        if ends_the_file && open_end && text.ends_with(LINE_BREAK) {
            text.pop();
            if text.ends_with('\r') {
                text.pop();
            }
        }
        text
    }

    pub fn lines(&self, hunk: usize) -> Option<(&[String], &[String])> {
        let ours = self.base.get(self.ranges.get(hunk)?.clone())?;
        Some((ours, self.theirs.get(hunk)?))
    }

    pub fn line_selection(&self, hunk: usize) -> Option<&LineSelection> {
        match self.picks.get(hunk) {
            Some(Some(HunkChoice::Lines(selection))) => Some(selection),
            _ => None,
        }
    }

    fn accepts(&self, picks: &[Option<HunkChoice>], edited: Option<&HandEdit>) -> bool {
        picks.len() == self.picks.len()
            && picks.iter().enumerate().all(|(hunk, pick)| match pick {
                Some(HunkChoice::Lines(selection)) => {
                    self.lines(hunk).is_some_and(|(ours, theirs)| {
                        selection.ours.len() == ours.len() && selection.theirs.len() == theirs.len()
                    })
                }
                _ => true,
            })
            && edited.is_none_or(|edit| edit.fits(self.ranges.len()))
    }

    fn composed(&self) -> HandEdit {
        let mut text = String::new();
        let mut places = Vec::with_capacity(self.ranges.len());
        let mut next = 0;
        for ((range, theirs), pick) in self.ranges.iter().zip(&self.theirs).zip(&self.picks) {
            text.extend(self.base[next..range.start].iter().map(String::as_str));
            let start = text.len();
            text.push_str(&self.taken_text(range, theirs, pick.as_ref()));
            places.push(Some(start..text.len()));
            next = range.end;
        }
        text.extend(self.base[next..].iter().map(String::as_str));
        HandEdit { text, places }
    }

    pub fn text(&self) -> String {
        match &self.edited {
            Some(edit) => edit.text.clone(),
            None => self.composed().text,
        }
    }

    fn retype(&mut self, text: String) {
        let composed = self.composed();
        if composed.text == text {
            self.edited = None;
        } else {
            self.edited.get_or_insert(composed).retype(text);
        }
    }

    fn is_edited(&self, index: usize) -> bool {
        let (Some(edit), Some((_, theirs)), Some(hunk)) =
            (&self.edited, self.lines(index), self.ranges.get(index))
        else {
            return false;
        };
        match (edit.places.get(index), self.picks.get(index)) {
            (Some(Some(range)), Some(pick)) => {
                edit.text[range.clone()] != self.taken_text(hunk, theirs, pick.as_ref())
            }
            (place, _) => place.is_some(),
        }
    }

    fn is_open(&self, index: usize) -> bool {
        !self.is_edited(index) && self.picks.get(index).is_some_and(pick_is_open)
    }

    pub fn hunk_state(&self, index: usize) -> Option<HunkState> {
        let pick = self.picks.get(index)?;
        if self.is_edited(index) {
            return Some(HunkState::Edited);
        }
        if pick_is_open(pick) {
            return Some(HunkState::Unresolved);
        }
        Some(match pick {
            Some(HunkChoice::Side(ConflictSide::Ours)) => HunkState::Ours,
            Some(HunkChoice::Side(ConflictSide::Theirs)) => HunkState::Theirs,
            Some(HunkChoice::Both(_)) => HunkState::Both,
            Some(HunkChoice::Neither) => HunkState::Neither,
            Some(HunkChoice::Lines(_)) => HunkState::Lines,
            None => HunkState::Unresolved,
        })
    }

    pub fn hunks(&self) -> usize {
        self.picks.len()
    }

    fn any_pick(&self) -> bool {
        self.picks.iter().any(|pick| !pick_is_open(pick))
    }

    fn settled(&self) -> bool {
        (self.edited.is_some() || !self.picks.is_empty()) && self.next_open_from(0).is_none()
    }

    fn next_open_from(&self, start: usize) -> Option<usize> {
        (start..self.picks.len()).find(|&index| self.is_open(index))
    }

    fn cursor_after(&self, resolved: usize) -> usize {
        let total = self.picks.len();
        (1..total).rev().map(|offset| (resolved + offset) % total).fold(
            resolved,
            |target, index| {
                if self.is_open(index) { index } else { target }
            },
        )
    }

    fn set_pick(&mut self, hunk: usize, choice: HunkChoice) -> bool {
        let Some((ours, theirs)) = self.lines(hunk) else {
            return false;
        };
        let content = chosen_text(ours, theirs, Some(&choice));
        if let Some(edit) = self.edited.as_mut()
            && !edit.replace_block(hunk, &content)
        {
            return false;
        }
        self.picks[hunk] = Some(choice);
        true
    }

    fn toggle_line(&mut self, hunk: usize, side: ConflictSide, line: usize) -> bool {
        let (Some((ours, theirs)), Some(pick)) = (self.lines(hunk), self.picks.get(hunk)) else {
            return false;
        };
        let (ours_len, theirs_len) = (ours.len(), theirs.len());
        let mut selection = match pick.clone() {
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
        let Some(picked) = picked else {
            return false;
        };
        *picked = !*picked;
        self.set_pick(hunk, HunkChoice::Lines(selection))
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

fn side_index(side: ConflictSide) -> usize {
    match side {
        ConflictSide::Ours => 0,
        ConflictSide::Theirs => 1,
    }
}

fn titles_of(conflict: &MergeConflict) -> [String; 2] {
    let mut titles = [copy::CONFLICT_OURS.to_owned(), copy::CONFLICT_THEIRS.to_owned()];
    for hunk in conflict.hunks.iter().rev() {
        for (title, label) in titles.iter_mut().zip([&hunk.ours_label, &hunk.theirs_label]) {
            if !label.trim().is_empty() {
                *title = shared_types::text_safety::sanitize(label.trim());
            }
        }
    }
    for (title, label) in titles.iter_mut().zip(&conflict.side_labels) {
        if let Some(label) = label {
            *title = shared_types::text_safety::sanitize(label);
        }
    }
    titles
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
struct FileChoiceSnapshot {
    choice: Option<ConflictSide>,
    hunk: usize,
    picks: Option<Vec<Option<HunkChoice>>>,
    edited: Option<HandEdit>,
}

impl ConflictFile {
    pub fn result(&self) -> Option<&PaneText> {
        self.choice.map(|side| match side {
            ConflictSide::Ours => &self.ours,
            ConflictSide::Theirs => &self.theirs,
        })
    }

    pub fn title(&self, side: ConflictSide) -> &str {
        &self.titles[side_index(side)]
    }

    pub fn hunk_cursor(&self) -> usize {
        self.hunk
    }

    pub fn shown_ancestor(&self) -> &PaneText {
        self.hunk_panes.get(self.hunk).map_or(&self.ancestor, |panes| &panes.ancestor)
    }

    pub fn shown(&self, side: ConflictSide) -> &PaneText {
        let panes = self.hunk_panes.get(self.hunk);
        match side {
            ConflictSide::Ours => panes.map_or(&self.ours, |panes| &panes.ours),
            ConflictSide::Theirs => panes.map_or(&self.theirs, |panes| &panes.theirs),
        }
    }

    pub fn hunk_position(&self) -> Option<(usize, usize)> {
        let total = self.editor.as_ref()?.hunks();
        (total > 0).then_some((self.hunk + 1, total))
    }

    pub fn is_resolved(&self) -> bool {
        self.choice.is_some() || self.editor.as_ref().is_some_and(ResultEditor::settled)
    }

    fn matches_disk_of(&self, other: &Self) -> bool {
        self.path == other.path
            && self.workdir_oid == other.workdir_oid
            && self.case == other.case
            && self.ours == other.ours
            && self.theirs == other.theirs
    }

    fn carry_unchanged_hunks(&mut self, previous: &Self) -> bool {
        let (Some(editor), Some(old)) = (self.editor.as_mut(), previous.editor.as_ref()) else {
            return false;
        };
        let mut complete = previous.choice.is_none() && old.edited.is_none();
        for (hunk, pick) in old.picks.iter().enumerate() {
            let Some(choice) = pick.as_ref().filter(|_| !pick_is_open(pick)) else {
                continue;
            };
            let target = previous.hunk_panes.get(hunk).and_then(|panes| {
                (0..self.hunk_panes.len())
                    .find(|&index| self.hunk_panes[index] == *panes && editor.is_open(index))
            });
            complete &= target.is_some_and(|target| editor.set_pick(target, choice.clone()));
        }
        complete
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

    fn choice_snapshot(&self) -> FileChoiceSnapshot {
        FileChoiceSnapshot {
            choice: self.choice,
            hunk: self.hunk,
            picks: self.editor.as_ref().map(|editor| editor.picks.clone()),
            edited: self.editor.as_ref().and_then(|editor| editor.edited.clone()),
        }
    }

    fn fits(&self, snapshot: &FileChoiceSnapshot) -> bool {
        match (&self.editor, &snapshot.picks) {
            (Some(editor), Some(picks)) => {
                snapshot.hunk < editor.hunks().max(1)
                    && editor.accepts(picks, snapshot.edited.as_ref())
            }
            (None, None) => snapshot.hunk == 0 && snapshot.edited.is_none(),
            _ => false,
        }
    }

    fn restore_choice(&mut self, snapshot: &FileChoiceSnapshot) {
        self.choice = snapshot.choice;
        self.hunk = snapshot.hunk;
        if let Some(editor) = self.editor.as_mut() {
            if let Some(picks) = &snapshot.picks {
                editor.picks.clone_from(picks);
            }
            editor.edited.clone_from(&snapshot.edited);
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct KeptChoice {
    path: String,
    workdir_oid: Option<String>,
    sides: [Option<SideStamp>; 3],
    choice: FileChoiceSnapshot,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ConflictsSnapshot {
    files: Vec<FileChoiceSnapshot>,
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
    editing_session: Option<usize>,
}

fn pane(
    language: Option<SyntaxLanguage>,
    content: Option<&[u8]>,
    ranges: &[(usize, usize)],
    marked: DiffLineOrigin,
) -> PaneText {
    let Some(content) = content else {
        return PaneText::Absent;
    };
    let Ok(text) = std::str::from_utf8(content) else {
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

fn span(text: &PaneText, start: usize, end: usize) -> PaneText {
    match text {
        PaneText::Lines(lines) => {
            PaneText::Lines(lines.iter().take(end).skip(start).cloned().collect())
        }
        other => other.clone(),
    }
}

fn hunk_ancestor(language: Option<SyntaxLanguage>, content: &[u8]) -> PaneText {
    let mut text = pane(language, Some(content), &[], DiffLineOrigin::Context);
    if let PaneText::Lines(lines) = &mut text {
        lines.iter_mut().for_each(|line| line.number = None);
    }
    text
}

fn content(blob: &Option<ConflictBlob>) -> Option<&[u8]> {
    blob.as_ref().map(|blob| blob.content.as_slice())
}

fn note(text: String) -> PaneText {
    PaneText::Lines(vec![PaneLine {
        number: None,
        origin: DiffLineOrigin::Context,
        text,
        emphasis: Emphasis::default(),
    }])
}

fn side_note(sides: &ConflictSidesOnly, blob: &ConflictBlob) -> String {
    match sides {
        ConflictSidesOnly::Large { bytes } => copy::conflict_large_file(*bytes),
        ConflictSidesOnly::Submodule => copy::conflict_submodule(&blob.oid),
        ConflictSidesOnly::Unreadable { reason } => {
            copy::conflict_unreadable(&shared_types::text_safety::sanitize(reason))
        }
    }
}

fn file(conflict: &MergeConflict) -> ConflictFile {
    let language = syntax_language(&conflict.path);
    let editor = ResultEditor::new(conflict);
    let verified: &[ConflictHunk] = match &editor {
        Some(_) => &conflict.hunks,
        None => &[],
    };
    let ours: Vec<(usize, usize)> =
        verified.iter().map(|hunk| (hunk.ours_start, hunk.ours_end)).collect();
    let theirs: Vec<(usize, usize)> =
        verified.iter().map(|hunk| (hunk.theirs_start, hunk.theirs_end)).collect();
    let [ancestor, ours, theirs] = match &conflict.sides_only {
        Some(sides) => {
            let shown = |blob: &Option<ConflictBlob>| match blob {
                Some(blob) => note(side_note(sides, blob)),
                None => PaneText::Absent,
            };
            [PaneText::Absent, shown(&conflict.ours), shown(&conflict.theirs)]
        }
        None => [
            pane(language, content(&conflict.ancestor), &[], DiffLineOrigin::Context),
            pane(language, content(&conflict.ours), &ours, DiffLineOrigin::Deletion),
            pane(language, content(&conflict.theirs), &theirs, DiffLineOrigin::Addition),
        ],
    };
    let hunk_panes = verified
        .iter()
        .map(|hunk| HunkPanes {
            ancestor: match &hunk.ancestor {
                Some(content) => hunk_ancestor(language, content),
                None => ancestor.clone(),
            },
            ours: span(&ours, hunk.ours_start, hunk.ours_end),
            theirs: span(&theirs, hunk.theirs_start, hunk.theirs_end),
        })
        .collect();
    ConflictFile {
        path: conflict.path.clone(),
        ancestor,
        ours,
        theirs,
        hunk_panes,
        choice: None,
        unverified: editor.is_none() && !conflict.hunks.is_empty(),
        editor,
        case: ConflictCase::of(conflict),
        ancestor_present: conflict.ancestor.is_some(),
        workdir_oid: conflict.workdir_oid.clone(),
        sides: [stamp(&conflict.ancestor), stamp(&conflict.ours), stamp(&conflict.theirs)],
        titles: titles_of(conflict),
        hunk: 0,
    }
}

impl ConflictsModel {
    pub fn new(scope: ConflictScope, conflicts: &[MergeConflict]) -> Self {
        let files = conflicts
            .iter()
            .map(|conflict| {
                let mut file = file(conflict);
                if let ConflictScope::Session(session) = &scope {
                    let request = &session.request;
                    file.titles = match request.operation {
                        BranchIntegrationOperation::Rebase => [
                            shared_types::text_safety::sanitize(match &conflict.side_labels[0] {
                                Some(label) => label,
                                None => &request.target_ref,
                            }),
                            shared_types::text_safety::sanitize(
                                match (&conflict.side_labels[1], &session.pause) {
                                    (Some(label), _) => label,
                                    (None, Some(pause)) => &pause.edit_commit_oid,
                                    (None, None) => &request.source_ref,
                                },
                            ),
                        ],
                        BranchIntegrationOperation::Merge
                        | BranchIntegrationOperation::FastForward => [
                            shared_types::text_safety::sanitize(&request.target_ref),
                            shared_types::text_safety::sanitize(&request.source_ref),
                        ],
                    };
                }
                if let ConflictScope::Stash(oid) = &scope {
                    file.titles[side_index(ConflictSide::Theirs)] =
                        shared_types::text_safety::sanitize(oid);
                }
                file
            })
            .collect();
        Self {
            scope,
            files,
            selected: 0,
            ancestor_shown: false,
            undo: Vec::new(),
            redo: Vec::new(),
            editing_session: None,
        }
    }

    pub fn scope(&self) -> &ConflictScope {
        &self.scope
    }

    pub fn sides_swapped(&self, operation: Option<OperationKind>) -> bool {
        match &self.scope {
            ConflictScope::Repository => operation == Some(OperationKind::Rebase),
            ConflictScope::Stash(_) => false,
            ConflictScope::Worktree(_) => true,
            ConflictScope::Session(session) => {
                session.request.operation == BranchIntegrationOperation::Rebase
            }
        }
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
            self.editing_session = None;
        }
        known
    }

    pub fn has_choices(&self) -> bool {
        self.files.iter().any(ConflictFile::has_choice)
    }

    pub fn kept_choices(&self) -> Result<Option<String>, Error> {
        let kept: Vec<KeptChoice> = self
            .files
            .iter()
            .filter(|file| file.has_choice())
            .map(|file| KeptChoice {
                path: file.path.clone(),
                workdir_oid: file.workdir_oid.clone(),
                sides: file.sides.clone(),
                choice: file.choice_snapshot(),
            })
            .collect();
        (!kept.is_empty())
            .then(|| serde_json::to_string(&kept))
            .transpose()
            .map_err(|error| Error::Validation { reason: error.to_string() })
    }

    pub fn restore_choices(&mut self, kept: &str) -> Result<(), Error> {
        let kept: Vec<KeptChoice> = serde_json::from_str(kept)
            .map_err(|error| Error::Validation { reason: error.to_string() })?;
        for file in self.files.iter_mut().filter(|file| !file.has_choice()) {
            if let Some(saved) = kept.iter().find(|saved| {
                saved.path == file.path
                    && saved.workdir_oid == file.workdir_oid
                    && saved.sides == file.sides
                    && file.fits(&saved.choice)
            }) {
                file.restore_choice(&saved.choice);
            }
        }
        Ok(())
    }

    pub fn carry_choices(&mut self, previous: &Self) -> Vec<String> {
        let mut lost = Vec::new();
        for file in &mut self.files {
            if let Some(kept) = previous.files.iter().find(|kept| file.matches_disk_of(kept)) {
                file.restore_choice(&kept.choice_snapshot());
            } else if let Some(changed) =
                previous.files.iter().find(|kept| kept.path == file.path && kept.has_choice())
                && !file.carry_unchanged_hunks(changed)
            {
                lost.push(file.path.clone());
            }
        }
        let selected = previous.selected().map(|file| file.path.as_str());
        if let Some(index) = self.files.iter().position(|file| Some(file.path.as_str()) == selected)
        {
            self.selected = index;
        }
        self.ancestor_shown = previous.ancestor_shown;
        lost
    }

    fn snapshot(&self) -> ConflictsSnapshot {
        ConflictsSnapshot {
            files: self.files.iter().map(ConflictFile::choice_snapshot).collect(),
            selected: self.selected,
        }
    }

    fn restore(&mut self, snapshot: ConflictsSnapshot) {
        for (file, choice) in self.files.iter_mut().zip(&snapshot.files) {
            file.restore_choice(choice);
        }
        self.selected = snapshot.selected;
    }

    fn push_undo(&mut self, before: ConflictsSnapshot) {
        self.editing_session = None;
        self.redo.clear();
        self.undo.push(before);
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

    fn move_history(&mut self, forward: bool) -> bool {
        let popped = if forward { self.redo.pop() } else { self.undo.pop() };
        let Some(target) = popped else {
            return false;
        };
        let current = self.snapshot();
        if forward {
            self.undo.push(current);
        } else {
            self.redo.push(current);
        }
        self.restore(target);
        self.editing_session = None;
        true
    }

    pub fn undo(&mut self) -> bool {
        self.move_history(false)
    }

    pub fn redo(&mut self) -> bool {
        self.move_history(true)
    }

    pub fn choose(&mut self, side: ConflictSide) -> bool {
        let before = self.snapshot();
        let Some(file) = self.files.get_mut(self.selected) else {
            return false;
        };
        file.choice = Some(side);
        if let Some(editor) = file.editor.as_mut() {
            editor.pick_all(side);
        }
        self.push_undo(before);
        true
    }

    fn mutate_hunk(
        &mut self,
        hunk: usize,
        advance: bool,
        apply: impl FnOnce(&mut ResultEditor) -> bool,
    ) -> bool {
        let before = self.snapshot();
        let Some(file) = self.files.get_mut(self.selected) else {
            return false;
        };
        let Some(editor) = file.editor.as_mut() else {
            return false;
        };
        if !apply(editor) {
            return false;
        }
        file.choice = None;
        if advance {
            file.hunk = editor.cursor_after(hunk);
        }
        self.push_undo(before);
        true
    }

    pub fn choose_hunk(&mut self, hunk: usize, choice: HunkChoice) -> bool {
        self.mutate_hunk(hunk, true, |editor| editor.set_pick(hunk, choice))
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
            self.editing_session = None;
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
        if self.editing_session != Some(self.selected) {
            self.push_undo(self.snapshot());
            self.editing_session = Some(self.selected);
        }
        let Some(file) = self.files.get_mut(self.selected) else {
            return false;
        };
        let Some(editor) = file.editor.as_mut() else {
            return false;
        };
        editor.retype(text);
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
                self.editing_session = None;
                true
            }
            _ => false,
        }
    }

    pub fn next_open(&mut self) -> bool {
        self.editing_session = None;
        let Some(file) = self.files.get_mut(self.selected) else {
            return false;
        };
        let following = file.hunk + 1;
        if let Some(hunk) = file.editor.as_ref().and_then(|editor| editor.next_open_from(following))
        {
            file.hunk = hunk;
            return true;
        }
        let total = self.files.len();
        let unresolved = (1..=total)
            .map(|offset| (self.selected + offset) % total)
            .find(|&index| !self.files[index].is_resolved());
        let Some(index) = unresolved else {
            return false;
        };
        self.selected = index;
        let file = &mut self.files[index];
        if let Some(hunk) = file.editor.as_ref().and_then(|editor| editor.next_open_from(0)) {
            file.hunk = hunk;
        }
        true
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
                file.resolution().map(|choice| ConflictResolution {
                    path: file.path.clone(),
                    workdir_oid: file.workdir_oid.clone(),
                    choice,
                })
            })
            .collect())
    }
}
