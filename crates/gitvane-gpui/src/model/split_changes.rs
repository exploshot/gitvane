use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use gitvane_core::split_suggestion::SplitSuggestion;
use shared_errors::{CommitSuggestionRefusal, Error, Result};
use shared_types::commit_suggestion::SuggestedCommitMessage;
use shared_types::split_changes::{SplitBlock, SplitBlocks, SplitCommit, SplitPlan};

use super::ComposerSnapshot;

const PARAGRAPH: &str = "\n\n";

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

fn written(text: &str, filled: &str) -> bool {
    !text.trim().is_empty() && text != filled
}

fn append(description: &mut String, more: &str) {
    if !description.trim().is_empty() {
        description.push_str(PARAGRAPH);
    }
    description.push_str(more);
}

impl SplitCard {
    fn empty(key: u64) -> Self {
        let text = ComposerSnapshot::default();
        let filled = ComposerSnapshot::default();
        Self { key, text, filled, blocks: BTreeSet::new() }
    }

    // A field the person wrote stays; an empty one, or one an earlier
    // suggestion filled, takes the new text.
    fn fill(&mut self, message: Option<SuggestedCommitMessage>) {
        let new = message.as_ref().map_or_else(ComposerSnapshot::default, ComposerSnapshot::from);
        let fields = [
            (&mut self.text.summary, &mut self.filled.summary, new.summary),
            (&mut self.text.description, &mut self.filled.description, new.description),
        ];
        for (text, filled, new) in fields {
            if !written(text, filled) {
                text.clone_from(&new);
                *filled = new;
            }
        }
    }

    fn typed(&self) -> bool {
        written(&self.text.summary, &self.filled.summary)
            || written(&self.text.description, &self.filled.description)
    }

    fn take_in(&mut self, joined: SplitCard) {
        if written(&joined.text.summary, &joined.filled.summary) {
            if written(&self.text.summary, &self.filled.summary) {
                append(&mut self.text.description, &joined.text.summary);
            } else {
                self.text.summary = joined.text.summary;
            }
        }
        if written(&joined.text.description, &joined.filled.description) {
            append(&mut self.text.description, &joined.text.description);
        }
        self.blocks.extend(joined.blocks);
    }
}

fn card(cards: &[SplitCard], key: u64) -> Option<&SplitCard> {
    cards.iter().find(|card| card.key == key)
}

fn holder(cards: &[SplitCard], block: u32) -> Option<u64> {
    cards.iter().find(|card| card.blocks.contains(&block)).map(|card| card.key)
}

fn card_or_new(cards: &mut Vec<SplitCard>, key: u64) -> Option<&mut SplitCard> {
    if card(cards, key).is_none() {
        cards.push(SplitCard::empty(key));
    }
    cards.iter_mut().find(|card| card.key == key)
}

fn order(cards: &[SplitCard], among: &[SplitCard]) -> Vec<u64> {
    cards.iter().map(|held| held.key).filter(|key| card(among, *key).is_some()).collect()
}

#[derive(Debug, Clone)]
struct Suggested {
    before: Vec<SplitCard>,
    applied: Vec<SplitCard>,
}

impl Suggested {
    // The arrangement from before the suggestion, with everything the
    // person changed since then kept.
    fn without(&self, now: &[SplitCard], blocks: &[SplitBlock]) -> Vec<SplitCard> {
        let (mut cards, dropped): (Vec<_>, Vec<_>) =
            self.before.iter().cloned().partition(|held| {
                card(&self.applied, held.key).is_none() || card(now, held.key).is_some()
            });
        let orphaned: BTreeSet<u32> = dropped.into_iter().flat_map(|held| held.blocks).collect();
        for current in now {
            let Some(base) = card(&self.applied, current.key) else {
                if card(&cards, current.key).is_none() {
                    cards.push(SplitCard { blocks: BTreeSet::new(), ..current.clone() });
                }
                continue;
            };
            let summary = current.text.summary != base.text.summary;
            let description = current.text.description != base.text.description;
            if !summary && !description {
                continue;
            }
            if let Some(kept) = card_or_new(&mut cards, current.key) {
                if summary {
                    kept.text.summary.clone_from(&current.text.summary);
                }
                if description {
                    kept.text.description.clone_from(&current.text.description);
                }
            }
        }
        for block in blocks.iter().map(|block| block.number) {
            let held = holder(now, block);
            if held == holder(&self.applied, block) && !orphaned.contains(&block) {
                continue;
            }
            for kept in &mut cards {
                kept.blocks.remove(&block);
            }
            if let Some(kept) = held.and_then(|key| card_or_new(&mut cards, key)) {
                kept.blocks.insert(block);
            }
        }
        if order(now, &self.applied) != order(&self.applied, now) {
            cards.sort_by_key(|kept| {
                let at = now.iter().position(|current| current.key == kept.key);
                (at.is_none(), at)
            });
        }
        cards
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
    suggested: Option<Suggested>,
    touched: bool,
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
            suggested: None,
            touched: false,
        }
    }

    pub fn relist(&mut self, listing: SplitBlocks) -> bool {
        if listing.fingerprint == self.listing.fingerprint {
            return false;
        }
        for card in &mut self.commits {
            card.blocks.clear();
        }
        if let Some(first) = self.commits.first_mut() {
            first.blocks.extend(listing.blocks.iter().map(|block| block.number));
        }
        self.selected.clear();
        self.suggested = None;
        self.listing = listing;
        self.touched
    }

    pub fn committed(&mut self, made: usize) {
        self.commits.drain(..made.min(self.commits.len()));
        self.touched = true;
    }

    pub fn can_undo_suggestion(&self) -> bool {
        self.suggested.is_some()
    }

    pub fn require_listing(&self, fingerprint: &str) -> Result<()> {
        if fingerprint != self.listing.fingerprint {
            let reason = CommitSuggestionRefusal::SplitChangesMoved;
            return Err(Error::CommitSuggestion { reason });
        }
        Ok(())
    }

    pub fn suggest(&mut self, fingerprint: &str, suggestion: SplitSuggestion) -> Result<()> {
        self.require_listing(fingerprint)?;
        let before = match &self.suggested {
            Some(suggested) => suggested.without(&self.commits, &self.listing.blocks),
            None => self.commits.clone(),
        };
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
        self.suggested = Some(Suggested { before, applied: self.commits.clone() });
        self.touched = true;
        self.selected.clear();
        Ok(())
    }

    fn new_card(&mut self) -> SplitCard {
        let key = self.next_key;
        self.next_key += 1;
        SplitCard::empty(key)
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
        self.touched = true;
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
                    self.commits[at - 1].take_in(joined);
                }
            }
            SplitAction::Remove(key) => self.commits.retain(|card| card.key != key),
            SplitAction::UndoSuggestion => {
                if let Some(suggested) = self.suggested.take() {
                    self.commits = suggested.without(&self.commits, &self.listing.blocks);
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

#[derive(Debug, Default)]
pub struct SplitPlans {
    kept: HashMap<PathBuf, SplitModel>,
}

impl SplitPlans {
    pub fn keep(&mut self, worktree: &Path, plan: Option<SplitModel>) {
        if let Some(plan) = plan.filter(|plan| plan.touched) {
            self.kept.insert(worktree.to_path_buf(), plan);
        }
    }

    pub fn resume(&mut self, worktree: &Path) -> Option<SplitModel> {
        self.kept.remove(worktree)
    }
}
