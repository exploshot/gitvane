use std::collections::{BTreeMap, BTreeSet};

use shared_errors::Result;

use crate::structural_identity::{BaseEntityId, ByteSpan, EntityKey, RegionIndex};
use crate::structural_match::{
    Budget, Flow, Halt, MAX_MATCH_COMPARISONS, SideMatching, StructuralMatchOutcome,
    TripletMatching, invalid_tree, match_structural_triplet_within, slot, slot_mut,
};
use crate::structural_parse::{
    BlobSide, MAX_STRUCTURAL_DEPTH, ParsedBlob, ParsedNode, ParsedTriplet, StructuralDecline,
    StructuralDeclineReason, StructuralLanguage,
};

pub const STRUCTURAL_MERGE_VERSION: u32 = 1;
pub const MERGE_BUDGET_FACTOR: usize = 2;
pub const MAX_MERGE_STEPS: usize = MERGE_BUDGET_FACTOR * MAX_MATCH_COMPARISONS;
pub const MAX_MERGE_DEPTH: usize = MAX_STRUCTURAL_DEPTH;
pub const SEPARATOR_TEXT: &str = ",";

const ROOT_NODE: usize = 0;
const LINE_FEED: u8 = b'\n';
const WORD_GAP: u8 = b' ';
const USE_DECLARATION_KIND: &str = "use_declaration";
const SCOPED_USE_LIST_KIND: &str = "scoped_use_list";
const USE_LIST_KIND: &str = "use_list";
const SCOPED_IDENTIFIER_KIND: &str = "scoped_identifier";
const IMPORT_SPECIFIER_KIND: &str = "import_specifier";
const IDENTIFIER_KIND: &str = "identifier";
const ARGUMENT_FIELD: &str = "argument";
const PATH_FIELD: &str = "path";
const LIST_FIELD: &str = "list";
const NAME_FIELD: &str = "name";

const RUST_ORDERED_KINDS: &[&str] = &[
    "source_file",
    "function_item",
    "function_signature_item",
    "impl_item",
    "trait_item",
    "mod_item",
    "struct_item",
    "enum_item",
    "union_item",
    "declaration_list",
    "field_declaration_list",
    "ordered_field_declaration_list",
    "enum_variant_list",
    "enum_variant",
    "block",
    "parameters",
    "use_declaration",
    "scoped_use_list",
    "const_item",
    "static_item",
    "type_item",
    "let_declaration",
    "field_declaration",
];
const RUST_KEYED_KINDS: &[&str] = &["use_list"];
const RUST_COMMA_KINDS: &[&str] = &[
    "parameters",
    "use_list",
    "enum_variant_list",
    "field_declaration_list",
    "ordered_field_declaration_list",
];
const RUST_GLUE_KINDS: &[&str] = &["line_comment", "block_comment", "attribute_item"];

const SCRIPT_ORDERED_KINDS: &[&str] = &[
    "program",
    "export_statement",
    "lexical_declaration",
    "variable_declaration",
    "variable_declarator",
    "function_declaration",
    "generator_function_declaration",
    "class_declaration",
    "abstract_class_declaration",
    "class_body",
    "public_field_definition",
    "interface_declaration",
    "interface_body",
    "object_type",
    "method_definition",
    "statement_block",
    "formal_parameters",
    "import_statement",
    "import_clause",
    "enum_declaration",
    "enum_body",
    "type_alias_declaration",
];
const SCRIPT_KEYED_KINDS: &[&str] = &["named_imports", "export_clause"];
const SCRIPT_COMMA_KINDS: &[&str] =
    &["formal_parameters", "named_imports", "export_clause", "enum_body"];
const SCRIPT_GLUE_KINDS: &[&str] = &["comment", "decorator"];

const JSON_ORDERED_KINDS: &[&str] = &["document", "array", "pair"];
const JSON_KEYED_KINDS: &[&str] = &["object"];
const JSON_COMMA_KINDS: &[&str] = &["array", "object"];
const JSON_GLUE_KINDS: &[&str] = &["comment"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provenance {
    Unchanged,
    Ours,
    Theirs,
    Both,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChildRole {
    Element,
    Glue,
    Token,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Separator {
    pub text: String,
    pub trailing: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Places {
    pub base: Option<usize>,
    pub ours: Option<usize>,
    pub theirs: Option<usize>,
}

impl Places {
    pub fn on(self, side: BlobSide) -> Option<usize> {
        match side {
            BlobSide::Base => self.base,
            BlobSide::Ours => self.ours,
            BlobSide::Theirs => self.theirs,
        }
    }

    fn with(mut self, side: BlobSide, node: usize) -> Self {
        match side {
            BlobSide::Base => self.base = Some(node),
            BlobSide::Ours => self.ours = Some(node),
            BlobSide::Theirs => self.theirs = Some(node),
        }
        self
    }

    fn matched(base: usize, ours: usize, theirs: usize) -> Self {
        Self { base: Some(base), ours: Some(ours), theirs: Some(theirs) }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergedChild {
    pub role: ChildRole,
    pub places: Places,
    pub node: MergedNode,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergedNode {
    Source {
        side: BlobSide,
        node: usize,
        provenance: Provenance,
    },
    Rebuilt {
        side: BlobSide,
        node: usize,
        children: Vec<MergedChild>,
        separator: Option<Separator>,
    },
    Conflict {
        conflict: usize,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictReason {
    BothEdited,
    KindChanged,
    DeleteEdit,
    MoveEdit,
    ConcurrentMove,
    ConcurrentReorder,
    InsertionOrder,
    DuplicateKey,
    Unrepresentable,
    NestingLimit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeConflict {
    pub reason: ConflictReason,
    pub base_entity: Option<BaseEntityId>,
    pub base: Option<ByteSpan>,
    pub ours: Option<ByteSpan>,
    pub theirs: Option<ByteSpan>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergePlan {
    version: u32,
    language: StructuralLanguage,
    root: MergedNode,
    conflicts: Vec<MergeConflict>,
    steps: usize,
}

impl MergePlan {
    pub fn version(&self) -> u32 {
        self.version
    }

    pub fn language(&self) -> StructuralLanguage {
        self.language
    }

    pub fn root(&self) -> &MergedNode {
        &self.root
    }

    pub fn conflicts(&self) -> &[MergeConflict] {
        &self.conflicts
    }

    pub fn steps(&self) -> usize {
        self.steps
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StructuralMergeOutcome {
    Merged(Box<MergePlan>),
    Conflicted(Box<MergePlan>),
    Declined(StructuralDecline),
}

pub fn merge_structural_triplet(
    path: &str,
    triplet: &ParsedTriplet,
) -> Result<StructuralMergeOutcome> {
    merge_structural_triplet_within(path, triplet, MAX_MERGE_STEPS)
}

pub fn merge_structural_triplet_within(
    path: &str,
    triplet: &ParsedTriplet,
    step_limit: usize,
) -> Result<StructuralMergeOutcome> {
    let matching = match match_structural_triplet_within(path, triplet, step_limit)? {
        StructuralMatchOutcome::Matched(matching) => matching,
        StructuralMatchOutcome::Declined(decline) => {
            return Ok(StructuralMergeOutcome::Declined(decline));
        }
    };
    let budget = Budget { limit: step_limit, used: matching.comparisons(), side: BlobSide::Base };
    match merge_matching(triplet, &matching, budget) {
        Ok(result) => {
            let plan = Box::new(MergePlan {
                version: STRUCTURAL_MERGE_VERSION,
                language: triplet.language,
                root: result.root,
                conflicts: result.conflicts,
                steps: result.steps,
            });
            Ok(if plan.conflicts.is_empty() {
                StructuralMergeOutcome::Merged(plan)
            } else {
                StructuralMergeOutcome::Conflicted(plan)
            })
        }
        Err(Halt::Exhausted(side)) => Ok(StructuralMergeOutcome::Declined(StructuralDecline {
            side: Some(side),
            reason: StructuralDeclineReason::ComparisonBudget,
        })),
        Err(Halt::Failed(error)) => Err(error),
    }
}

struct MergeResult {
    root: MergedNode,
    conflicts: Vec<MergeConflict>,
    steps: usize,
}

fn merge_matching<'a>(
    triplet: &'a ParsedTriplet,
    matching: &'a TripletMatching,
    mut budget: Budget,
) -> Flow<MergeResult> {
    let regions = matching.regions();
    let base = SideTree::new(&triplet.base, regions.base(), &mut budget)?;
    budget.side = BlobSide::Ours;
    let ours = SideTree::new(&triplet.ours, regions.ours(), &mut budget)?;
    let ours_links = Links::extended(matching.ours(), &base, &ours, &mut budget)?;
    budget.side = BlobSide::Theirs;
    let theirs = SideTree::new(&triplet.theirs, regions.theirs(), &mut budget)?;
    let theirs_links = Links::extended(matching.theirs(), &base, &theirs, &mut budget)?;
    budget.side = BlobSide::Base;
    let entity_ids = matching
        .ours()
        .entities()
        .iter()
        .map(|entity| (entity.base_node, entity.base_entity))
        .collect();
    let context = Context {
        grammar: grammar(triplet.language),
        base,
        ours,
        theirs,
        ours_links,
        theirs_links,
        entity_ids,
    };
    let mut state = State { budget, conflicts: Vec::new() };
    let moves = context.move_conflicts(&mut state)?;
    let mut merger = Merger { context, moves, state };
    let root = merger.merge(ROOT_NODE, ROOT_NODE, ROOT_NODE, 0)?;
    Ok(MergeResult { root, conflicts: merger.state.conflicts, steps: merger.state.budget.used })
}

#[derive(Clone, Copy)]
struct Grammar {
    ordered: &'static [&'static str],
    keyed: &'static [&'static str],
    comma: &'static [&'static str],
    glue: &'static [&'static str],
}

type KeyedGaps = BTreeMap<Option<ItemKey>, Vec<(ItemKey, MergedChild)>>;

fn listed(kinds: &[&str], kind: &str) -> bool {
    kinds.contains(&kind)
}

pub(crate) fn is_reflowed_list(kind: &str) -> bool {
    listed(RUST_KEYED_KINDS, kind) || listed(SCRIPT_KEYED_KINDS, kind)
}

pub(crate) fn is_glue(kind: &str) -> bool {
    [RUST_GLUE_KINDS, SCRIPT_GLUE_KINDS, JSON_GLUE_KINDS].iter().any(|kinds| listed(kinds, kind))
}

fn grammar(language: StructuralLanguage) -> Grammar {
    match language {
        StructuralLanguage::Rust => Grammar {
            ordered: RUST_ORDERED_KINDS,
            keyed: RUST_KEYED_KINDS,
            comma: RUST_COMMA_KINDS,
            glue: RUST_GLUE_KINDS,
        },
        StructuralLanguage::TypeScript
        | StructuralLanguage::Tsx
        | StructuralLanguage::VueScript => Grammar {
            ordered: SCRIPT_ORDERED_KINDS,
            keyed: SCRIPT_KEYED_KINDS,
            comma: SCRIPT_COMMA_KINDS,
            glue: SCRIPT_GLUE_KINDS,
        },
        StructuralLanguage::Json => Grammar {
            ordered: JSON_ORDERED_KINDS,
            keyed: JSON_KEYED_KINDS,
            comma: JSON_COMMA_KINDS,
            glue: JSON_GLUE_KINDS,
        },
    }
}

type Shape<'a> = (bool, Option<&'a str>, &'a str);
type Gap = Option<usize>;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum GlueSpot {
    Before(usize),
    Behind(usize),
    End(usize),
}

struct SideTree<'a> {
    blob: &'a ParsedBlob,
    children: Vec<Vec<usize>>,
    ends: Vec<usize>,
    entities: BTreeMap<usize, &'a EntityKey>,
    glue_spots: BTreeMap<usize, GlueSpot>,
    own_glue: BTreeMap<GlueSpot, Vec<usize>>,
}

impl<'a> SideTree<'a> {
    fn new(blob: &'a ParsedBlob, index: &'a RegionIndex, budget: &mut Budget) -> Flow<Self> {
        let count = blob.nodes.len();
        budget.spend(count)?;
        if count == 0 {
            return Err(invalid_tree().into());
        }
        let mut children = vec![Vec::new(); count];
        let mut ends: Vec<usize> = (1..=count).collect();
        for (position, node) in blob.nodes.iter().enumerate() {
            match node.parent {
                Some(parent) if parent < position => {
                    slot_mut(&mut children, parent)?.push(position)
                }
                None if position == ROOT_NODE => {}
                _ => return Err(invalid_tree().into()),
            }
        }
        for position in (1..count).rev() {
            let parent = slot(&blob.nodes, position)?.parent.ok_or_else(invalid_tree)?;
            let end = *slot(&ends, position)?;
            let parent_end = slot_mut(&mut ends, parent)?;
            *parent_end = (*parent_end).max(end);
        }
        let entities = index.entity_nodes().collect();
        let mut tree = Self {
            blob,
            children,
            ends,
            entities,
            glue_spots: BTreeMap::new(),
            own_glue: BTreeMap::new(),
        };
        for parent in 0..count {
            tree.assign_glue(parent)?;
        }
        Ok(tree)
    }

    fn assign_glue(&mut self, parent: usize) -> Result<()> {
        let (mut owner, mut run, mut spots) = (None, Vec::new(), Vec::new());
        for child in self.children(parent)?.iter().copied().map(Some).chain([None]) {
            if let Some(node) = child
                && (self.is_comma(node)? || is_glue(self.kind(node)?))
            {
                if !self.is_comma(node)? {
                    run.push(node);
                }
                continue;
            }
            let behind = self.glue_behind(owner, &run, child)?;
            for (index, glue) in run.drain(..).enumerate() {
                let spot = match (owner, child) {
                    (Some(owner), _) if index < behind => GlueSpot::Behind(owner),
                    (_, Some(next)) => GlueSpot::Before(next),
                    (_, None) => GlueSpot::End(parent),
                };
                spots.push((glue, spot));
            }
            owner = child;
        }
        for (glue, spot) in spots {
            self.glue_spots.insert(glue, spot);
            self.own_glue.entry(spot).or_default().push(glue);
        }
        Ok(())
    }

    fn glue_behind(
        &self,
        owner: Option<usize>,
        run: &[usize],
        next: Option<usize>,
    ) -> Result<usize> {
        let Some(mut left) = owner else {
            return Ok(0);
        };
        for (index, glue) in run.iter().enumerate() {
            if !self.same_line(left, *glue)? {
                return Ok(index);
            }
            left = *glue;
        }
        let shared_line = next.map(|next| self.same_line(left, next)).transpose()?;
        Ok(if shared_line == Some(true) { 0 } else { run.len() })
    }

    fn len(&self) -> usize {
        self.blob.nodes.len()
    }

    fn node(&self, position: usize) -> Result<&'a ParsedNode> {
        let blob: &'a ParsedBlob = self.blob;
        slot(&blob.nodes, position)
    }

    fn kind(&self, position: usize) -> Result<&'a str> {
        Ok(self.node(position)?.kind.as_str())
    }

    fn named(&self, position: usize) -> Result<bool> {
        Ok(self.node(position)?.named)
    }

    fn shape(&self, position: usize) -> Result<Shape<'a>> {
        let node = self.node(position)?;
        Ok((node.named, node.field.as_deref(), node.kind.as_str()))
    }

    fn parent(&self, position: usize) -> Result<Option<usize>> {
        Ok(self.node(position)?.parent)
    }

    fn children(&self, position: usize) -> Result<&[usize]> {
        Ok(slot(&self.children, position)?.as_slice())
    }

    fn text(&self, position: usize) -> Result<&'a [u8]> {
        let blob: &'a ParsedBlob = self.blob;
        let node = self.node(position)?;
        blob.source.get(node.span.clone()).ok_or_else(invalid_tree)
    }

    fn span(&self, position: usize) -> Result<ByteSpan> {
        let node = self.node(position)?;
        ByteSpan::new(node.span.start, node.span.end)
    }

    fn is_comma(&self, position: usize) -> Result<bool> {
        Ok(!self.named(position)? && self.text(position)? == SEPARATOR_TEXT.as_bytes())
    }

    fn entity_at(&self, position: usize) -> Option<&'a EntityKey> {
        self.entities.get(&position).copied()
    }

    fn same_line(&self, left: usize, right: usize) -> Result<bool> {
        let gap = self.node(left)?.span.end..self.node(right)?.span.start;
        let gap = self.blob.source.get(gap).ok_or_else(invalid_tree)?;
        Ok(!gap.contains(&LINE_FEED) && !self.text(left)?.ends_with(&[LINE_FEED]))
    }

    fn first_entity(&self, position: usize) -> Result<Option<&'a EntityKey>> {
        let end = *slot(&self.ends, position)?;
        if end <= position {
            return Err(invalid_tree());
        }
        Ok(self.entities.range(position..end).next().map(|(_, key)| *key))
    }

    fn field_child(&self, position: usize, field: &str) -> Result<Option<usize>> {
        for child in self.children(position)? {
            if self.node(*child)?.field.as_deref() == Some(field) {
                return Ok(Some(*child));
            }
        }
        Ok(None)
    }
}

#[derive(Default)]
struct Links {
    to_side: BTreeMap<usize, usize>,
    to_base: BTreeMap<usize, usize>,
}

impl Links {
    fn extended(
        matching: &SideMatching,
        base: &SideTree<'_>,
        side: &SideTree<'_>,
        budget: &mut Budget,
    ) -> Flow<Self> {
        let mut links = Self::default();
        for (base_node, side_node) in matching.node_pairs() {
            budget.spend(1)?;
            links.link(base_node, side_node)?;
        }
        if links.side_of(ROOT_NODE) != Some(ROOT_NODE) {
            links.link(ROOT_NODE, ROOT_NODE)?;
        }
        for base_node in 0..base.len() {
            budget.spend(1)?;
            if let Some(side_node) = links.side_of(base_node) {
                links.align_children(base, side, base_node, side_node, budget)?;
            }
        }
        Ok(links)
    }

    fn side_of(&self, base: usize) -> Option<usize> {
        self.to_side.get(&base).copied()
    }

    fn base_of(&self, side: usize) -> Option<usize> {
        self.to_base.get(&side).copied()
    }

    fn link(&mut self, base: usize, side: usize) -> Result<()> {
        if self.to_side.contains_key(&base) || self.to_base.contains_key(&side) {
            return Err(invalid_tree());
        }
        self.to_side.insert(base, side);
        self.to_base.insert(side, base);
        Ok(())
    }

    fn align_children(
        &mut self,
        base: &SideTree<'_>,
        side: &SideTree<'_>,
        base_node: usize,
        side_node: usize,
        budget: &mut Budget,
    ) -> Flow<()> {
        let mut groups: BTreeMap<Gap, (Vec<usize>, Vec<usize>)> = BTreeMap::new();
        let mut gap = None;
        for child in base.children(base_node)? {
            budget.spend(1)?;
            if base.is_comma(*child)? {
                continue;
            }
            match self.side_of(*child) {
                Some(partner) => {
                    if side.parent(partner)? == Some(side_node) {
                        gap = Some(*child);
                    }
                }
                None => {
                    if base.first_entity(*child)?.is_none() {
                        groups.entry(gap).or_default().0.push(*child);
                    }
                }
            }
        }
        let mut gap = None;
        for child in side.children(side_node)? {
            budget.spend(1)?;
            if side.is_comma(*child)? {
                continue;
            }
            match self.base_of(*child) {
                Some(partner) => {
                    if base.parent(partner)? == Some(base_node) {
                        gap = Some(partner);
                    }
                }
                None => {
                    if side.first_entity(*child)?.is_none() {
                        groups.entry(gap).or_default().1.push(*child);
                    }
                }
            }
        }
        for (bases, sides) in groups.values() {
            for (one, other) in aligned_pairs(base, side, bases, sides, budget)? {
                self.link(one, other)?;
            }
        }
        Ok(())
    }
}

fn compatible(one: &Shape<'_>, other: &Shape<'_>) -> bool {
    one.0 == other.0 && one.1 == other.1 && (one.2 == other.2 || one.1.is_some())
}

fn cell(row: usize, column: usize, width: usize) -> Result<usize> {
    row.checked_mul(width).and_then(|start| start.checked_add(column)).ok_or_else(invalid_tree)
}

fn aligned_pairs(
    base: &SideTree<'_>,
    side: &SideTree<'_>,
    bases: &[usize],
    sides: &[usize],
    budget: &mut Budget,
) -> Flow<Vec<(usize, usize)>> {
    if bases.is_empty() || sides.is_empty() {
        return Ok(Vec::new());
    }
    let (rows, columns) = (bases.len(), sides.len());
    let width = columns.checked_add(1).ok_or_else(invalid_tree)?;
    let cells = rows
        .checked_add(1)
        .and_then(|height| height.checked_mul(width))
        .ok_or(Halt::Exhausted(budget.side))?;
    budget.spend(cells)?;
    let base_shapes = bases.iter().map(|node| base.shape(*node)).collect::<Result<Vec<_>>>()?;
    let side_shapes = sides.iter().map(|node| side.shape(*node)).collect::<Result<Vec<_>>>()?;
    let mut table = vec![0_usize; cells];
    for row in (0..rows).rev() {
        for column in (0..columns).rev() {
            let value = if compatible(slot(&base_shapes, row)?, slot(&side_shapes, column)?) {
                slot(&table, cell(row + 1, column + 1, width)?)?.saturating_add(1)
            } else {
                let skip_base = *slot(&table, cell(row + 1, column, width)?)?;
                let skip_side = *slot(&table, cell(row, column + 1, width)?)?;
                skip_base.max(skip_side)
            };
            *slot_mut(&mut table, cell(row, column, width)?)? = value;
        }
    }
    let mut pairs = Vec::new();
    let (mut row, mut column) = (0, 0);
    while row < rows && column < columns {
        if compatible(slot(&base_shapes, row)?, slot(&side_shapes, column)?) {
            pairs.push((*slot(bases, row)?, *slot(sides, column)?));
            row += 1;
            column += 1;
        } else if slot(&table, cell(row + 1, column, width)?)?
            >= slot(&table, cell(row, column + 1, width)?)?
        {
            row += 1;
        } else {
            column += 1;
        }
    }
    Ok(pairs)
}

fn opposite(side: BlobSide) -> Result<BlobSide> {
    match side {
        BlobSide::Ours => Ok(BlobSide::Theirs),
        BlobSide::Theirs => Ok(BlobSide::Ours),
        BlobSide::Base => Err(invalid_tree()),
    }
}

fn provenance_of(side: BlobSide) -> Result<Provenance> {
    match side {
        BlobSide::Ours => Ok(Provenance::Ours),
        BlobSide::Theirs => Ok(Provenance::Theirs),
        BlobSide::Base => Err(invalid_tree()),
    }
}

fn collapse(text: &[u8]) -> Vec<u8> {
    let mut collapsed = Vec::with_capacity(text.len());
    for word in text.split(u8::is_ascii_whitespace).filter(|word| !word.is_empty()) {
        if !collapsed.is_empty() {
            collapsed.push(WORD_GAP);
        }
        collapsed.extend_from_slice(word);
    }
    collapsed
}

fn mark_both(node: &mut MergedNode) {
    match node {
        MergedNode::Source { provenance, .. } => *provenance = Provenance::Both,
        MergedNode::Rebuilt { .. } | MergedNode::Conflict { .. } => {}
    }
}

fn ordered_order(base: &[usize], ours: &[usize], theirs: &[usize]) -> Option<Vec<usize>> {
    if ours == theirs || theirs == base {
        Some(ours.to_vec())
    } else if ours == base {
        Some(theirs.to_vec())
    } else {
        None
    }
}

fn keyed_order(base: &[ItemKey], ours: &[ItemKey], theirs: &[ItemKey]) -> Vec<ItemKey> {
    if ours == base && theirs != base { theirs.to_vec() } else { ours.to_vec() }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum ItemKey {
    Entity(EntityKey),
    Group(Vec<u8>),
    Text(Vec<u8>),
}

impl ItemKey {
    fn comparison_bytes(&self) -> usize {
        match self {
            Self::Entity(key) => key.scope().iter().fold(
                key.kind().len().saturating_add(key.name().len()),
                |total, segment| {
                    total.saturating_add(segment.kind().len()).saturating_add(segment.name().len())
                },
            ),
            Self::Group(text) | Self::Text(text) => text.len(),
        }
    }
}

struct Item {
    side: BlobSide,
    node: usize,
    merged: MergedNode,
    key: Option<ItemKey>,
    role: ChildRole,
    places: Places,
}

impl Item {
    fn is_conflict(&self) -> bool {
        matches!(self.merged, MergedNode::Conflict { .. })
    }

    fn share(&mut self, theirs: usize) {
        mark_both(&mut self.merged);
        self.places = self.places.with(BlobSide::Theirs, theirs);
    }

    fn into_child(self) -> MergedChild {
        MergedChild { role: self.role, places: self.places, node: self.merged }
    }
}

fn has_conflict(items: &[Item]) -> bool {
    items.iter().any(Item::is_conflict)
}

fn partitionable(items: &[Item]) -> bool {
    let mut keyed = false;
    let mut glued = false;
    for item in items {
        match (&item.key, item.role) {
            (Some(_), _) => {
                keyed = true;
                glued = false;
            }
            (None, ChildRole::Token) if keyed && !glued => {}
            (None, ChildRole::Glue) => glued = true,
            _ => return false,
        }
    }
    !glued
}

#[derive(Default)]
struct Classified {
    anchors: Vec<usize>,
    gaps: BTreeMap<Gap, Vec<Item>>,
}

#[derive(Clone, Copy)]
struct Containers {
    base: usize,
    ours: usize,
    theirs: usize,
}

impl Containers {
    fn of(&self, side: BlobSide) -> usize {
        match side {
            BlobSide::Base => self.base,
            BlobSide::Ours => self.ours,
            BlobSide::Theirs => self.theirs,
        }
    }
}

#[derive(Default)]
struct Spans {
    base: Option<ByteSpan>,
    ours: Option<ByteSpan>,
    theirs: Option<ByteSpan>,
}

impl Spans {
    fn with(mut self, side: BlobSide, span: Option<ByteSpan>) -> Self {
        match side {
            BlobSide::Base => self.base = span,
            BlobSide::Ours => self.ours = span,
            BlobSide::Theirs => self.theirs = span,
        }
        self
    }
}

#[derive(Clone, Copy)]
enum Status {
    Gone,
    Home,
    Moved(usize),
}

#[derive(Clone, Copy)]
struct Placed {
    conflict: usize,
    host: BlobSide,
}

struct CommaLayout {
    commas: bool,
    regular: bool,
    trailing: bool,
}

enum Layout {
    Regular(Option<Separator>),
    Irregular,
}

struct ListTokens {
    side: BlobSide,
    leading: Vec<(usize, Places)>,
    trailing: Vec<(usize, Places)>,
}

impl ListTokens {
    fn wrap(self, elements: Vec<MergedChild>) -> Vec<MergedChild> {
        let side = self.side;
        let token = |(node, places): (usize, Places)| MergedChild {
            role: ChildRole::Token,
            places,
            node: MergedNode::Source { side, node, provenance: Provenance::Unchanged },
        };
        self.leading
            .into_iter()
            .map(token)
            .chain(elements)
            .chain(self.trailing.into_iter().map(token))
            .collect()
    }
}

#[derive(Default)]
struct Keyed {
    order: Vec<(ItemKey, usize)>,
    map: BTreeMap<ItemKey, usize>,
}

impl Keyed {
    fn anchor_order(&self, anchors: &BTreeSet<ItemKey>) -> Vec<ItemKey> {
        self.order
            .iter()
            .filter(|(key, _)| anchors.contains(key))
            .map(|(key, _)| key.clone())
            .collect()
    }

    fn node(&self, key: &ItemKey) -> Result<usize> {
        self.map.get(key).copied().ok_or_else(invalid_tree)
    }
}

#[derive(Clone, Copy)]
struct KeyedLists<'k> {
    own: &'k Keyed,
    base: &'k Keyed,
    other: &'k Keyed,
}

enum KeyedMerge {
    Children(Vec<MergedChild>),
    Conflict(ConflictReason),
}

struct UseView<'a> {
    prefix: Vec<u8>,
    frame: Vec<&'a [u8]>,
    list: Option<usize>,
    items: Vec<usize>,
}

struct State {
    budget: Budget,
    conflicts: Vec<MergeConflict>,
}

struct Context<'a> {
    grammar: Grammar,
    base: SideTree<'a>,
    ours: SideTree<'a>,
    theirs: SideTree<'a>,
    ours_links: Links,
    theirs_links: Links,
    entity_ids: BTreeMap<usize, BaseEntityId>,
}

impl<'a> Context<'a> {
    fn tree(&self, side: BlobSide) -> &SideTree<'a> {
        match side {
            BlobSide::Base => &self.base,
            BlobSide::Ours => &self.ours,
            BlobSide::Theirs => &self.theirs,
        }
    }

    fn links(&self, side: BlobSide) -> Result<&Links> {
        match side {
            BlobSide::Ours => Ok(&self.ours_links),
            BlobSide::Theirs => Ok(&self.theirs_links),
            BlobSide::Base => Err(invalid_tree()),
        }
    }

    fn linked(&self, base: usize, ours: usize, theirs: usize) -> bool {
        self.ours_links.side_of(base) == Some(ours)
            && self.theirs_links.side_of(base) == Some(theirs)
    }

    fn role(&self, side: BlobSide, position: usize) -> Result<ChildRole> {
        let tree = self.tree(side);
        if !tree.named(position)? {
            return Ok(ChildRole::Token);
        }
        Ok(if listed(self.grammar.glue, tree.kind(position)?) {
            ChildRole::Glue
        } else {
            ChildRole::Element
        })
    }

    fn span(&self, side: BlobSide, position: usize) -> Result<ByteSpan> {
        self.tree(side).span(position)
    }

    fn partner_span(&self, side: BlobSide, base_node: usize) -> Result<Option<ByteSpan>> {
        self.links(side)?.side_of(base_node).map(|partner| self.span(side, partner)).transpose()
    }

    fn same(
        &self,
        state: &mut State,
        left: (BlobSide, usize),
        right: (BlobSide, usize),
    ) -> Flow<bool> {
        let (one, other) = (self.tree(left.0), self.tree(right.0));
        let (one_text, other_text) = (one.text(left.1)?, other.text(right.1)?);
        state.budget.spend(one_text.len().min(other_text.len()).saturating_add(1))?;
        Ok(one.kind(left.1)? == other.kind(right.1)? && one_text == other_text)
    }

    fn enclosing_entity(&self, state: &mut State, scope: usize) -> Flow<Option<BaseEntityId>> {
        let mut node = Some(scope);
        while let Some(current) = node {
            state.budget.spend(1)?;
            if let Some(entity) = self.entity_ids.get(&current) {
                return Ok(Some(*entity));
            }
            node = self.base.parent(current)?;
        }
        Ok(None)
    }

    fn record(
        &self,
        state: &mut State,
        scope: usize,
        spans: Spans,
        reason: ConflictReason,
    ) -> Flow<usize> {
        let base_entity = self.enclosing_entity(state, scope)?;
        let index = state.conflicts.len();
        state.conflicts.push(MergeConflict {
            reason,
            base_entity,
            base: spans.base,
            ours: spans.ours,
            theirs: spans.theirs,
        });
        Ok(index)
    }

    fn status(&self, side: BlobSide, base_node: usize) -> Result<Status> {
        let links = self.links(side)?;
        let Some(partner) = links.side_of(base_node) else {
            return Ok(Status::Gone);
        };
        let side_parent = self.tree(side).parent(partner)?.ok_or_else(invalid_tree)?;
        let base_parent = self.base.parent(base_node)?.ok_or_else(invalid_tree)?;
        Ok(if links.side_of(base_parent) == Some(side_parent) {
            Status::Home
        } else {
            Status::Moved(side_parent)
        })
    }

    fn edited(&self, state: &mut State, side: BlobSide, base_node: usize) -> Flow<bool> {
        let partner = self.links(side)?.side_of(base_node).ok_or_else(invalid_tree)?;
        Ok(!self.same(state, (BlobSide::Base, base_node), (side, partner))?)
    }

    fn move_conflicts(&self, state: &mut State) -> Flow<BTreeMap<usize, Placed>> {
        let mut placed = BTreeMap::new();
        for base_node in (ROOT_NODE + 1)..self.base.len() {
            state.budget.spend(1)?;
            let ours = self.status(BlobSide::Ours, base_node)?;
            let theirs = self.status(BlobSide::Theirs, base_node)?;
            let verdict = match (ours, theirs) {
                (Status::Moved(one), Status::Moved(other)) => {
                    let destination = self.ours_links.base_of(one);
                    (destination.is_none() || destination != self.theirs_links.base_of(other))
                        .then_some((ConflictReason::ConcurrentMove, BlobSide::Ours))
                }
                (Status::Moved(_), Status::Gone) => {
                    Some((ConflictReason::DeleteEdit, BlobSide::Ours))
                }
                (Status::Gone, Status::Moved(_)) => {
                    Some((ConflictReason::DeleteEdit, BlobSide::Theirs))
                }
                (Status::Moved(_), Status::Home) => self
                    .edited(state, BlobSide::Theirs, base_node)?
                    .then_some((ConflictReason::MoveEdit, BlobSide::Ours)),
                (Status::Home, Status::Moved(_)) => self
                    .edited(state, BlobSide::Ours, base_node)?
                    .then_some((ConflictReason::MoveEdit, BlobSide::Theirs)),
                (Status::Gone | Status::Home, Status::Gone | Status::Home) => None,
            };
            if let Some((reason, host)) = verdict {
                let spans = Spans::default()
                    .with(BlobSide::Base, Some(self.base.span(base_node)?))
                    .with(BlobSide::Ours, self.partner_span(BlobSide::Ours, base_node)?)
                    .with(BlobSide::Theirs, self.partner_span(BlobSide::Theirs, base_node)?);
                let conflict = self.record(state, base_node, spans, reason)?;
                placed.insert(base_node, Placed { conflict, host });
            }
        }
        Ok(placed)
    }

    fn comma_layout(
        &self,
        state: &mut State,
        side: BlobSide,
        container: usize,
    ) -> Flow<CommaLayout> {
        let tree = self.tree(side);
        let mut layout = CommaLayout { commas: false, regular: true, trailing: false };
        let mut open = true;
        let mut glued = false;
        for child in tree.children(container)? {
            state.budget.spend(1)?;
            if tree.is_comma(*child)? {
                layout.regular &= !open && !glued;
                layout.commas = true;
                open = true;
                continue;
            }
            match self.role(side, *child)? {
                ChildRole::Token => {}
                ChildRole::Glue => {
                    layout.regular &= open;
                    glued = true;
                }
                ChildRole::Element => {
                    layout.regular &= open;
                    open = false;
                    glued = false;
                }
            }
        }
        layout.regular &= !glued;
        layout.trailing = layout.commas && open;
        Ok(layout)
    }

    fn separator(
        &self,
        state: &mut State,
        kind: &str,
        frames: &[(BlobSide, usize)],
    ) -> Flow<Layout> {
        let mut layouts = Vec::with_capacity(frames.len());
        for (side, container) in frames {
            layouts.push(self.comma_layout(state, *side, *container)?);
        }
        if !listed(self.grammar.comma, kind) && !layouts.iter().any(|layout| layout.commas) {
            return Ok(Layout::Regular(None));
        }
        if layouts.iter().any(|layout| !layout.regular) {
            return Ok(Layout::Irregular);
        }
        let trailing = match layouts.as_slice() {
            [ours, base, theirs] if ours.trailing != theirs.trailing => !base.trailing,
            [frame, ..] => frame.trailing,
            [] => return Err(invalid_tree().into()),
        };
        Ok(Layout::Regular(Some(Separator { text: SEPARATOR_TEXT.to_owned(), trailing })))
    }

    fn token_split(
        &self,
        state: &mut State,
        side: BlobSide,
        container: usize,
    ) -> Flow<Option<(Vec<usize>, Vec<usize>)>> {
        let tree = self.tree(side);
        let (mut leading, mut trailing) = (Vec::new(), Vec::new());
        let mut elements = false;
        for child in tree.children(container)? {
            state.budget.spend(1)?;
            if tree.is_comma(*child)? {
                continue;
            }
            match self.role(side, *child)? {
                ChildRole::Glue => return Ok(None),
                ChildRole::Element if !trailing.is_empty() => return Ok(None),
                ChildRole::Element => elements = true,
                ChildRole::Token if elements => trailing.push(*child),
                ChildRole::Token => leading.push(*child),
            }
        }
        if !elements && leading.len() > 1 {
            trailing = leading.split_off(1);
        }
        Ok(Some((leading, trailing)))
    }

    fn texts(&self, side: BlobSide, nodes: &[usize]) -> Result<Vec<&'a [u8]>> {
        nodes.iter().map(|node| self.tree(side).text(*node)).collect()
    }

    fn texts_equal(&self, state: &mut State, left: &[&[u8]], right: &[&[u8]]) -> Flow<bool> {
        let byte_count = |texts: &[&[u8]]| {
            texts.iter().fold(0usize, |total, text| total.saturating_add(text.len()))
        };
        let left_bytes = byte_count(left);
        let right_bytes = byte_count(right);
        state.budget.spend(left_bytes.saturating_add(right_bytes))?;
        Ok(left == right)
    }

    fn list_tokens(
        &self,
        state: &mut State,
        frames: &[(BlobSide, usize)],
    ) -> Flow<Option<ListTokens>> {
        let mut split = Vec::with_capacity(frames.len());
        for (side, container) in frames {
            let Some((leading, trailing)) = self.token_split(state, *side, *container)? else {
                return Ok(None);
            };
            split.push((*side, leading, trailing));
        }
        let (side, leading, trailing) = split.first().ok_or_else(invalid_tree)?;
        let (leading_texts, trailing_texts) =
            (self.texts(*side, leading)?, self.texts(*side, trailing)?);
        let mut leading_places = vec![Places::default(); leading.len()];
        let mut trailing_places = vec![Places::default(); trailing.len()];
        for (other_side, other_leading, other_trailing) in &split {
            let other_leading_texts = self.texts(*other_side, other_leading)?;
            if !self.texts_equal(state, &leading_texts, &other_leading_texts)? {
                return Ok(None);
            }
            let other_trailing_texts = self.texts(*other_side, other_trailing)?;
            if !self.texts_equal(state, &trailing_texts, &other_trailing_texts)? {
                return Ok(None);
            }
            for (places, node) in leading_places
                .iter_mut()
                .zip(other_leading)
                .chain(trailing_places.iter_mut().zip(other_trailing))
            {
                *places = places.with(*other_side, *node);
            }
        }
        Ok(Some(ListTokens {
            side: *side,
            leading: leading.iter().copied().zip(leading_places).collect(),
            trailing: trailing.iter().copied().zip(trailing_places).collect(),
        }))
    }

    fn list_items(&self, side: BlobSide, container: usize) -> Result<Vec<usize>> {
        let mut items = Vec::new();
        for child in self.tree(side).children(container)? {
            if self.role(side, *child)? == ChildRole::Element {
                items.push(*child);
            }
        }
        Ok(items)
    }

    fn item_key(&self, side: BlobSide, node: usize) -> Result<ItemKey> {
        let tree = self.tree(side);
        if let Some(key) = tree.entity_at(node) {
            return Ok(ItemKey::Entity(key.clone()));
        }
        if tree.kind(node)? == SCOPED_USE_LIST_KIND
            && let Some(path) = tree.field_child(node, PATH_FIELD)?
        {
            return Ok(ItemKey::Group(collapse(tree.text(path)?)));
        }
        if tree.kind(node)? == IMPORT_SPECIFIER_KIND
            && let Some(name) = tree.field_child(node, NAME_FIELD)?
        {
            return Ok(ItemKey::Text(collapse(tree.text(name)?)));
        }
        Ok(ItemKey::Text(collapse(tree.text(node)?)))
    }

    fn keyed(&self, state: &mut State, side: BlobSide, items: &[usize]) -> Flow<Option<Keyed>> {
        let mut keyed = Keyed::default();
        for item in items {
            state.budget.spend(self.tree(side).text(*item)?.len().saturating_add(1))?;
            let key = self.item_key(side, *item)?;
            if keyed.map.insert(key.clone(), *item).is_some() {
                return Ok(None);
            }
            keyed.order.push((key, *item));
        }
        Ok(Some(keyed))
    }

    fn keyed_gaps(
        &self,
        state: &mut State,
        scope: usize,
        side: BlobSide,
        lists: KeyedLists<'_>,
        anchors: &BTreeSet<ItemKey>,
    ) -> Flow<KeyedGaps> {
        let KeyedLists { own, base, other } = lists;
        let mut gaps: KeyedGaps = BTreeMap::new();
        let mut gap = None;
        for (key, node) in &own.order {
            state.budget.spend(1)?;
            if anchors.contains(key) {
                gap = Some(key.clone());
                continue;
            }
            let mut places = Places::default().with(side, *node);
            let merged = if let Some(base_node) = base.map.get(key) {
                if self.same(state, (BlobSide::Base, *base_node), (side, *node))? {
                    continue;
                }
                let spans = Spans::default()
                    .with(BlobSide::Base, Some(self.span(BlobSide::Base, *base_node)?))
                    .with(side, Some(self.span(side, *node)?));
                let conflict = self.record(state, *base_node, spans, ConflictReason::DeleteEdit)?;
                MergedNode::Conflict { conflict }
            } else if let Some(other_node) = other.map.get(key) {
                if side != BlobSide::Ours {
                    continue;
                }
                if self.same(state, (BlobSide::Ours, *node), (BlobSide::Theirs, *other_node))? {
                    places = places.with(BlobSide::Theirs, *other_node);
                    MergedNode::Source { side, node: *node, provenance: Provenance::Both }
                } else {
                    let spans = Spans::default()
                        .with(BlobSide::Ours, Some(self.span(BlobSide::Ours, *node)?))
                        .with(BlobSide::Theirs, Some(self.span(BlobSide::Theirs, *other_node)?));
                    let conflict =
                        self.record(state, scope, spans, ConflictReason::DuplicateKey)?;
                    MergedNode::Conflict { conflict }
                }
            } else {
                MergedNode::Source { side, node: *node, provenance: provenance_of(side)? }
            };
            let role = self.role(side, *node)?;
            gaps.entry(gap.clone())
                .or_default()
                .push((key.clone(), MergedChild { role, places, node: merged }));
        }
        Ok(gaps)
    }

    fn use_view(
        &self,
        state: &mut State,
        side: BlobSide,
        declaration: usize,
    ) -> Flow<Option<UseView<'a>>> {
        let tree = self.tree(side);
        let Some(argument) = tree.field_child(declaration, ARGUMENT_FIELD)? else {
            return Ok(None);
        };
        let mut frame = Vec::new();
        let inner: &[usize] =
            if tree.kind(argument)? == USE_LIST_KIND { &[] } else { tree.children(argument)? };
        let merged_fields = [PATH_FIELD, NAME_FIELD, LIST_FIELD].map(Some);
        for child in tree.children(declaration)?.iter().chain(inner) {
            if *child != argument && !merged_fields.contains(&tree.node(*child)?.field.as_deref()) {
                let text = tree.text(*child)?;
                state.budget.spend(text.len().saturating_add(1))?;
                frame.push(text);
            }
        }
        let (prefix, list, items) = match tree.kind(argument)? {
            SCOPED_USE_LIST_KIND => {
                let (Some(path), Some(list)) = (
                    tree.field_child(argument, PATH_FIELD)?,
                    tree.field_child(argument, LIST_FIELD)?,
                ) else {
                    return Ok(None);
                };
                let path_text = tree.text(path)?;
                state.budget.spend(path_text.len().saturating_add(1))?;
                (collapse(path_text), Some(list), self.list_items(side, list)?)
            }
            USE_LIST_KIND => {
                state.budget.spend(1)?;
                (Vec::new(), Some(argument), self.list_items(side, argument)?)
            }
            SCOPED_IDENTIFIER_KIND => {
                let (Some(path), Some(name)) = (
                    tree.field_child(argument, PATH_FIELD)?,
                    tree.field_child(argument, NAME_FIELD)?,
                ) else {
                    return Ok(None);
                };
                let path_text = tree.text(path)?;
                state.budget.spend(path_text.len().saturating_add(1))?;
                (collapse(path_text), None, vec![name])
            }
            IDENTIFIER_KIND => {
                state.budget.spend(1)?;
                (Vec::new(), None, vec![argument])
            }
            _ => return Ok(None),
        };
        Ok(Some(UseView { prefix, frame, list, items }))
    }

    fn rebuild_path(
        &self,
        state: &mut State,
        side: BlobSide,
        top: usize,
        target: usize,
        inner: MergedNode,
    ) -> Flow<MergedNode> {
        let tree = self.tree(side);
        let mut current = inner;
        let mut node = target;
        while node != top {
            let parent = tree.parent(node)?.ok_or_else(invalid_tree)?;
            let (mut children, mut rest) = (Vec::new(), Vec::new());
            let mut found = false;
            for child in tree.children(parent)? {
                state.budget.spend(1)?;
                if *child == node {
                    found = true;
                    continue;
                }
                let entry = MergedChild {
                    role: self.role(side, *child)?,
                    places: Places::default().with(side, *child),
                    node: MergedNode::Source {
                        side,
                        node: *child,
                        provenance: Provenance::Unchanged,
                    },
                };
                if found {
                    rest.push(entry);
                } else {
                    children.push(entry);
                }
            }
            if !found {
                return Err(invalid_tree().into());
            }
            children.push(MergedChild {
                role: self.role(side, node)?,
                places: Places::default().with(side, node),
                node: current,
            });
            children.extend(rest);
            current = MergedNode::Rebuilt { side, node: parent, children, separator: None };
            node = parent;
        }
        Ok(current)
    }

    fn item(&self, side: BlobSide, node: usize, merged: MergedNode) -> Result<Item> {
        Ok(Item {
            side,
            node,
            merged,
            key: self.tree(side).first_entity(node)?.cloned().map(ItemKey::Entity),
            role: self.role(side, node)?,
            places: Places::default().with(side, node),
        })
    }

    fn classify(
        &self,
        moves: &BTreeMap<usize, Placed>,
        state: &mut State,
        side: BlobSide,
        containers: Containers,
    ) -> Flow<Classified> {
        let other = opposite(side)?;
        let (tree, links) = (self.tree(side), self.links(side)?);
        let (other_tree, other_links) = (self.tree(other), self.links(other)?);
        let other_container = containers.of(other);
        let mut classified = Classified::default();
        let mut gap = None;
        for child in tree.children(containers.of(side))? {
            let child = *child;
            state.budget.spend(1)?;
            if tree.is_comma(child)? {
                continue;
            }
            let Some(base_node) = links.base_of(child) else {
                let merged =
                    MergedNode::Source { side, node: child, provenance: provenance_of(side)? };
                classified.gaps.entry(gap).or_default().push(self.item(side, child, merged)?);
                continue;
            };
            let partner = other_links.side_of(base_node);
            let partner_parent = partner.map(|node| other_tree.parent(node)).transpose()?.flatten();
            if partner_parent == Some(other_container) {
                classified.anchors.push(base_node);
                gap = Some(base_node);
                continue;
            }
            let merged = if self.base.parent(base_node)? == Some(containers.base) {
                if partner.is_some()
                    || self.same(state, (BlobSide::Base, base_node), (side, child))?
                {
                    continue;
                }
                let spans = Spans::default()
                    .with(BlobSide::Base, Some(self.base.span(base_node)?))
                    .with(side, Some(tree.span(child)?));
                let conflict = self.record(state, base_node, spans, ConflictReason::DeleteEdit)?;
                MergedNode::Conflict { conflict }
            } else if let Some(placed) = moves.get(&base_node) {
                if placed.host != side {
                    continue;
                }
                MergedNode::Conflict { conflict: placed.conflict }
            } else {
                MergedNode::Source { side, node: child, provenance: provenance_of(side)? }
            };
            classified.gaps.entry(gap).or_default().push(self.item(side, child, merged)?);
        }
        Ok(classified)
    }

    fn base_order(&self, state: &mut State, base: usize, anchors: &[usize]) -> Flow<Vec<usize>> {
        let anchored: BTreeSet<usize> = anchors.iter().copied().collect();
        let mut order = Vec::with_capacity(anchors.len());
        for child in self.base.children(base)? {
            state.budget.spend(1)?;
            if anchored.contains(child) {
                order.push(*child);
            }
        }
        Ok(order)
    }

    fn identical_items(&self, state: &mut State, one: &[Item], other: &[Item]) -> Flow<bool> {
        if one.len() != other.len() || has_conflict(one) || has_conflict(other) {
            return Ok(false);
        }
        for (left, right) in one.iter().zip(other) {
            if !self.same(state, (left.side, left.node), (right.side, right.node))? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn keeps_own_glue(
        &self,
        state: &mut State,
        children: &[MergedChild],
        containers: Containers,
    ) -> Flow<bool> {
        let mut owner = None;
        let mut run = Vec::new();
        for child in children.iter().map(Some).chain([None]) {
            state.budget.spend(1)?;
            if let Some(MergedChild { role: ChildRole::Glue, node, .. }) = child {
                let MergedNode::Source { side, node, .. } = node else {
                    return Err(invalid_tree().into());
                };
                let tree = self.tree(*side);
                let spot = tree.glue_spots.get(node).ok_or_else(invalid_tree)?;
                run.push((matches!(spot, GlueSpot::Behind(_)), tree.text(*node)?));
                continue;
            }
            let split = run.iter().take_while(|(behind, _)| *behind).count();
            let texts: Vec<&[u8]> = run.drain(..).map(|(_, text)| text).collect();
            let (behind, before) = texts.split_at(split);
            let (places, spot): (Places, fn(usize) -> GlueSpot) = match child {
                Some(child) => (self.all_places(child.places)?, GlueSpot::Before),
                None => {
                    let Containers { base, ours, theirs } = containers;
                    (Places::matched(base, ours, theirs), GlueSpot::End)
                }
            };
            let behind_kept = match owner {
                Some(owner) => self.is_own_glue(owner, GlueSpot::Behind, behind)?,
                None => behind.is_empty(),
            };
            if !behind_kept || !self.is_own_glue(places, spot, before)? {
                return Ok(false);
            }
            owner = Some(places);
        }
        Ok(true)
    }

    fn all_places(&self, mut places: Places) -> Result<Places> {
        for (side, other) in
            [(BlobSide::Ours, BlobSide::Theirs), (BlobSide::Theirs, BlobSide::Ours)]
        {
            if let (Some(node), None) = (places.on(side), places.base)
                && let Some(base) = self.links(side)?.base_of(node)
            {
                places = places.with(BlobSide::Base, base);
                if let Some(partner) = self.links(other)?.side_of(base) {
                    places = places.with(other, partner);
                }
            }
        }
        Ok(places)
    }

    fn is_own_glue(
        &self,
        places: Places,
        spot: fn(usize) -> GlueSpot,
        printed: &[&[u8]],
    ) -> Result<bool> {
        let own = |side| {
            let tree = self.tree(side);
            places
                .on(side)
                .map(|node| {
                    let glue = tree.own_glue.get(&spot(node)).into_iter().flatten();
                    glue.map(|node| tree.text(*node)).collect::<Result<Vec<_>>>()
                })
                .transpose()
        };
        let (base, ours, theirs) =
            (own(BlobSide::Base)?, own(BlobSide::Ours)?, own(BlobSide::Theirs)?);
        let merged = match (ours, theirs) {
            (Some(ours), Some(theirs)) if ours == theirs || base.as_ref() == Some(&theirs) => ours,
            (Some(ours), Some(theirs)) if base.as_ref() == Some(&ours) => theirs,
            (Some(own), None) | (None, Some(own)) => own,
            _ => return Ok(false),
        };
        Ok(merged == printed)
    }

    fn items_span(&self, items: &[Item]) -> Result<ByteSpan> {
        let first = items.first().ok_or_else(invalid_tree)?;
        let last = items.last().ok_or_else(invalid_tree)?;
        let start = self.span(first.side, first.node)?.start();
        ByteSpan::new(start, self.span(last.side, last.node)?.end())
    }

    fn join_gap(
        &self,
        state: &mut State,
        scope: usize,
        ours: Vec<Item>,
        theirs: Vec<Item>,
    ) -> Flow<Vec<MergedChild>> {
        if ours.is_empty()
            || theirs.is_empty()
            || has_conflict(&ours)
            || has_conflict(&theirs)
            || (partitionable(&ours) && partitionable(&theirs))
        {
            return Ok(ours.into_iter().chain(theirs).map(Item::into_child).collect());
        }
        let spans = Spans::default()
            .with(BlobSide::Ours, Some(self.items_span(&ours)?))
            .with(BlobSide::Theirs, Some(self.items_span(&theirs)?));
        let conflict = self.record(state, scope, spans, ConflictReason::InsertionOrder)?;
        Ok(vec![MergedChild {
            role: ChildRole::Element,
            places: Places::default(),
            node: MergedNode::Conflict { conflict },
        }])
    }

    fn merge_gaps(
        &self,
        state: &mut State,
        scope: usize,
        mut ours: BTreeMap<Gap, Vec<Item>>,
        mut theirs: BTreeMap<Gap, Vec<Item>>,
    ) -> Flow<BTreeMap<Gap, Vec<MergedChild>>> {
        let mut settled = Vec::new();
        for (gap, items) in &mut ours {
            if let Some(other) = theirs.get(gap)
                && self.identical_items(state, items, other)?
            {
                items.iter_mut().zip(other).for_each(|(item, twin)| item.share(twin.node));
                settled.push(*gap);
            }
        }
        for gap in &settled {
            theirs.remove(gap);
        }
        self.resolve_shared_keys(state, scope, &mut ours, &mut theirs)?;
        let gaps: BTreeSet<Gap> = ours.keys().chain(theirs.keys()).copied().collect();
        let mut merged = BTreeMap::new();
        for gap in gaps {
            let children = match (ours.remove(&gap), theirs.remove(&gap)) {
                (Some(one), Some(other)) => self.join_gap(state, scope, one, other)?,
                (Some(one), None) => one.into_iter().map(Item::into_child).collect(),
                (None, Some(other)) => other.into_iter().map(Item::into_child).collect(),
                (None, None) => return Err(invalid_tree().into()),
            };
            merged.insert(gap, children);
        }
        Ok(merged)
    }

    fn resolve_shared_keys(
        &self,
        state: &mut State,
        scope: usize,
        ours: &mut BTreeMap<Gap, Vec<Item>>,
        theirs: &mut BTreeMap<Gap, Vec<Item>>,
    ) -> Flow<()> {
        let ours_keys = key_positions(ours);
        let theirs_keys = key_positions(theirs);
        let mut ours_dropped = BTreeSet::new();
        let mut theirs_dropped = BTreeSet::new();
        let mut both = BTreeMap::new();
        let mut replaced = BTreeMap::new();
        for (key, ours_positions) in &ours_keys {
            state.budget.spend(1)?;
            let Some(theirs_positions) = theirs_keys.get(key) else {
                continue;
            };
            let first_ours = *ours_positions.first().ok_or_else(invalid_tree)?;
            let first_theirs = *theirs_positions.first().ok_or_else(invalid_tree)?;
            let ours_item = item_at(ours, first_ours)?;
            let theirs_item = item_at(theirs, first_theirs)?;
            let single = ours_positions.len() == 1 && theirs_positions.len() == 1;
            let same_text = self.same(
                state,
                (ours_item.side, ours_item.node),
                (theirs_item.side, theirs_item.node),
            )?;
            theirs_dropped.extend(theirs_positions.iter().copied());
            if single && same_text && first_ours.0 == first_theirs.0 {
                both.insert(first_ours, theirs_item.node);
                continue;
            }
            let reason = if single && same_text {
                ConflictReason::InsertionOrder
            } else {
                ConflictReason::DuplicateKey
            };
            let spans = Spans::default()
                .with(BlobSide::Ours, Some(self.span(ours_item.side, ours_item.node)?))
                .with(BlobSide::Theirs, Some(self.span(theirs_item.side, theirs_item.node)?));
            let conflict = self.record(state, scope, spans, reason)?;
            replaced.insert(first_ours, MergedNode::Conflict { conflict });
            ours_dropped.extend(ours_positions.iter().skip(1).copied());
        }
        for (gap, items) in ours.iter_mut() {
            let mut kept = Vec::with_capacity(items.len());
            for (index, mut item) in items.drain(..).enumerate() {
                if ours_dropped.contains(&(*gap, index)) {
                    continue;
                }
                if let Some(conflict) = replaced.remove(&(*gap, index)) {
                    item.merged = conflict;
                }
                if let Some(twin) = both.get(&(*gap, index)) {
                    item.share(*twin);
                }
                kept.push(item);
            }
            *items = kept;
        }
        for (gap, items) in theirs.iter_mut() {
            let kept = items
                .drain(..)
                .enumerate()
                .filter(|(index, _)| !theirs_dropped.contains(&(*gap, *index)))
                .map(|(_, item)| item)
                .collect();
            *items = kept;
        }
        if !replaced.is_empty() {
            return Err(invalid_tree().into());
        }
        ours.retain(|_, items| !items.is_empty());
        theirs.retain(|_, items| !items.is_empty());
        Ok(())
    }
}

fn key_positions(gaps: &BTreeMap<Gap, Vec<Item>>) -> BTreeMap<ItemKey, Vec<(Gap, usize)>> {
    let mut positions: BTreeMap<ItemKey, Vec<(Gap, usize)>> = BTreeMap::new();
    for (gap, items) in gaps {
        for (index, item) in items.iter().enumerate() {
            if let (Some(key), false) = (&item.key, item.is_conflict()) {
                positions.entry(key.clone()).or_default().push((*gap, index));
            }
        }
    }
    positions
}

fn item_at(gaps: &BTreeMap<Gap, Vec<Item>>, position: (Gap, usize)) -> Result<&Item> {
    let items = gaps.get(&position.0).ok_or_else(invalid_tree)?;
    slot(items, position.1)
}

struct Merger<'a> {
    context: Context<'a>,
    moves: BTreeMap<usize, Placed>,
    state: State,
}

impl Merger<'_> {
    fn merge(&mut self, base: usize, ours: usize, theirs: usize, depth: usize) -> Flow<MergedNode> {
        let context = &self.context;
        let state = &mut self.state;
        state.budget.spend(1)?;
        let base_ours = context.same(state, (BlobSide::Base, base), (BlobSide::Ours, ours))?;
        if context.same(state, (BlobSide::Ours, ours), (BlobSide::Theirs, theirs))? {
            let provenance = if base_ours { Provenance::Unchanged } else { Provenance::Both };
            return Ok(MergedNode::Source { side: BlobSide::Ours, node: ours, provenance });
        }
        if base_ours {
            return Ok(MergedNode::Source {
                side: BlobSide::Theirs,
                node: theirs,
                provenance: Provenance::Theirs,
            });
        }
        if context.same(state, (BlobSide::Base, base), (BlobSide::Theirs, theirs))? {
            return Ok(MergedNode::Source {
                side: BlobSide::Ours,
                node: ours,
                provenance: Provenance::Ours,
            });
        }
        if depth >= MAX_MERGE_DEPTH {
            return self.conflict_node(base, ours, theirs, ConflictReason::NestingLimit);
        }
        let kind = self.context.base.kind(base)?;
        if kind != self.context.ours.kind(ours)? || kind != self.context.theirs.kind(theirs)? {
            return self.conflict_node(base, ours, theirs, ConflictReason::KindChanged);
        }
        let depth = depth + 1;
        if kind == USE_DECLARATION_KIND
            && let Some(merged) = self.merge_use(base, ours, theirs, depth)?
        {
            return Ok(merged);
        }
        let grammar = self.context.grammar;
        if listed(grammar.keyed, kind) {
            return self.merge_keyed(base, ours, theirs, depth);
        }
        if listed(grammar.ordered, kind) && self.context.linked(base, ours, theirs) {
            return self.merge_ordered(base, ours, theirs, depth);
        }
        self.conflict_node(base, ours, theirs, ConflictReason::BothEdited)
    }

    fn conflict_node(
        &mut self,
        base: usize,
        ours: usize,
        theirs: usize,
        reason: ConflictReason,
    ) -> Flow<MergedNode> {
        let spans = Spans {
            base: Some(self.context.span(BlobSide::Base, base)?),
            ours: Some(self.context.span(BlobSide::Ours, ours)?),
            theirs: Some(self.context.span(BlobSide::Theirs, theirs)?),
        };
        let conflict = self.context.record(&mut self.state, base, spans, reason)?;
        Ok(MergedNode::Conflict { conflict })
    }

    fn merge_ordered(
        &mut self,
        base: usize,
        ours: usize,
        theirs: usize,
        depth: usize,
    ) -> Flow<MergedNode> {
        let kind = self.context.base.kind(base)?;
        let frames = [(BlobSide::Ours, ours), (BlobSide::Base, base), (BlobSide::Theirs, theirs)];
        let separator = match self.context.separator(&mut self.state, kind, &frames)? {
            Layout::Regular(separator) => separator,
            Layout::Irregular => {
                return self.conflict_node(base, ours, theirs, ConflictReason::Unrepresentable);
            }
        };
        let containers = Containers { base, ours, theirs };
        let ours_side =
            self.context.classify(&self.moves, &mut self.state, BlobSide::Ours, containers)?;
        let theirs_side =
            self.context.classify(&self.moves, &mut self.state, BlobSide::Theirs, containers)?;
        let base_anchors = self.context.base_order(&mut self.state, base, &ours_side.anchors)?;
        let Some(order) = ordered_order(&base_anchors, &ours_side.anchors, &theirs_side.anchors)
        else {
            return self.conflict_node(base, ours, theirs, ConflictReason::ConcurrentReorder);
        };
        let mut gaps =
            self.context.merge_gaps(&mut self.state, base, ours_side.gaps, theirs_side.gaps)?;
        let mut children = Vec::new();
        if let Some(start) = gaps.remove(&None) {
            children.extend(start);
        }
        for anchor in order {
            let ours_node = self.context.ours_links.side_of(anchor).ok_or_else(invalid_tree)?;
            let theirs_node = self.context.theirs_links.side_of(anchor).ok_or_else(invalid_tree)?;
            let role = self.context.role(BlobSide::Ours, ours_node)?;
            let node = self.merge(anchor, ours_node, theirs_node, depth)?;
            let places = Places::matched(anchor, ours_node, theirs_node);
            children.push(MergedChild { role, places, node });
            if let Some(gap) = gaps.remove(&Some(anchor)) {
                children.extend(gap);
            }
        }
        if !gaps.is_empty() {
            return Err(invalid_tree().into());
        }
        if self.state.conflicts.is_empty()
            && !self.context.keeps_own_glue(&mut self.state, &children, containers)?
        {
            return self.conflict_node(base, ours, theirs, ConflictReason::DeleteEdit);
        }
        Ok(MergedNode::Rebuilt { side: BlobSide::Ours, node: ours, children, separator })
    }

    fn merge_keyed(
        &mut self,
        base: usize,
        ours: usize,
        theirs: usize,
        depth: usize,
    ) -> Flow<MergedNode> {
        let kind = self.context.base.kind(base)?;
        let frames = [(BlobSide::Ours, ours), (BlobSide::Base, base), (BlobSide::Theirs, theirs)];
        let Some(tokens) = self.context.list_tokens(&mut self.state, &frames)? else {
            return self.conflict_node(base, ours, theirs, ConflictReason::Unrepresentable);
        };
        let separator = match self.context.separator(&mut self.state, kind, &frames)? {
            Layout::Regular(separator) => separator,
            Layout::Irregular => {
                return self.conflict_node(base, ours, theirs, ConflictReason::Unrepresentable);
            }
        };
        let base_items = self.context.list_items(BlobSide::Base, base)?;
        let ours_items = self.context.list_items(BlobSide::Ours, ours)?;
        let theirs_items = self.context.list_items(BlobSide::Theirs, theirs)?;
        match self.merge_items(base, &base_items, &ours_items, &theirs_items, depth)? {
            KeyedMerge::Conflict(reason) => self.conflict_node(base, ours, theirs, reason),
            KeyedMerge::Children(children) => Ok(MergedNode::Rebuilt {
                side: BlobSide::Ours,
                node: ours,
                children: tokens.wrap(children),
                separator,
            }),
        }
    }

    fn merge_items(
        &mut self,
        scope: usize,
        base_items: &[usize],
        ours_items: &[usize],
        theirs_items: &[usize],
        depth: usize,
    ) -> Flow<KeyedMerge> {
        let base_keys = self.context.keyed(&mut self.state, BlobSide::Base, base_items)?;
        let ours_keys = self.context.keyed(&mut self.state, BlobSide::Ours, ours_items)?;
        let theirs_keys = self.context.keyed(&mut self.state, BlobSide::Theirs, theirs_items)?;
        let (Some(base_keys), Some(ours_keys), Some(theirs_keys)) =
            (base_keys, ours_keys, theirs_keys)
        else {
            return Ok(KeyedMerge::Conflict(ConflictReason::DuplicateKey));
        };
        let anchors: BTreeSet<ItemKey> = base_keys
            .map
            .keys()
            .filter(|key| ours_keys.map.contains_key(*key) && theirs_keys.map.contains_key(*key))
            .cloned()
            .collect();
        let order = keyed_order(
            &base_keys.anchor_order(&anchors),
            &ours_keys.anchor_order(&anchors),
            &theirs_keys.anchor_order(&anchors),
        );
        let mut ours_gaps = self.context.keyed_gaps(
            &mut self.state,
            scope,
            BlobSide::Ours,
            KeyedLists { own: &ours_keys, base: &base_keys, other: &theirs_keys },
            &anchors,
        )?;
        let mut theirs_gaps = self.context.keyed_gaps(
            &mut self.state,
            scope,
            BlobSide::Theirs,
            KeyedLists { own: &theirs_keys, base: &base_keys, other: &ours_keys },
            &anchors,
        )?;
        let mut children = Vec::new();
        drain_gap(&mut self.state.budget, &mut ours_gaps, &mut theirs_gaps, &None, &mut children)?;
        for key in order {
            let ours_node = ours_keys.node(&key)?;
            let role = self.context.role(BlobSide::Ours, ours_node)?;
            let (base_node, theirs_node) = (base_keys.node(&key)?, theirs_keys.node(&key)?);
            let node = self.merge(base_node, ours_node, theirs_node, depth)?;
            let places = Places::matched(base_node, ours_node, theirs_node);
            children.push(MergedChild { role, places, node });
            drain_gap(
                &mut self.state.budget,
                &mut ours_gaps,
                &mut theirs_gaps,
                &Some(key),
                &mut children,
            )?;
        }
        if !ours_gaps.is_empty() || !theirs_gaps.is_empty() {
            return Err(invalid_tree().into());
        }
        Ok(KeyedMerge::Children(children))
    }

    fn merge_use(
        &mut self,
        base: usize,
        ours: usize,
        theirs: usize,
        depth: usize,
    ) -> Flow<Option<MergedNode>> {
        let base_view = self.context.use_view(&mut self.state, BlobSide::Base, base)?;
        let ours_view = self.context.use_view(&mut self.state, BlobSide::Ours, ours)?;
        let theirs_view = self.context.use_view(&mut self.state, BlobSide::Theirs, theirs)?;
        let (Some(base_view), Some(ours_view), Some(theirs_view)) =
            (base_view, ours_view, theirs_view)
        else {
            return Ok(None);
        };
        if base_view.prefix != ours_view.prefix
            || base_view.prefix != theirs_view.prefix
            || base_view.frame != ours_view.frame
            || base_view.frame != theirs_view.frame
        {
            return Ok(None);
        }
        let (side, declaration, list) = match (ours_view.list, theirs_view.list) {
            (Some(list), _) => (BlobSide::Ours, ours, list),
            (None, Some(list)) => (BlobSide::Theirs, theirs, list),
            (None, None) => return Ok(None),
        };
        let mut frames = vec![(side, list)];
        for (view_side, view) in [
            (BlobSide::Base, &base_view),
            (BlobSide::Ours, &ours_view),
            (BlobSide::Theirs, &theirs_view),
        ] {
            if let (Some(view_list), true) = (view.list, view_side != side) {
                frames.push((view_side, view_list));
            }
        }
        let Some(tokens) = self.context.list_tokens(&mut self.state, &frames)? else {
            return self
                .conflict_node(base, ours, theirs, ConflictReason::Unrepresentable)
                .map(Some);
        };
        let separator = match self.context.separator(&mut self.state, USE_LIST_KIND, &frames)? {
            Layout::Regular(separator) => separator,
            Layout::Irregular => {
                return self
                    .conflict_node(base, ours, theirs, ConflictReason::Unrepresentable)
                    .map(Some);
            }
        };
        let merged =
            self.merge_items(base, &base_view.items, &ours_view.items, &theirs_view.items, depth)?;
        match merged {
            KeyedMerge::Conflict(reason) => {
                self.conflict_node(base, ours, theirs, reason).map(Some)
            }
            KeyedMerge::Children(children) => {
                let inner = MergedNode::Rebuilt {
                    side,
                    node: list,
                    children: tokens.wrap(children),
                    separator,
                };
                self.context.rebuild_path(&mut self.state, side, declaration, list, inner).map(Some)
            }
        }
    }
}

fn drain_gap(
    budget: &mut Budget,
    ours: &mut BTreeMap<Option<ItemKey>, Vec<(ItemKey, MergedChild)>>,
    theirs: &mut BTreeMap<Option<ItemKey>, Vec<(ItemKey, MergedChild)>>,
    gap: &Option<ItemKey>,
    into: &mut Vec<MergedChild>,
) -> Flow<()> {
    let mut items = Vec::new();
    if let Some(children) = ours.remove(gap) {
        items.extend(children);
    }
    if let Some(children) = theirs.remove(gap) {
        items.extend(children);
    }
    let rounds = usize::try_from(usize::BITS - items.len().leading_zeros())
        .map_err(|_| Halt::Failed(invalid_tree()))?;
    let compared_bytes =
        items.iter().fold(0usize, |total, (key, _)| total.saturating_add(key.comparison_bytes()));
    budget.spend(compared_bytes.saturating_mul(rounds))?;
    items.sort_by(|left, right| left.0.cmp(&right.0));
    into.extend(items.into_iter().map(|(_, child)| child));
    Ok(())
}
