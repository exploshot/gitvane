use shared_errors::Error;

use super::invalid;

const COMMIT_MARK: char = '*';
const EDGE: char = '|';
const LEFT_EDGE: char = '/';
const RIGHT_EDGE: char = '\\';
const HORIZONTAL_EDGE: char = '_';
const OCTOPUS_DASH: char = '-';
const OCTOPUS_END: char = '.';
const GAP: char = ' ';
const MERGE_EDGES: [char; 3] = [LEFT_EDGE, EDGE, RIGHT_EDGE];
const COLUMN_WIDTH: usize = 2;
const MERGE_PARENTS: usize = 2;
const OCTOPUS_PARENTS: usize = 3;
const JOINED_EDGE: i64 = -1;
const LINE_BUDGET_SLACK: usize = 4;
const SEPARATOR_GAP: usize = 1;
const HORIZONTAL_EDGE_OFFSET: usize = 3;
const MERGE_SHIFT_OFFSET: usize = 3;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum TextGraphPhase {
    #[default]
    Padding,
    PreCommit,
    Commit,
    PostMerge,
    Collapsing,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct TextGraphState {
    columns: Vec<String>,
    prev_phase: TextGraphPhase,
    commit_index: usize,
    edges_added: i64,
    old_mapping: Vec<Option<usize>>,
}

impl TextGraphState {
    pub(super) fn is_well_formed(&self, max_columns: usize) -> bool {
        self.columns.len() <= max_columns
            && self.columns.iter().all(|oid| crate::validation::parse_oid(oid).is_ok())
            && self.old_mapping.len() <= self.columns.len() * COLUMN_WIDTH
            && self.old_mapping.iter().flatten().all(|target| *target < self.columns.len())
            && self.edges_added >= JOINED_EDGE
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct TextGraphCommit {
    pub(super) sha: String,
    pub(super) parents: Vec<String>,
}

impl TextGraphCommit {
    pub(super) fn is_well_formed(&self) -> bool {
        std::iter::once(&self.sha)
            .chain(&self.parents)
            .all(|oid| crate::validation::parse_oid(oid).is_ok())
    }
}

pub(super) struct GraphLine {
    pub(super) prefix: String,
    pub(super) is_commit: bool,
}

#[derive(Clone, Default)]
pub(super) struct TextGraph {
    columns: Vec<String>,
    new_columns: Vec<String>,
    mapping: Vec<Option<usize>>,
    old_mapping: Vec<Option<usize>>,
    phase: TextGraphPhase,
    prev_phase: TextGraphPhase,
    commit: String,
    parents: Vec<String>,
    commit_index: usize,
    prev_commit_index: usize,
    merge_layout: Option<usize>,
    edges_added: i64,
    prev_edges_added: i64,
    width: usize,
    expansion_row: usize,
    line_budget: usize,
}

impl TextGraph {
    pub(super) fn resume(state: &TextGraphState) -> Self {
        Self {
            new_columns: state.columns.clone(),
            prev_phase: state.prev_phase,
            commit_index: state.commit_index,
            edges_added: state.edges_added,
            old_mapping: state.old_mapping.clone(),
            ..Self::default()
        }
    }

    pub(super) fn state(&self) -> Result<TextGraphState, Error> {
        if !self.is_finished() {
            return Err(invalid("graph commit output is unfinished"));
        }
        let old_mapping = if self.prev_phase == TextGraphPhase::Collapsing {
            self.old_mapping.iter().take(self.new_columns.len() * COLUMN_WIDTH).copied().collect()
        } else {
            Vec::new()
        };
        Ok(TextGraphState {
            columns: self.new_columns.clone(),
            prev_phase: self.prev_phase,
            commit_index: self.commit_index,
            edges_added: self.edges_added,
            old_mapping,
        })
    }

    pub(super) fn is_finished(&self) -> bool {
        self.phase == TextGraphPhase::Padding
    }

    pub(super) fn advance(&mut self, sha: &str, parents: &[String]) -> Result<(), Error> {
        self.update(sha, parents)?;
        while !self.is_finished() {
            self.next_line()?;
        }
        Ok(())
    }

    pub(super) fn update(&mut self, sha: &str, parents: &[String]) -> Result<(), Error> {
        if !self.is_finished() {
            return Err(invalid("graph commit output is unfinished"));
        }
        self.commit = sha.to_owned();
        self.parents = parents.to_vec();
        self.prev_commit_index = self.commit_index;
        self.columns = std::mem::take(&mut self.new_columns);
        let max_columns = self.columns.len() + self.parents.len();
        self.mapping = vec![None; max_columns * COLUMN_WIDTH];
        self.width = 0;
        self.prev_edges_added = self.edges_added;
        self.edges_added = 0;
        let mut seen_commit = false;
        for index in 0..=self.columns.len() {
            let column = match self.columns.get(index) {
                Some(column) => column.clone(),
                None if seen_commit => break,
                None => self.commit.clone(),
            };
            if column == self.commit {
                seen_commit = true;
                self.commit_index = index;
                self.merge_layout = None;
                for parent in self.parents.clone() {
                    self.insert_column(&parent, Some(index))?;
                }
                if self.parents.is_empty() {
                    self.width += COLUMN_WIDTH;
                }
            } else {
                self.insert_column(&column, None)?;
            }
        }
        while self.mapping.len() > 1 && self.mapping.last().is_some_and(Option::is_none) {
            self.mapping.pop();
        }
        self.expansion_row = 0;
        self.line_budget = self.mapping.len() * COLUMN_WIDTH
            + self.parents.len() * COLUMN_WIDTH
            + LINE_BUDGET_SLACK;
        self.phase = if self.needs_pre_commit_line()? {
            TextGraphPhase::PreCommit
        } else {
            TextGraphPhase::Commit
        };
        Ok(())
    }

    pub(super) fn separator_line(&mut self) -> Result<String, Error> {
        if self.phase != TextGraphPhase::Commit {
            return Ok(self.next_line()?.prefix);
        }
        let mut line = String::new();
        for column in &self.columns {
            line.push(EDGE);
            let gap = if *column == self.commit && self.parents.len() > MERGE_PARENTS {
                (self.parents.len() - MERGE_PARENTS) * COLUMN_WIDTH
            } else {
                SEPARATOR_GAP
            };
            line.extend(std::iter::repeat_n(GAP, gap));
        }
        self.prev_phase = TextGraphPhase::Padding;
        Ok(self.padded(line))
    }

    pub(super) fn next_line(&mut self) -> Result<GraphLine, Error> {
        if !self.is_finished() {
            self.line_budget = self
                .line_budget
                .checked_sub(1)
                .ok_or_else(|| invalid("graph commit output does not converge"))?;
        }
        let is_commit = self.phase == TextGraphPhase::Commit;
        let line = match self.phase {
            TextGraphPhase::Padding => self.padding_line(),
            TextGraphPhase::PreCommit => self.pre_commit_line()?,
            TextGraphPhase::Commit => self.commit_line()?,
            TextGraphPhase::PostMerge => self.post_merge_line()?,
            TextGraphPhase::Collapsing => self.collapsing_line()?,
        };
        Ok(GraphLine { prefix: self.padded(line), is_commit })
    }

    fn insert_column(&mut self, commit: &str, commit_index: Option<usize>) -> Result<(), Error> {
        let column = match self.new_columns.iter().position(|column| column == commit) {
            Some(column) => column,
            None => {
                self.new_columns.push(commit.to_owned());
                self.new_columns.len() - 1
            }
        };
        let joined_slot = self
            .width
            .checked_sub(COLUMN_WIDTH)
            .filter(|slot| self.edges_added > 0 && self.mapping_at(*slot) == Some(column));
        let slot = match (commit_index, joined_slot) {
            (Some(index), _) if self.parents.len() > 1 && self.merge_layout.is_none() => {
                let (layout, slot) = if index > column {
                    let distance = index - column;
                    let shift =
                        if distance > 1 { COLUMN_WIDTH * distance - MERGE_SHIFT_OFFSET } else { 1 };
                    let slot = self
                        .width
                        .checked_sub(shift)
                        .ok_or_else(|| invalid("graph merge shifts past the first column"))?;
                    (0, slot)
                } else {
                    (1, self.width)
                };
                self.merge_layout = Some(layout);
                self.edges_added = i64::try_from(self.parents.len() + layout - MERGE_PARENTS)
                    .map_err(|_| invalid("graph merge has too many parents"))?;
                self.width += COLUMN_WIDTH * layout;
                slot
            }
            (_, Some(slot)) => {
                self.edges_added = JOINED_EDGE;
                slot
            }
            _ => {
                let slot = self.width;
                self.width += COLUMN_WIDTH;
                slot
            }
        };
        self.set_mapping(slot, Some(column))
    }

    fn set_mapping(&mut self, slot: usize, target: Option<usize>) -> Result<(), Error> {
        let entry =
            self.mapping.get_mut(slot).ok_or_else(|| invalid("graph mapping is out of range"))?;
        *entry = target;
        Ok(())
    }

    fn mapping_at(&self, slot: usize) -> Option<usize> {
        self.mapping.get(slot).copied().flatten()
    }

    fn chosen_merge_layout(&self) -> Result<usize, Error> {
        self.merge_layout.ok_or_else(|| invalid("graph merge has no layout"))
    }

    fn dashed_parents(&self) -> Result<usize, Error> {
        (self.parents.len() + self.chosen_merge_layout()?)
            .checked_sub(OCTOPUS_PARENTS)
            .ok_or_else(|| invalid("graph merge has no dashed parents"))
    }

    fn needs_pre_commit_line(&self) -> Result<bool, Error> {
        if self.parents.len() < OCTOPUS_PARENTS || self.commit_index + 1 >= self.columns.len() {
            return Ok(false);
        }
        Ok(self.expansion_row < self.dashed_parents()? * COLUMN_WIDTH)
    }

    fn is_mapping_correct(&self) -> bool {
        self.mapping
            .iter()
            .enumerate()
            .all(|(slot, target)| target.is_none_or(|target| target == slot / COLUMN_WIDTH))
    }

    fn set_phase(&mut self, phase: TextGraphPhase) {
        self.prev_phase = self.phase;
        self.phase = phase;
    }

    fn padded(&self, mut line: String) -> String {
        let width = line.chars().count();
        line.extend(std::iter::repeat_n(GAP, self.width.saturating_sub(width)));
        line
    }

    fn padding_line(&self) -> String {
        self.new_columns.iter().flat_map(|_| [EDGE, GAP]).collect()
    }

    fn pre_commit_line(&mut self) -> Result<String, Error> {
        let mut line = String::new();
        let mut seen_commit = false;
        for (index, column) in self.columns.iter().enumerate() {
            if *column == self.commit {
                seen_commit = true;
                line.push(EDGE);
                line.extend(std::iter::repeat_n(GAP, self.expansion_row));
            } else if seen_commit && self.expansion_row == 0 {
                let continues_merge =
                    self.prev_phase == TextGraphPhase::PostMerge && self.prev_commit_index < index;
                line.push(if continues_merge { RIGHT_EDGE } else { EDGE });
            } else if seen_commit {
                line.push(RIGHT_EDGE);
            } else {
                line.push(EDGE);
            }
            line.push(GAP);
        }
        self.expansion_row += 1;
        if !self.needs_pre_commit_line()? {
            self.set_phase(TextGraphPhase::Commit);
        }
        Ok(line)
    }

    fn commit_line(&mut self) -> Result<String, Error> {
        let mut line = String::new();
        let mut seen_commit = false;
        for index in 0..=self.columns.len() {
            let column = match self.columns.get(index) {
                Some(column) => column.as_str(),
                None if seen_commit => break,
                None => self.commit.as_str(),
            };
            if column == self.commit {
                seen_commit = true;
                line.push(COMMIT_MARK);
                if self.parents.len() > MERGE_PARENTS {
                    let dashed = self.dashed_parents()?;
                    for dash in 0..dashed {
                        line.push(OCTOPUS_DASH);
                        line.push(if dash + 1 == dashed { OCTOPUS_END } else { OCTOPUS_DASH });
                    }
                }
            } else if seen_commit && self.edges_added > 1 {
                line.push(RIGHT_EDGE);
            } else if seen_commit && self.edges_added == 1 {
                let continues_merge = self.prev_phase == TextGraphPhase::PostMerge
                    && self.prev_edges_added > 0
                    && self.prev_commit_index < index;
                line.push(if continues_merge { RIGHT_EDGE } else { EDGE });
            } else if self.prev_phase == TextGraphPhase::Collapsing
                && self.old_mapping.get(index * COLUMN_WIDTH + 1).copied().flatten() == Some(index)
                && self.mapping_at(index * COLUMN_WIDTH).is_none_or(|target| target < index)
            {
                line.push(LEFT_EDGE);
            } else {
                line.push(EDGE);
            }
            line.push(GAP);
        }
        let phase = if self.parents.len() > 1 {
            TextGraphPhase::PostMerge
        } else if self.is_mapping_correct() {
            TextGraphPhase::Padding
        } else {
            TextGraphPhase::Collapsing
        };
        self.set_phase(phase);
        Ok(line)
    }

    fn post_merge_line(&mut self) -> Result<String, Error> {
        let first_parent = self
            .parents
            .first()
            .cloned()
            .ok_or_else(|| invalid("graph merge has no first parent"))?;
        let mut line = String::new();
        let mut seen_commit = false;
        let mut seen_first_parent = false;
        for index in 0..=self.columns.len() {
            let column = match self.columns.get(index) {
                Some(column) => column.as_str(),
                None if seen_commit => break,
                None => self.commit.as_str(),
            };
            if column == self.commit {
                seen_commit = true;
                let mut edge = self.chosen_merge_layout()?;
                for parent in 0..self.parents.len() {
                    let symbol = MERGE_EDGES
                        .get(edge)
                        .copied()
                        .ok_or_else(|| invalid("graph merge edge is out of range"))?;
                    line.push(symbol);
                    if edge + 1 == MERGE_EDGES.len() {
                        if self.edges_added > 0 || parent + 1 < self.parents.len() {
                            line.push(GAP);
                        }
                    } else {
                        edge += 1;
                    }
                }
                if self.edges_added == 0 {
                    line.push(GAP);
                }
            } else if seen_commit {
                line.push(if self.edges_added > 0 { RIGHT_EDGE } else { EDGE });
                line.push(GAP);
            } else {
                line.push(EDGE);
                if self.chosen_merge_layout()? != 0 || index + 1 != self.commit_index {
                    line.push(if seen_first_parent { HORIZONTAL_EDGE } else { GAP });
                }
            }
            if column == first_parent {
                seen_first_parent = true;
            }
        }
        let phase = if self.is_mapping_correct() {
            TextGraphPhase::Padding
        } else {
            TextGraphPhase::Collapsing
        };
        self.set_phase(phase);
        Ok(line)
    }

    fn collapsing_line(&mut self) -> Result<String, Error> {
        let width = self.mapping.len();
        let previous = std::mem::replace(&mut self.mapping, vec![None; width]);
        let mut horizontal: Option<(usize, usize)> = None;
        let targets = previous
            .iter()
            .enumerate()
            .filter_map(|(slot, target)| target.map(|target| (slot, target)));
        for (slot, target) in targets {
            let home = target * COLUMN_WIDTH;
            if home > slot {
                return Err(invalid("graph collapse moves a column right"));
            }
            if home == slot {
                self.set_mapping(slot, Some(target))?;
                continue;
            }
            let left = slot - 1;
            let (edge, landing) = match self.mapping_at(left) {
                None => (slot, left),
                Some(neighbour) if neighbour == target => continue,
                Some(neighbour) => {
                    let landing = slot
                        .checked_sub(COLUMN_WIDTH)
                        .filter(|landing| neighbour > target && self.mapping_at(*landing).is_none())
                        .ok_or_else(|| invalid("graph collapse crosses an occupied column"))?;
                    (left, landing)
                }
            };
            self.set_mapping(landing, Some(target))?;
            if horizontal.is_none() {
                horizontal = Some((edge, target));
                for segment in (home + HORIZONTAL_EDGE_OFFSET..slot.saturating_sub(COLUMN_WIDTH))
                    .step_by(COLUMN_WIDTH)
                {
                    self.set_mapping(segment, Some(target))?;
                }
            }
        }
        self.old_mapping = self.mapping.clone();
        if self.mapping.last().is_some_and(Option::is_none) {
            self.mapping.pop();
        }
        let mut line = String::new();
        let mut used_horizontal = false;
        for slot in 0..self.mapping.len() {
            let target = match self.mapping_at(slot) {
                Some(target) => target,
                None => {
                    line.push(GAP);
                    continue;
                }
            };
            let home = target * COLUMN_WIDTH;
            if home == slot {
                line.push(EDGE);
            } else if horizontal
                .is_some_and(|(edge, edge_target)| target == edge_target && slot + 1 != edge)
            {
                if slot != home + HORIZONTAL_EDGE_OFFSET {
                    self.set_mapping(slot, None)?;
                }
                used_horizontal = true;
                line.push(HORIZONTAL_EDGE);
            } else {
                if used_horizontal && horizontal.is_some_and(|(edge, _)| slot < edge) {
                    self.set_mapping(slot, None)?;
                }
                line.push(LEFT_EDGE);
            }
        }
        if self.is_mapping_correct() {
            self.set_phase(TextGraphPhase::Padding);
        }
        Ok(line)
    }
}
