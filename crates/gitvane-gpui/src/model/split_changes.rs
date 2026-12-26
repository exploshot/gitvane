use std::collections::BTreeSet;

use gitvane_core::split_suggestion::SplitSuggestion;
use shared_errors::{CommitSuggestionRefusal, Error, Result};
use shared_types::commit_suggestion::SuggestedCommitMessage;
use shared_types::split_changes::{SplitBlock, SplitBlocks, SplitCommit, SplitPlan};

use super::ComposerSnapshot;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitBucket {
    Commit(u64),
    Rest,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SplitAction {
    Close,
    Rename(u64, String),
    Describe(u64, String),
    Detail(u64),
    Suggest,
    AllowSuggestion,
    CancelSuggestion,
    UndoSuggestion,
    Select(u32),
    MoveSelected(SplitBucket),
    Add,
    Up(u64),
    Down(u64),
    Join(u64),
    Remove(u64),
    Create,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitCard {
    pub key: u64,
    pub text: ComposerSnapshot,
    filled: ComposerSnapshot,
    pub blocks: BTreeSet<u32>,
}

impl SplitCard {
    // A field the person wrote stays; an empty one, or one an earlier
    // suggestion filled, takes the new text.
    fn fill(&mut self, message: Option<SuggestedCommitMessage>) {
        let new = message.as_ref().map_or_else(ComposerSnapshot::default, ComposerSnapshot::from);
        let fields = [
            (&mut self.text.summary, &mut self.filled.summary, new.summary),
            (&mut self.text.description, &mut self.filled.description, new.description),
        ];
        for (text, filled, new) in fields {
            if text.trim().is_empty() || text == filled {
                text.clone_from(&new);
                *filled = new;
            }
        }
    }

    fn typed(&self) -> bool {
        !self.text.is_blank() && self.text != self.filled
    }
}

#[derive(Debug, Clone, Copy)]
pub enum SplitRow<'a> {
    Commit { card: &'a SplitCard, first: bool, last: bool },
    Rest { blocks: usize },
    Block { block: &'a SplitBlock, selected: bool },
}

#[derive(Debug)]
pub struct SplitModel {
    listing: SplitBlocks,
    commits: Vec<SplitCard>,
    selected: BTreeSet<u32>,
    next_key: u64,
    detailed: u64,
    before_suggestion: Option<Vec<SplitCard>>,
}

impl SplitModel {
    pub fn new(listing: SplitBlocks, text: ComposerSnapshot) -> Self {
        let blocks = listing.blocks.iter().map(|block| block.number).collect();
        let filled = ComposerSnapshot::default();
        let first = SplitCard { key: 0, text, filled, blocks };
        Self {
            listing,
            commits: vec![first],
            selected: BTreeSet::new(),
            next_key: 1,
            detailed: 0,
            before_suggestion: None,
        }
    }

    pub fn relist(&mut self, listing: SplitBlocks) {
        if listing.fingerprint == self.listing.fingerprint {
            return;
        }
        for card in &mut self.commits {
            card.blocks.clear();
        }
        if let Some(first) = self.commits.first_mut() {
            first.blocks.extend(listing.blocks.iter().map(|block| block.number));
        }
        self.selected.clear();
        self.before_suggestion = None;
        self.listing = listing;
    }

    pub fn can_undo_suggestion(&self) -> bool {
        self.before_suggestion.is_some()
    }

    pub fn suggest(&mut self, fingerprint: &str, suggestion: SplitSuggestion) -> Result<()> {
        if fingerprint != self.listing.fingerprint {
            let reason = CommitSuggestionRefusal::SplitChangesMoved;
            return Err(Error::CommitSuggestion { reason });
        }
        self.before_suggestion = Some(self.commits.clone());
        let mut kept = std::mem::take(&mut self.commits).into_iter();
        for commit in suggestion.commits {
            let mut card = match kept.next() {
                Some(card) => card,
                None => self.new_card(),
            };
            card.fill(commit.message);
            card.blocks = commit.blocks.into_iter().collect();
            self.commits.push(card);
        }
        self.commits.extend(kept.filter(SplitCard::typed).map(|mut card| {
            card.blocks.clear();
            card
        }));
        self.selected.clear();
        Ok(())
    }

    fn new_card(&mut self) -> SplitCard {
        let key = self.next_key;
        self.next_key += 1;
        SplitCard {
            key,
            text: ComposerSnapshot::default(),
            filled: ComposerSnapshot::default(),
            blocks: BTreeSet::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.listing.blocks.is_empty()
    }

    pub fn commit_count(&self) -> usize {
        self.commits.len()
    }

    pub fn has_selection(&self) -> bool {
        !self.selected.is_empty()
    }

    pub fn detailed(&self) -> Option<&SplitCard> {
        self.position(self.detailed).and_then(|at| self.commits.get(at)).or(self.commits.first())
    }

    fn edit(&mut self, key: u64, change: impl FnOnce(&mut ComposerSnapshot)) {
        if let Some(card) = self.commits.iter_mut().find(|card| card.key == key) {
            change(&mut card.text);
            self.detailed = key;
        }
    }

    pub fn rows(&self) -> Vec<SplitRow<'_>> {
        let mut rows = Vec::new();
        let last = self.commits.len().checked_sub(1);
        for (position, card) in self.commits.iter().enumerate() {
            rows.push(SplitRow::Commit {
                card,
                first: position == 0,
                last: Some(position) == last,
            });
            rows.extend(self.blocks(|number| card.blocks.contains(&number)));
        }
        let rest: Vec<_> = self
            .blocks(|number| !self.commits.iter().any(|card| card.blocks.contains(&number)))
            .collect();
        rows.push(SplitRow::Rest { blocks: rest.len() });
        rows.extend(rest);
        rows
    }

    fn blocks<'a>(
        &'a self,
        holds: impl Fn(u32) -> bool + 'a,
    ) -> impl Iterator<Item = SplitRow<'a>> + 'a {
        self.listing.blocks.iter().filter(move |block| holds(block.number)).map(move |block| {
            SplitRow::Block { block, selected: self.selected.contains(&block.number) }
        })
    }

    fn position(&self, key: u64) -> Option<usize> {
        self.commits.iter().position(|card| card.key == key)
    }

    pub fn apply(&mut self, action: SplitAction) {
        match action {
            SplitAction::Rename(key, summary) => self.edit(key, |text| text.summary = summary),
            SplitAction::Describe(key, description) => {
                self.edit(key, |text| text.description = description)
            }
            SplitAction::Detail(key) => self.detailed = key,
            SplitAction::Select(number) => {
                if !self.selected.remove(&number) {
                    self.selected.insert(number);
                }
            }
            SplitAction::MoveSelected(bucket) => self.move_selected(bucket),
            SplitAction::Add => {
                let card = self.new_card();
                let key = card.key;
                self.commits.push(card);
                self.detailed = key;
                self.move_selected(SplitBucket::Commit(key));
            }
            SplitAction::Up(key) => {
                if let Some(above) = self.position(key).and_then(|at| at.checked_sub(1)) {
                    self.commits.swap(above, above + 1);
                }
            }
            SplitAction::Down(key) => {
                if let Some(at) = self.position(key).filter(|at| at + 1 < self.commits.len()) {
                    self.commits.swap(at, at + 1);
                }
            }
            SplitAction::Join(key) => {
                if let Some(at) = self.position(key).filter(|at| *at > 0) {
                    let joined = self.commits.remove(at);
                    self.commits[at - 1].blocks.extend(joined.blocks);
                }
            }
            SplitAction::Remove(key) => self.commits.retain(|card| card.key != key),
            SplitAction::UndoSuggestion => {
                if let Some(commits) = self.before_suggestion.take() {
                    self.commits = commits;
                    self.selected.clear();
                }
            }
            SplitAction::Close
            | SplitAction::Create
            | SplitAction::Suggest
            | SplitAction::AllowSuggestion
            | SplitAction::CancelSuggestion => {}
        }
    }

    fn move_selected(&mut self, bucket: SplitBucket) {
        if let SplitBucket::Commit(key) = bucket
            && self.position(key).is_none()
        {
            return;
        }
        let moved = std::mem::take(&mut self.selected);
        for card in &mut self.commits {
            card.blocks.retain(|number| !moved.contains(number));
            if bucket == SplitBucket::Commit(card.key) {
                card.blocks.extend(&moved);
            }
        }
    }

    pub fn plan(&self) -> Result<SplitPlan> {
        let commits = self
            .commits
            .iter()
            .map(|card| SplitCommit {
                message: card.text.message(),
                blocks: card.blocks.iter().copied().collect(),
            })
            .collect();
        let plan = SplitPlan { fingerprint: self.listing.fingerprint.clone(), commits };
        plan.validate()?;
        Ok(plan)
    }
}
