use std::cmp::{Ordering, Reverse};
use std::collections::{BTreeMap, BTreeSet};

use sha2::{Digest, Sha256};
use shared_errors::{Error, Result, StructuralIdentityRejection};

use crate::structural_identity::{
    BaseEntityId, EntityKey, RegionIndex, TripletRegions, base_entity_id, index_triplet,
};
use crate::structural_parse::{
    BlobSide, ParsedBlob, ParsedNode, ParsedTriplet, StructuralDecline, StructuralDeclineReason,
};

pub const STRUCTURAL_MATCH_VERSION: u32 = 1;
pub const MAX_MATCH_COMPARISONS: usize = 1_000_000;
pub const MAX_SIMILARITY_CANDIDATES: usize = 16;
pub const MIN_SIMILARITY_PERMILLE: usize = 600;
pub const MIN_IDENTICAL_HEIGHT: usize = 2;

const PERMILLE: usize = 1000;
const DICE_WEIGHT: usize = 2;
const LEAF_HEIGHT: usize = 1;
const ROOT_NODE: usize = 0;
const DIGEST_BYTES: usize = 32;
const NAMED_MARKER: u8 = 1;
const ANONYMOUS_MARKER: u8 = 0;
const FIELD_MARKER: u8 = 1;
const NO_FIELD_MARKER: u8 = 0;

type NodeDigest = [u8; DIGEST_BYTES];
type Token<'a> = (&'a str, &'a [u8]);
type Shape<'a> = (Option<&'a str>, &'a str, bool);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchEvidence {
    IdenticalSubtree,
    SameKey,
    Similarity { permille: usize },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    InPlace,
    Reordered,
    Reparented,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchDeclineReason {
    DuplicateKey,
    ContestedCandidate,
    TiedCandidates,
    CandidateOverflow,
    KeyCollision,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityMatch {
    pub side_key: EntityKey,
    pub side_node: usize,
    pub evidence: MatchEvidence,
    pub edited: bool,
    pub renamed: bool,
    pub placement: Placement,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntityMatchState {
    Matched(EntityMatch),
    Unmatched,
    Declined(MatchDeclineReason),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityOutcome {
    pub base_entity: BaseEntityId,
    pub base_node: usize,
    pub key: EntityKey,
    pub state: EntityMatchState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddedEntity {
    pub key: EntityKey,
    pub side_node: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SideMatching {
    nodes: BTreeMap<usize, usize>,
    entities: Vec<EntityOutcome>,
    added: Vec<AddedEntity>,
}

impl SideMatching {
    pub fn side_node(&self, base_node: usize) -> Option<usize> {
        self.nodes.get(&base_node).copied()
    }

    pub fn node_pairs(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.nodes.iter().map(|(base, side)| (*base, *side))
    }

    pub fn entities(&self) -> &[EntityOutcome] {
        &self.entities
    }

    pub fn entity(&self, key: &EntityKey) -> Option<&EntityOutcome> {
        let mut found = self.entities.iter().filter(|outcome| &outcome.key == key);
        match (found.next(), found.next()) {
            (Some(outcome), None) => Some(outcome),
            _ => None,
        }
    }

    pub fn added(&self) -> &[AddedEntity] {
        &self.added
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TripletMatching {
    version: u32,
    regions: TripletRegions,
    ours: SideMatching,
    theirs: SideMatching,
    comparisons: usize,
}

impl TripletMatching {
    pub fn version(&self) -> u32 {
        self.version
    }

    pub fn regions(&self) -> &TripletRegions {
        &self.regions
    }

    pub fn ours(&self) -> &SideMatching {
        &self.ours
    }

    pub fn theirs(&self) -> &SideMatching {
        &self.theirs
    }

    pub fn comparisons(&self) -> usize {
        self.comparisons
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StructuralMatchOutcome {
    Matched(Box<TripletMatching>),
    Declined(StructuralDecline),
}

pub fn match_structural_triplet(
    path: &str,
    triplet: &ParsedTriplet,
) -> Result<StructuralMatchOutcome> {
    match_structural_triplet_within(path, triplet, MAX_MATCH_COMPARISONS)
}

pub fn match_structural_triplet_within(
    path: &str,
    triplet: &ParsedTriplet,
    comparison_limit: usize,
) -> Result<StructuralMatchOutcome> {
    let mut budget = Budget { limit: comparison_limit, used: 0, side: BlobSide::Base };
    match match_indexed(path, triplet, &mut budget) {
        Ok((regions, ours, theirs)) => {
            Ok(StructuralMatchOutcome::Matched(Box::new(TripletMatching {
                version: STRUCTURAL_MATCH_VERSION,
                regions,
                ours,
                theirs,
                comparisons: budget.used,
            })))
        }
        Err(Halt::Exhausted(side)) => Ok(StructuralMatchOutcome::Declined(StructuralDecline {
            side: Some(side),
            reason: StructuralDeclineReason::ComparisonBudget,
        })),
        Err(Halt::Failed(error)) => Err(error),
    }
}

fn match_indexed(
    path: &str,
    triplet: &ParsedTriplet,
    budget: &mut Budget,
) -> Flow<(TripletRegions, SideMatching, SideMatching)> {
    for (side, blob) in [
        (BlobSide::Base, &triplet.base),
        (BlobSide::Ours, &triplet.ours),
        (BlobSide::Theirs, &triplet.theirs),
    ] {
        budget.side = side;
        budget.spend(blob.source.len().saturating_add(blob.nodes.len()))?;
    }
    let regions = index_triplet(path, triplet)?;
    let (ours, theirs) = match_sides(&regions, triplet, budget)?;
    Ok((regions, ours, theirs))
}

fn match_sides(
    regions: &TripletRegions,
    triplet: &ParsedTriplet,
    budget: &mut Budget,
) -> Flow<(SideMatching, SideMatching)> {
    budget.side = BlobSide::Base;
    budget.spend_sort(triplet.base.nodes.len())?;
    let base = Tree::new(&triplet.base, regions.base())?;
    budget.side = BlobSide::Ours;
    budget.spend_sort(triplet.ours.nodes.len())?;
    let ours_tree = Tree::new(&triplet.ours, regions.ours())?;
    budget.side = BlobSide::Theirs;
    budget.spend_sort(triplet.theirs.nodes.len())?;
    let theirs_tree = Tree::new(&triplet.theirs, regions.theirs())?;
    let mut ours = SideMatcher::new(&base, &ours_tree);
    let mut theirs = SideMatcher::new(&base, &theirs_tree);
    budget.side = BlobSide::Ours;
    ours.match_entities(budget)?;
    budget.side = BlobSide::Theirs;
    theirs.match_entities(budget)?;
    let ours_collisions = ours.collisions_with(&theirs)?;
    let theirs_collisions = theirs.collisions_with(&ours)?;
    ours.decline_collisions(&ours_collisions)?;
    theirs.decline_collisions(&theirs_collisions)?;
    budget.side = BlobSide::Ours;
    let ours = ours.finish(budget)?;
    budget.side = BlobSide::Theirs;
    let theirs = theirs.finish(budget)?;
    Ok((ours, theirs))
}

pub(crate) enum Halt {
    Exhausted(BlobSide),
    Failed(Error),
}

impl From<Error> for Halt {
    fn from(error: Error) -> Self {
        Self::Failed(error)
    }
}

pub(crate) type Flow<T> = std::result::Result<T, Halt>;
type IdenticalGroupKey = (Reverse<usize>, NodeDigest);
type IdenticalGroup = (Vec<usize>, Vec<usize>);

pub(crate) struct Budget {
    pub(crate) limit: usize,
    pub(crate) used: usize,
    pub(crate) side: BlobSide,
}

impl Budget {
    pub(crate) fn spend(&mut self, steps: usize) -> Flow<()> {
        let used = self.used.checked_add(steps).ok_or(Halt::Exhausted(self.side))?;
        if used > self.limit {
            return Err(Halt::Exhausted(self.side));
        }
        self.used = used;
        Ok(())
    }

    fn spend_sort(&mut self, items: usize) -> Flow<()> {
        self.spend_sort_weighted(items, items)
    }

    fn spend_sort_weighted(&mut self, items: usize, weight: usize) -> Flow<()> {
        let rounds = usize::try_from(usize::BITS - items.leading_zeros())
            .map_err(|_| Halt::Failed(invalid_tree()))?;
        self.spend(weight.checked_mul(rounds).ok_or(Halt::Exhausted(self.side))?)
    }
}

fn tokens_byte_len(tokens: &[Token<'_>]) -> usize {
    tokens.iter().map(|(kind, text)| kind.len() + text.len()).sum()
}

pub(crate) fn invalid_tree() -> Error {
    Error::StructuralIdentity { reason: StructuralIdentityRejection::NodeTreeInvalid }
}

pub(crate) fn slot<T>(items: &[T], position: usize) -> Result<&T> {
    items.get(position).ok_or_else(invalid_tree)
}

pub(crate) fn slot_mut<T>(items: &mut [T], position: usize) -> Result<&mut T> {
    items.get_mut(position).ok_or_else(invalid_tree)
}

fn hash_bytes(hasher: &mut Sha256, bytes: &[u8]) -> Result<()> {
    let length = u64::try_from(bytes.len()).map_err(|_| invalid_tree())?;
    hasher.update(length.to_le_bytes());
    hasher.update(bytes);
    Ok(())
}

fn leaf_text<'a>(blob: &'a ParsedBlob, node: &ParsedNode) -> Result<&'a [u8]> {
    blob.source.get(node.span.clone()).ok_or_else(invalid_tree)
}

struct EntitySlot<'a> {
    node: usize,
    key: &'a EntityKey,
    enclosing: Option<usize>,
}

struct Tree<'a> {
    blob: &'a ParsedBlob,
    children: Vec<Vec<usize>>,
    ends: Vec<usize>,
    heights: Vec<usize>,
    digests: Vec<NodeDigest>,
    entities: Vec<EntitySlot<'a>>,
    entity_of_node: BTreeMap<usize, usize>,
    by_key: BTreeMap<&'a EntityKey, Vec<usize>>,
}

impl<'a> Tree<'a> {
    fn new(blob: &'a ParsedBlob, index: &'a RegionIndex) -> Result<Self> {
        let count = blob.nodes.len();
        let mut children = vec![Vec::new(); count];
        for (position, node) in blob.nodes.iter().enumerate() {
            if let Some(parent) = node.parent {
                slot_mut(&mut children, parent)?.push(position);
            }
        }
        let mut ends = vec![0; count];
        let mut heights = vec![LEAF_HEIGHT; count];
        let mut digests = vec![[0; DIGEST_BYTES]; count];
        for position in (0..count).rev() {
            let node = slot(&blob.nodes, position)?;
            let mut hasher = Sha256::new();
            hash_bytes(&mut hasher, node.kind.as_bytes())?;
            hasher.update([if node.named { NAMED_MARKER } else { ANONYMOUS_MARKER }]);
            match &node.field {
                Some(field) => {
                    hasher.update([FIELD_MARKER]);
                    hash_bytes(&mut hasher, field.as_bytes())?;
                }
                None => hasher.update([NO_FIELD_MARKER]),
            }
            let kids = slot(&children, position)?;
            let mut end = position + 1;
            let mut height = LEAF_HEIGHT;
            if kids.is_empty() {
                hash_bytes(&mut hasher, leaf_text(blob, node)?)?;
            }
            for kid in kids {
                height = height.max(slot(&heights, *kid)? + 1);
                end = *slot(&ends, *kid)?;
                hasher.update(slot(&digests, *kid)?);
            }
            *slot_mut(&mut ends, position)? = end;
            *slot_mut(&mut heights, position)? = height;
            *slot_mut(&mut digests, position)? =
                NodeDigest::try_from(hasher.finalize().as_slice()).map_err(|_| invalid_tree())?;
        }
        let mut entities = Vec::new();
        let mut entity_of_node = BTreeMap::new();
        let mut by_key: BTreeMap<&'a EntityKey, Vec<usize>> = BTreeMap::new();
        for (ordinal, (node, key)) in index.entity_nodes().enumerate() {
            let enclosing = enclosing_entity(blob, &entity_of_node, node)?;
            entity_of_node.insert(node, ordinal);
            by_key.entry(key).or_default().push(ordinal);
            entities.push(EntitySlot { node, key, enclosing });
        }
        Ok(Self { blob, children, ends, heights, digests, entities, entity_of_node, by_key })
    }

    fn len(&self) -> usize {
        self.blob.nodes.len()
    }

    fn node(&self, position: usize) -> Result<&'a ParsedNode> {
        let blob = self.blob;
        slot(&blob.nodes, position)
    }

    fn children(&self, position: usize) -> Result<&[usize]> {
        slot(&self.children, position).map(Vec::as_slice)
    }

    fn end(&self, position: usize) -> Result<usize> {
        slot(&self.ends, position).copied()
    }

    fn digest(&self, position: usize) -> Result<NodeDigest> {
        slot(&self.digests, position).copied()
    }

    fn entity(&self, ordinal: usize) -> Result<&EntitySlot<'a>> {
        slot(&self.entities, ordinal)
    }

    fn entity_at_node(&self, position: usize) -> Result<&EntitySlot<'a>> {
        let ordinal = self.entity_of_node.get(&position).ok_or_else(invalid_tree)?;
        self.entity(*ordinal)
    }

    fn is_entity(&self, position: usize) -> bool {
        self.entity_of_node.contains_key(&position)
    }

    fn key_count(&self, key: &EntityKey) -> usize {
        self.by_key.get(key).map_or(0, Vec::len)
    }

    fn shape(&self, position: usize) -> Result<Shape<'a>> {
        let node = self.node(position)?;
        Ok((node.field.as_deref(), node.kind.as_str(), node.named))
    }

    fn tokens(&self, position: usize, budget: &mut Budget) -> Flow<Vec<Token<'a>>> {
        let end = self.end(position)?;
        budget.spend(end.checked_sub(position).ok_or_else(invalid_tree)?)?;
        let mut tokens = Vec::new();
        for leaf in position..end {
            if self.children(leaf)?.is_empty() {
                let node = self.node(leaf)?;
                tokens.push((node.kind.as_str(), leaf_text(self.blob, node)?));
            }
        }
        budget.spend_sort_weighted(tokens.len(), tokens_byte_len(&tokens))?;
        tokens.sort_unstable();
        Ok(tokens)
    }
}

fn enclosing_entity(
    blob: &ParsedBlob,
    entity_of_node: &BTreeMap<usize, usize>,
    position: usize,
) -> Result<Option<usize>> {
    let mut current = slot(&blob.nodes, position)?.parent;
    while let Some(ancestor) = current {
        if entity_of_node.contains_key(&ancestor) {
            return Ok(Some(ancestor));
        }
        current = slot(&blob.nodes, ancestor)?.parent;
    }
    Ok(None)
}

struct Pairs {
    forward: Vec<Option<usize>>,
    backward: Vec<Option<usize>>,
}

impl Pairs {
    fn side_of(&self, base: usize) -> Result<Option<usize>> {
        slot(&self.forward, base).copied()
    }

    fn base_of(&self, side: usize) -> Result<Option<usize>> {
        slot(&self.backward, side).copied()
    }

    fn link(&mut self, base: usize, side: usize) -> Result<()> {
        if self.side_of(base)?.is_some() || self.base_of(side)?.is_some() {
            return Err(invalid_tree());
        }
        *slot_mut(&mut self.forward, base)? = Some(side);
        *slot_mut(&mut self.backward, side)? = Some(base);
        Ok(())
    }

    fn unlink(&mut self, base: usize) -> Result<()> {
        let side = self.side_of(base)?.ok_or_else(invalid_tree)?;
        *slot_mut(&mut self.forward, base)? = None;
        *slot_mut(&mut self.backward, side)? = None;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pending {
    Open,
    Linked(MatchEvidence),
    Unmatched,
    Declined(MatchDeclineReason),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Origin {
    Base(usize),
    Added(usize),
}

#[derive(Debug, Clone, Copy)]
struct Similarity {
    shared: usize,
    total: usize,
}

impl Similarity {
    fn between<'t>(base: &[Token<'t>], side: &[Token<'t>], budget: &mut Budget) -> Flow<Self> {
        budget.spend(tokens_byte_len(base) + tokens_byte_len(side))?;
        let (mut left, mut right, mut shared) = (0, 0, 0);
        while let (Some(one), Some(other)) = (base.get(left), side.get(right)) {
            match one.cmp(other) {
                Ordering::Less => left += 1,
                Ordering::Greater => right += 1,
                Ordering::Equal => {
                    shared += 1;
                    left += 1;
                    right += 1;
                }
            }
        }
        Ok(Self { shared, total: base.len() + side.len() })
    }

    fn ratio_cmp(&self, other: &Self) -> Ordering {
        let this = self.shared as u128 * other.total as u128;
        let that = other.shared as u128 * self.total as u128;
        this.cmp(&that)
    }

    fn scaled_shared(&self) -> u128 {
        DICE_WEIGHT as u128 * self.shared as u128 * PERMILLE as u128
    }

    fn passes(&self) -> bool {
        self.scaled_shared() >= MIN_SIMILARITY_PERMILLE as u128 * self.total as u128
    }

    fn permille(&self) -> Result<usize> {
        let permille =
            self.scaled_shared().checked_div(self.total as u128).ok_or_else(invalid_tree)?;
        usize::try_from(permille).map_err(|_| invalid_tree())
    }
}

enum Best<K> {
    Nothing,
    Unique(K, Similarity),
    Tied,
}

fn unique_best<K: Copy>(scores: impl Iterator<Item = (K, Similarity)>) -> Best<K> {
    let mut best = Best::Nothing;
    let mut top: Option<Similarity> = None;
    for (candidate, similarity) in scores {
        let ordering = match &top {
            None => Ordering::Greater,
            Some(current) => similarity.ratio_cmp(current),
        };
        match ordering {
            Ordering::Greater => {
                top = Some(similarity);
                best = Best::Unique(candidate, similarity);
            }
            Ordering::Equal => best = Best::Tied,
            Ordering::Less => {}
        }
    }
    best
}

fn lis_lengths<T: Ord + Copy>(items: impl Iterator<Item = T>) -> Vec<usize> {
    let mut tails: Vec<T> = Vec::new();
    let mut lengths = Vec::new();
    for item in items {
        let position = tails.partition_point(|tail| *tail < item);
        match tails.get_mut(position) {
            Some(tail) => *tail = item,
            None => tails.push(item),
        }
        lengths.push(position + 1);
    }
    lengths
}

fn in_every_longest_run(values: &[usize]) -> Vec<bool> {
    let ending = lis_lengths(values.iter().copied());
    let mut starting = lis_lengths(values.iter().rev().map(|value| Reverse(*value)));
    starting.reverse();
    let longest = ending.iter().fold(0, |best, length| best.max(*length)) + 1;
    let on_run: Vec<Option<usize>> = ending
        .iter()
        .zip(&starting)
        .map(|(end, start)| (end + start == longest).then_some(*end))
        .collect();
    let mut per_rank: BTreeMap<usize, usize> = BTreeMap::new();
    for rank in on_run.iter().flatten() {
        *per_rank.entry(*rank).or_default() += 1;
    }
    on_run.iter().map(|rank| rank.is_some_and(|rank| per_rank.get(&rank) == Some(&1))).collect()
}

struct SideMatcher<'t, 'a> {
    base: &'t Tree<'a>,
    side: &'t Tree<'a>,
    pairs: Pairs,
    states: Vec<Pending>,
}

impl<'t, 'a> SideMatcher<'t, 'a> {
    fn new(base: &'t Tree<'a>, side: &'t Tree<'a>) -> Self {
        Self {
            base,
            side,
            pairs: Pairs { forward: vec![None; base.len()], backward: vec![None; side.len()] },
            states: vec![Pending::Open; base.entities.len()],
        }
    }

    fn match_entities(&mut self, budget: &mut Budget) -> Flow<()> {
        self.match_identical(budget)?;
        self.match_root()?;
        self.match_keys(budget)?;
        self.match_similar(budget)?;
        Ok(())
    }

    fn finish(mut self, budget: &mut Budget) -> Flow<SideMatching> {
        self.propagate(budget)?;
        self.classify(budget)
    }

    fn free_bases(&self, nodes: &[usize]) -> Result<Vec<usize>> {
        let mut free = Vec::new();
        for node in nodes {
            if self.pairs.side_of(*node)?.is_none() {
                free.push(*node);
            }
        }
        Ok(free)
    }

    fn free_sides(&self, nodes: &[usize]) -> Result<Vec<usize>> {
        let mut free = Vec::new();
        for node in nodes {
            if self.pairs.base_of(*node)?.is_none() {
                free.push(*node);
            }
        }
        Ok(free)
    }

    fn match_identical(&mut self, budget: &mut Budget) -> Flow<()> {
        let mut groups: BTreeMap<IdenticalGroupKey, IdenticalGroup> = BTreeMap::new();
        for (position, height) in self.base.heights.iter().enumerate() {
            if *height >= MIN_IDENTICAL_HEIGHT {
                let group = (Reverse(*height), self.base.digest(position)?);
                groups.entry(group).or_default().0.push(position);
            }
        }
        for (position, height) in self.side.heights.iter().enumerate() {
            if *height >= MIN_IDENTICAL_HEIGHT {
                let group = (Reverse(*height), self.side.digest(position)?);
                groups.entry(group).or_default().1.push(position);
            }
        }
        for (bases, sides) in groups.values() {
            budget.spend(bases.len() + sides.len())?;
            let free = (self.free_bases(bases)?, self.free_sides(sides)?);
            if let ([base], [side]) = (free.0.as_slice(), free.1.as_slice()) {
                self.link_identical(*base, *side, budget)?;
            }
        }
        Ok(())
    }

    fn same_node(
        &self,
        base: usize,
        side: usize,
        base_root: usize,
        side_root: usize,
    ) -> Result<bool> {
        let (one, other) = (self.base.node(base)?, self.side.node(side)?);
        let parent_offset =
            |parent: Option<usize>, root: usize| parent.map(|p| p.checked_sub(root));
        let same_shape = one.kind == other.kind
            && one.named == other.named
            && one.field == other.field
            && self.base.children(base)?.len() == self.side.children(side)?.len()
            && (base == base_root
                || parent_offset(one.parent, base_root) == parent_offset(other.parent, side_root));
        if !same_shape {
            return Ok(false);
        }
        if self.base.children(base)?.is_empty() {
            return Ok(leaf_text(self.base.blob, one)? == leaf_text(self.side.blob, other)?);
        }
        Ok(true)
    }

    fn link_identical(&mut self, base: usize, side: usize, budget: &mut Budget) -> Flow<bool> {
        let length = self.base.end(base)?.checked_sub(base).ok_or_else(invalid_tree)?;
        let side_length = self.side.end(side)?.checked_sub(side).ok_or_else(invalid_tree)?;
        if length != side_length {
            return Ok(false);
        }
        budget.spend(length)?;
        for offset in 0..length {
            let (one, other) = (base + offset, side + offset);
            if !self.same_node(one, other, base, side)?
                || self.pairs.side_of(one)?.is_some()
                || self.pairs.base_of(other)?.is_some()
            {
                return Ok(false);
            }
        }
        for offset in 0..length {
            self.pairs.link(base + offset, side + offset)?;
        }
        Ok(true)
    }

    fn match_root(&mut self) -> Result<()> {
        let same_kind = self.base.node(ROOT_NODE)?.kind == self.side.node(ROOT_NODE)?.kind;
        match (self.pairs.side_of(ROOT_NODE)?, self.pairs.base_of(ROOT_NODE)?) {
            (Some(ROOT_NODE), _) => Ok(()),
            (None, None) if same_kind => self.pairs.link(ROOT_NODE, ROOT_NODE),
            _ => Err(invalid_tree()),
        }
    }

    fn match_keys(&mut self, budget: &mut Budget) -> Flow<()> {
        let (base, side) = (self.base, self.side);
        for (ordinal, entity) in base.entities.iter().enumerate() {
            budget.spend(1)?;
            let pending = match self.pairs.side_of(entity.node)? {
                Some(side_node) => {
                    side.entity_at_node(side_node)?;
                    Pending::Linked(MatchEvidence::IdenticalSubtree)
                }
                None if base.key_count(entity.key) > 1 => {
                    Pending::Declined(MatchDeclineReason::DuplicateKey)
                }
                None => match side.by_key.get(entity.key).map(Vec::as_slice) {
                    None | Some([]) => Pending::Open,
                    Some([candidate]) => {
                        let side_node = side.entity(*candidate)?.node;
                        if self.pairs.base_of(side_node)?.is_some() {
                            Pending::Declined(MatchDeclineReason::ContestedCandidate)
                        } else {
                            self.pairs.link(entity.node, side_node)?;
                            Pending::Linked(MatchEvidence::SameKey)
                        }
                    }
                    Some(_) => Pending::Declined(MatchDeclineReason::DuplicateKey),
                },
            };
            *slot_mut(&mut self.states, ordinal)? = pending;
        }
        Ok(())
    }

    fn same_context(&self, base: &EntitySlot<'_>, side: &EntitySlot<'_>) -> Result<bool> {
        match (base.enclosing, side.enclosing) {
            (None, None) => Ok(true),
            (Some(outer), Some(side_outer)) => Ok(self.pairs.side_of(outer)? == Some(side_outer)),
            _ => Ok(false),
        }
    }

    fn match_similar(&mut self, budget: &mut Budget) -> Flow<()> {
        let (base, side) = (self.base, self.side);
        let mut levels: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for (ordinal, entity) in base.entities.iter().enumerate() {
            if *slot(&self.states, ordinal)? == Pending::Open {
                levels.entry(entity.key.scope().len()).or_default().push(ordinal);
            }
        }
        let mut eligible: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for (ordinal, entity) in side.entities.iter().enumerate() {
            if side.key_count(entity.key) == 1 && base.key_count(entity.key) == 0 {
                eligible.entry(entity.key.kind()).or_default().push(ordinal);
            }
        }
        let mut side_tokens: BTreeMap<usize, Vec<Token<'a>>> = BTreeMap::new();
        for ordinals in levels.values() {
            let mut scored: BTreeMap<usize, Vec<(usize, Similarity)>> = BTreeMap::new();
            for ordinal in ordinals {
                let entity = base.entity(*ordinal)?;
                let Some(pool) = eligible.get(entity.key.kind()) else {
                    *slot_mut(&mut self.states, *ordinal)? = Pending::Unmatched;
                    continue;
                };
                let mut candidates = Vec::new();
                for candidate in pool {
                    budget.spend(1)?;
                    let side_entity = side.entity(*candidate)?;
                    if self.pairs.base_of(side_entity.node)?.is_none()
                        && (side_entity.key.name() == entity.key.name()
                            || self.same_context(entity, side_entity)?)
                    {
                        candidates.push(*candidate);
                    }
                }
                if candidates.len() > MAX_SIMILARITY_CANDIDATES {
                    *slot_mut(&mut self.states, *ordinal)? =
                        Pending::Declined(MatchDeclineReason::CandidateOverflow);
                    continue;
                }
                if candidates.is_empty() {
                    *slot_mut(&mut self.states, *ordinal)? = Pending::Unmatched;
                    continue;
                }
                let base_tokens = base.tokens(entity.node, budget)?;
                let mut scores = Vec::new();
                for candidate in candidates {
                    let node = side.entity(candidate)?.node;
                    if let std::collections::btree_map::Entry::Vacant(vacant) =
                        side_tokens.entry(node)
                    {
                        vacant.insert(side.tokens(node, budget)?);
                    }
                    let tokens = side_tokens.get(&node).ok_or_else(invalid_tree)?;
                    let similarity = Similarity::between(&base_tokens, tokens, budget)?;
                    if similarity.passes() {
                        scores.push((candidate, similarity));
                    }
                }
                if scores.is_empty() {
                    *slot_mut(&mut self.states, *ordinal)? = Pending::Unmatched;
                } else {
                    scored.insert(*ordinal, scores);
                }
            }
            self.resolve_level(&scored, budget)?;
        }
        Ok(())
    }

    fn resolve_level(
        &mut self,
        scored: &BTreeMap<usize, Vec<(usize, Similarity)>>,
        budget: &mut Budget,
    ) -> Flow<()> {
        let mut decisions = Vec::new();
        for (ordinal, scores) in scored {
            budget.spend(scored.len())?;
            let decision = match unique_best(scores.iter().copied()) {
                Best::Nothing => Pending::Unmatched,
                Best::Tied => Pending::Declined(MatchDeclineReason::TiedCandidates),
                Best::Unique(candidate, similarity) => {
                    let rivals = scored.iter().filter_map(|(rival, list)| {
                        list.iter()
                            .find(|(scored_candidate, _)| *scored_candidate == candidate)
                            .map(|(_, rival_similarity)| (*rival, *rival_similarity))
                    });
                    match unique_best(rivals) {
                        Best::Unique(winner, _) if winner == *ordinal => {
                            decisions.push((*ordinal, candidate));
                            Pending::Linked(MatchEvidence::Similarity {
                                permille: similarity.permille()?,
                            })
                        }
                        Best::Unique(_, _) => {
                            Pending::Declined(MatchDeclineReason::ContestedCandidate)
                        }
                        Best::Tied => Pending::Declined(MatchDeclineReason::TiedCandidates),
                        Best::Nothing => return Err(invalid_tree().into()),
                    }
                }
            };
            *slot_mut(&mut self.states, *ordinal)? = decision;
        }
        for (ordinal, candidate) in decisions {
            let base_node = self.base.entity(ordinal)?.node;
            let side_node = self.side.entity(candidate)?.node;
            self.pairs.link(base_node, side_node)?;
        }
        Ok(())
    }

    fn side_key_of(&self, base_node: usize) -> Result<&'a EntityKey> {
        let side_node = self.pairs.side_of(base_node)?.ok_or_else(invalid_tree)?;
        Ok(self.side.entity_at_node(side_node)?.key)
    }

    fn produced_keys(&self) -> Result<BTreeMap<&'a EntityKey, BTreeSet<Origin>>> {
        let mut produced: BTreeMap<&'a EntityKey, BTreeSet<Origin>> = BTreeMap::new();
        for (ordinal, entity) in self.base.entities.iter().enumerate() {
            let key = match slot(&self.states, ordinal)? {
                Pending::Linked(_) => self.side_key_of(entity.node)?,
                Pending::Declined(_) => entity.key,
                Pending::Open | Pending::Unmatched => continue,
            };
            produced.entry(key).or_default().insert(Origin::Base(ordinal));
        }
        for entity in &self.side.entities {
            if self.pairs.base_of(entity.node)?.is_none() {
                produced.entry(entity.key).or_default().insert(Origin::Added(entity.node));
            }
        }
        Ok(produced)
    }

    fn collisions_with(&self, other: &SideMatcher<'t, 'a>) -> Result<Vec<usize>> {
        let produced = other.produced_keys()?;
        let mut collisions = Vec::new();
        for (ordinal, entity) in self.base.entities.iter().enumerate() {
            if !matches!(slot(&self.states, ordinal)?, Pending::Linked(_)) {
                continue;
            }
            let side_key = self.side_key_of(entity.node)?;
            let foreign = produced.get(side_key).is_some_and(|origins| {
                origins.iter().any(|origin| *origin != Origin::Base(ordinal))
            });
            if side_key != entity.key && foreign {
                collisions.push(ordinal);
            }
        }
        Ok(collisions)
    }

    fn decline_collisions(&mut self, collisions: &[usize]) -> Result<()> {
        for ordinal in collisions {
            let node = self.base.entity(*ordinal)?.node;
            self.pairs.unlink(node)?;
            *slot_mut(&mut self.states, *ordinal)? =
                Pending::Declined(MatchDeclineReason::KeyCollision);
        }
        Ok(())
    }

    fn propagate(&mut self, budget: &mut Budget) -> Flow<()> {
        let (base, side) = (self.base, self.side);
        let mut pending = BTreeSet::new();
        for position in 0..base.len() {
            if self.pairs.side_of(position)?.is_some() {
                pending.insert(position);
            }
        }
        while let Some(base_node) = pending.pop_first() {
            let side_node = self.pairs.side_of(base_node)?.ok_or_else(invalid_tree)?;
            let mut groups: BTreeMap<Shape<'a>, (Vec<usize>, Vec<usize>)> = BTreeMap::new();
            for child in base.children(base_node)? {
                if self.pairs.side_of(*child)?.is_none() && !base.is_entity(*child) {
                    groups.entry(base.shape(*child)?).or_default().0.push(*child);
                }
            }
            for child in side.children(side_node)? {
                if self.pairs.base_of(*child)?.is_none() && !side.is_entity(*child) {
                    groups.entry(side.shape(*child)?).or_default().1.push(*child);
                }
            }
            for (bases, sides) in groups.values() {
                budget.spend(bases.len() + sides.len())?;
                let mut by_digest: BTreeMap<NodeDigest, (Vec<usize>, Vec<usize>)> = BTreeMap::new();
                for child in bases {
                    by_digest.entry(base.digest(*child)?).or_default().0.push(*child);
                }
                for child in sides {
                    by_digest.entry(side.digest(*child)?).or_default().1.push(*child);
                }
                for (digest_bases, digest_sides) in by_digest.values() {
                    if let ([one], [other]) = (digest_bases.as_slice(), digest_sides.as_slice()) {
                        if self.link_identical(*one, *other, budget)? {
                            pending.insert(*one);
                        }
                    }
                }
                let rest = (self.free_bases(bases)?, self.free_sides(sides)?);
                if let ([one], [other]) = (rest.0.as_slice(), rest.1.as_slice()) {
                    self.pairs.link(*one, *other)?;
                    pending.insert(*one);
                }
            }
        }
        Ok(())
    }

    fn placement(
        &self,
        base_node: usize,
        side_node: usize,
        orders: &mut BTreeMap<usize, BTreeMap<usize, bool>>,
        budget: &mut Budget,
    ) -> Flow<Placement> {
        let base_parent = self.base.node(base_node)?.parent.ok_or_else(invalid_tree)?;
        let side_parent = self.side.node(side_node)?.parent.ok_or_else(invalid_tree)?;
        if self.pairs.side_of(base_parent)? != Some(side_parent) {
            return Ok(Placement::Reparented);
        }
        if let std::collections::btree_map::Entry::Vacant(vacant) = orders.entry(base_parent) {
            let mut siblings = Vec::new();
            let mut positions = Vec::new();
            for child in self.base.children(base_parent)? {
                if let Some(partner) = self.pairs.side_of(*child)? {
                    if self.side.node(partner)?.parent == Some(side_parent) {
                        siblings.push(*child);
                        positions.push(partner);
                    }
                }
            }
            budget.spend(positions.len())?;
            let stable = siblings.into_iter().zip(in_every_longest_run(&positions)).collect();
            vacant.insert(stable);
        }
        let stable = orders
            .get(&base_parent)
            .and_then(|order| order.get(&base_node))
            .ok_or_else(invalid_tree)?;
        Ok(if *stable { Placement::InPlace } else { Placement::Reordered })
    }

    fn classify(&self, budget: &mut Budget) -> Flow<SideMatching> {
        let mut orders = BTreeMap::new();
        let mut entities = Vec::with_capacity(self.base.entities.len());
        for (ordinal, entity) in self.base.entities.iter().enumerate() {
            budget.spend(1)?;
            let state = match *slot(&self.states, ordinal)? {
                Pending::Open => return Err(invalid_tree().into()),
                Pending::Unmatched => EntityMatchState::Unmatched,
                Pending::Declined(reason) => EntityMatchState::Declined(reason),
                Pending::Linked(evidence) => {
                    let side_node = self.pairs.side_of(entity.node)?.ok_or_else(invalid_tree)?;
                    let side_key = self.side.entity_at_node(side_node)?.key;
                    EntityMatchState::Matched(EntityMatch {
                        side_key: side_key.clone(),
                        side_node,
                        evidence,
                        edited: self.base.digest(entity.node)? != self.side.digest(side_node)?,
                        renamed: side_key.name() != entity.key.name(),
                        placement: self.placement(entity.node, side_node, &mut orders, budget)?,
                    })
                }
            };
            entities.push(EntityOutcome {
                base_entity: base_entity_id(ordinal)?,
                base_node: entity.node,
                key: entity.key.clone(),
                state,
            });
        }
        let mut added = Vec::new();
        for entity in &self.side.entities {
            if self.pairs.base_of(entity.node)?.is_none() {
                added.push(AddedEntity { key: entity.key.clone(), side_node: entity.node });
            }
        }
        let mut nodes = BTreeMap::new();
        for (base, side) in self.pairs.forward.iter().enumerate() {
            if let Some(side) = side {
                nodes.insert(base, *side);
            }
        }
        Ok(SideMatching { nodes, entities, added })
    }
}
