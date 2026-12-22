use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use shared_errors::Result;

use crate::structural_merge::{
    ChildRole, MergePlan, MergedChild, MergedNode, Places, STRUCTURAL_MERGE_VERSION, Separator,
    is_glue, is_reflowed_list,
};
use crate::structural_parse::{
    BlobSide, MAX_STRUCTURAL_BLOB_BYTES, ParsedBlob, ParsedNode, ParsedTriplet,
    StructuralDeclineReason, StructuralLanguage, StructuralParseOutcome, parse_structural_triplet,
};

const RUST_PATH: &str = "candidate.rs";
const TYPESCRIPT_PATH: &str = "candidate.ts";
const TSX_PATH: &str = "candidate.tsx";
const JSON_PATH: &str = "candidate.json";
const VUE_PATH: &str = "candidate.vue";
const COMMA: &[u8] = b",";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrintDeclineReason {
    OverlappingSpans,
    AmbiguousLayout,
    MalformedPlan,
    UnresolvedConflict,
    SyntaxRegression,
    ReparseDeclined,
    Unproven,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrintOutcome {
    Printed(Vec<u8>),
    Declined(PrintDeclineReason),
}

type PrintResult<T> = std::result::Result<T, PrintDeclineReason>;
type Gap = Vec<u8>;

const CHANGED_SIDES: [BlobSide; 2] = [BlobSide::Ours, BlobSide::Theirs];
const ROOT_PLACES: Places = Places { base: Some(0), ours: Some(0), theirs: Some(0) };
const LIST_ITEM_GAP: &[u8] = b" ";
const LINE_FEED: u8 = b'\n';
const FILE_EDGE: &[u8] = b"\0";

pub fn print_merge_plan(triplet: &ParsedTriplet, plan: &MergePlan) -> Result<PrintOutcome> {
    if !plan.conflicts().is_empty() {
        return Ok(PrintOutcome::Declined(PrintDeclineReason::UnresolvedConflict));
    }
    if plan.version() != STRUCTURAL_MERGE_VERSION || plan.language() != triplet.language {
        return Ok(PrintOutcome::Declined(PrintDeclineReason::MalformedPlan));
    }
    let root = match plan.root() {
        MergedNode::Source { node, .. } | MergedNode::Rebuilt { node, .. } if *node == 0 => {
            plan.root()
        }
        MergedNode::Conflict { .. } => {
            return Ok(PrintOutcome::Declined(PrintDeclineReason::UnresolvedConflict));
        }
        _ => return Ok(PrintOutcome::Declined(PrintDeclineReason::MalformedPlan)),
    };
    let printer = Printer::new(triplet);
    let printed = match printer.document(root) {
        Ok(printed) => printed,
        Err(reason) => return Ok(PrintOutcome::Declined(reason)),
    };
    let candidate = &printed.bytes;
    if candidate.len() > MAX_STRUCTURAL_BLOB_BYTES {
        return Ok(PrintOutcome::Declined(PrintDeclineReason::ReparseDeclined));
    }
    let path = match triplet.language {
        StructuralLanguage::Rust => RUST_PATH,
        StructuralLanguage::TypeScript => TYPESCRIPT_PATH,
        StructuralLanguage::Tsx => TSX_PATH,
        StructuralLanguage::Json => JSON_PATH,
        StructuralLanguage::VueScript => VUE_PATH,
    };
    match parse_structural_triplet(path, candidate, candidate, candidate)? {
        StructuralParseOutcome::Parsed(reparsed) => {
            Ok(match printer.prove(&printed, &reparsed.ours) {
                Ok(()) => PrintOutcome::Printed(printed.bytes),
                Err(reason) => PrintOutcome::Declined(reason),
            })
        }
        StructuralParseOutcome::Declined(decline) => {
            let reason = match decline.reason {
                StructuralDeclineReason::MalformedSyntax
                | StructuralDeclineReason::DuplicateJsonKey => PrintDeclineReason::SyntaxRegression,
                _ => PrintDeclineReason::ReparseDeclined,
            };
            Ok(PrintOutcome::Declined(reason))
        }
    }
}

fn settle<T: PartialEq>(
    base: Option<T>,
    ours: Option<T>,
    theirs: Option<T>,
) -> PrintResult<Option<T>> {
    match (ours, theirs) {
        (Some(ours), Some(theirs)) => {
            if ours == theirs || base.as_ref() == Some(&theirs) {
                Ok(Some(ours))
            } else if base.as_ref() == Some(&ours) {
                Ok(Some(theirs))
            } else {
                Err(PrintDeclineReason::AmbiguousLayout)
            }
        }
        (ours, theirs) => Ok(ours.or(theirs)),
    }
}

fn lines_without_commas(source: &[u8]) -> Vec<Vec<u8>> {
    source
        .split(|byte| *byte == LINE_FEED)
        .map(|line| line.iter().copied().filter(|byte| !COMMA.contains(byte)).collect())
        .collect()
}

fn line_steps(lines: &[Vec<u8>]) -> Vec<(&[u8], &[u8], usize)> {
    let mut steps = Vec::new();
    let (mut left, mut blank_lines) = (FILE_EDGE, 0_usize);
    for line in lines.iter().map(Vec::as_slice).chain([FILE_EDGE]) {
        if line.iter().all(u8::is_ascii_whitespace) {
            blank_lines += 1;
        } else {
            steps.push((left, line, blank_lines));
            (left, blank_lines) = (line, 0);
        }
    }
    steps
}

#[derive(Default)]
struct Printed<'a> {
    bytes: Vec<u8>,
    leaves: Vec<&'a [u8]>,
    joined_items: BTreeSet<usize>,
}

struct Siblings {
    matched: BTreeMap<usize, Places>,
    printed: BTreeSet<(BlobSide, usize)>,
}

impl Siblings {
    fn new(children: &[MergedChild]) -> PrintResult<Self> {
        let mut siblings = Self { matched: BTreeMap::new(), printed: BTreeSet::new() };
        for places in children.iter().map(|child| child.places) {
            if let Some(base) = places.base {
                siblings.matched.insert(base, places);
            }
            for side in CHANGED_SIDES {
                if let Some(node) = places.on(side)
                    && !siblings.printed.insert((side, node))
                {
                    return Err(PrintDeclineReason::OverlappingSpans);
                }
            }
        }
        Ok(siblings)
    }

    fn paired(&self, side: BlobSide, base: usize, node: usize) -> bool {
        match self.matched.get(&base) {
            Some(places) => places.on(side) == Some(node),
            None => !self.printed.contains(&(side, node)),
        }
    }
}

struct SideLayout<'a> {
    blob: &'a ParsedBlob,
    first: BTreeMap<usize, usize>,
    last: BTreeMap<usize, usize>,
    next: BTreeMap<usize, usize>,
    previous: BTreeMap<usize, usize>,
}

impl<'a> SideLayout<'a> {
    fn new(blob: &'a ParsedBlob) -> Self {
        let mut layout = Self {
            blob,
            first: BTreeMap::new(),
            last: BTreeMap::new(),
            next: BTreeMap::new(),
            previous: BTreeMap::new(),
        };
        for (index, node) in blob.nodes.iter().enumerate() {
            let Some(parent) = node.parent else {
                continue;
            };
            if !node.named && blob.source.get(node.span.clone()) == Some(COMMA) {
                continue;
            }
            match layout.last.insert(parent, index) {
                Some(left) => {
                    layout.next.insert(left, index);
                    layout.previous.insert(index, left);
                }
                None => {
                    layout.first.insert(parent, index);
                }
            }
        }
        layout
    }

    fn node(&self, node: usize) -> PrintResult<&'a ParsedNode> {
        self.blob.nodes.get(node).ok_or(PrintDeclineReason::MalformedPlan)
    }

    fn text(&self, range: Range<usize>) -> PrintResult<&'a [u8]> {
        self.blob.source.get(range).ok_or(PrintDeclineReason::OverlappingSpans)
    }

    fn leaves(&self, node: usize, into: &mut Vec<&'a [u8]>) -> PrintResult<()> {
        let own = self.node(node)?;
        let mut child = self.first.get(&node).copied().filter(|_| !is_glue(&own.kind));
        if child.is_none() {
            let text = self.text(own.span.clone())?;
            if !text.iter().all(u8::is_ascii_whitespace) {
                into.push(text);
            }
        }
        while let Some(node) = child {
            self.leaves(node, into)?;
            child = self.next.get(&node).copied();
        }
        Ok(())
    }

    fn before_node(&self, node: usize) -> PrintResult<&'a [u8]> {
        self.text(0..self.node(node)?.span.start)
    }

    fn after_node(&self, node: usize) -> PrintResult<&'a [u8]> {
        self.text(self.node(node)?.span.end..self.blob.source.len())
    }

    fn leading(&self, node: usize) -> PrintResult<&'a [u8]> {
        let span = &self.node(node)?.span;
        match self.first.get(&node) {
            Some(first) => self.text(span.start..self.node(*first)?.span.start),
            None => self.text(span.clone()),
        }
    }

    fn trailing(&self, node: usize) -> PrintResult<&'a [u8]> {
        let span = &self.node(node)?.span;
        match self.last.get(&node) {
            Some(last) => self.text(self.node(*last)?.span.end..span.end),
            None => Ok(&[]),
        }
    }

    fn gap(&self, left: usize, right: usize, frame: Frame) -> PrintResult<Gap> {
        let mut bytes =
            self.text(self.node(left)?.span.end..self.node(right)?.span.start)?.to_vec();
        let comma = bytes.iter().position(|byte| COMMA.contains(byte));
        if let Some(position) = comma.filter(|at| frame.commas && (frame.reflowed || *at == 0)) {
            bytes.remove(position);
        }
        if bytes.iter().all(u8::is_ascii_whitespace) {
            Ok(bytes)
        } else {
            Err(PrintDeclineReason::AmbiguousLayout)
        }
    }

    fn pair_after(&self, node: Option<usize>) -> Option<(usize, usize)> {
        let left = node?;
        self.next.get(&left).map(|right| (left, *right))
    }

    fn pair_before(&self, node: Option<usize>) -> Option<(usize, usize)> {
        let right = node?;
        self.previous.get(&right).map(|left| (*left, right))
    }

    fn joins_items(&self, (left, right): (usize, usize)) -> PrintResult<bool> {
        Ok(self.node(left)?.named && self.node(right)?.named)
    }
}

#[derive(Clone, Copy)]
struct Frame {
    side: BlobSide,
    node: usize,
    commas: bool,
    reflowed: bool,
}

struct Printer<'a> {
    base: SideLayout<'a>,
    ours: SideLayout<'a>,
    theirs: SideLayout<'a>,
}

impl<'a> Printer<'a> {
    fn new(triplet: &'a ParsedTriplet) -> Self {
        Self {
            base: SideLayout::new(&triplet.base),
            ours: SideLayout::new(&triplet.ours),
            theirs: SideLayout::new(&triplet.theirs),
        }
    }

    fn side(&self, side: BlobSide) -> &SideLayout<'a> {
        match side {
            BlobSide::Base => &self.base,
            BlobSide::Ours => &self.ours,
            BlobSide::Theirs => &self.theirs,
        }
    }

    fn document(&self, root: &MergedNode) -> PrintResult<Printed<'a>> {
        let mut output = Printed::default();
        output.bytes.extend_from_slice(self.edge(ROOT_PLACES, SideLayout::before_node)?);
        self.render(ROOT_PLACES, root, 0, &mut output)?;
        output.bytes.extend_from_slice(self.edge(ROOT_PLACES, SideLayout::after_node)?);
        Ok(output)
    }

    fn prove(&self, printed: &Printed<'a>, reparsed: &ParsedBlob) -> PrintResult<()> {
        let mut leaves = Vec::new();
        SideLayout::new(reparsed).leaves(0, &mut leaves)?;
        if leaves != printed.leaves {
            return Err(PrintDeclineReason::Unproven);
        }
        let inputs = CHANGED_SIDES.map(|side| lines_without_commas(&self.side(side).blob.source));
        let known: BTreeSet<&[u8]> = inputs.iter().flatten().map(Vec::as_slice).collect();
        let result = lines_without_commas(&printed.bytes);
        let mut start = 0;
        for (raw, line) in printed.bytes.split(|byte| *byte == LINE_FEED).zip(&result) {
            let end = start + raw.len();
            let joined = printed.joined_items.range(start..=end).next().is_some();
            if !joined && !known.contains(line.as_slice()) {
                return Err(PrintDeclineReason::Unproven);
            }
            start = end + 1;
        }
        let mut spacing: BTreeMap<(&[u8], &[u8]), BTreeSet<usize>> = BTreeMap::new();
        for (left, right, blank_lines) in inputs.iter().flat_map(|lines| line_steps(lines)) {
            spacing.entry((left, right)).or_default().insert(blank_lines);
        }
        let kept = line_steps(&result).into_iter().all(|(left, right, blank_lines)| {
            spacing.get(&(left, right)).is_none_or(|seen| seen.contains(&blank_lines))
        });
        if kept { Ok(()) } else { Err(PrintDeclineReason::Unproven) }
    }

    fn edge(
        &self,
        places: Places,
        text: impl Fn(&SideLayout<'a>, usize) -> PrintResult<&'a [u8]>,
    ) -> PrintResult<&'a [u8]> {
        let read = |side| places.on(side).map(|node| text(self.side(side), node)).transpose();
        settle(read(BlobSide::Base)?, read(BlobSide::Ours)?, read(BlobSide::Theirs)?)?
            .ok_or(PrintDeclineReason::MalformedPlan)
    }

    fn render(
        &self,
        places: Places,
        merged: &MergedNode,
        depth: usize,
        output: &mut Printed<'a>,
    ) -> PrintResult<()> {
        if depth > crate::structural_parse::MAX_STRUCTURAL_DEPTH {
            return Err(PrintDeclineReason::MalformedPlan);
        }
        match merged {
            MergedNode::Source { side, node, .. } => {
                let layout = self.side(*side);
                output.bytes.extend_from_slice(layout.text(layout.node(*node)?.span.clone())?);
                layout.leaves(*node, &mut output.leaves)
            }
            MergedNode::Rebuilt { side, node, children, separator } => {
                let frame = Frame {
                    side: *side,
                    node: *node,
                    commas: separator.is_some(),
                    reflowed: is_reflowed_list(&self.side(*side).node(*node)?.kind),
                };
                self.render_frame(frame, places, children, separator.as_ref(), depth, output)
            }
            MergedNode::Conflict { .. } => Err(PrintDeclineReason::UnresolvedConflict),
        }
    }

    fn render_frame(
        &self,
        frame: Frame,
        places: Places,
        children: &[MergedChild],
        separator: Option<&Separator>,
        depth: usize,
        output: &mut Printed<'a>,
    ) -> PrintResult<()> {
        if children.is_empty() && self.side(frame.side).first.contains_key(&frame.node) {
            return Err(PrintDeclineReason::MalformedPlan);
        }
        let siblings = Siblings::new(children)?;
        output.bytes.extend_from_slice(self.edge(places, SideLayout::leading)?);
        let mut previous: Option<&MergedChild> = None;
        let mut original_gap = None;
        let mut pending_separator = false;
        for child in children {
            let left_places = previous.map_or(Places::default(), |left| left.places);
            self.keeps_layout_changes(frame, left_places, child.places, &siblings)?;
            if let Some(left) = previous {
                if let Some(separator) = separator.filter(|separator| {
                    pending_separator && (child.role != ChildRole::Token || separator.trailing)
                }) {
                    output.bytes.extend_from_slice(separator.text.as_bytes());
                    pending_separator = false;
                }
                let gap = self.child_gap(frame, left, child, original_gap.as_ref())?;
                let same_line =
                    !gap.contains(&LINE_FEED) && output.bytes.last() != Some(&LINE_FEED);
                output.bytes.extend(gap);
                if frame.reflowed || (frame.commas && same_line) {
                    output.joined_items.insert(output.bytes.len());
                }
            }
            self.render(child.places, &child.node, depth + 1, output)?;
            if child.role == ChildRole::Element {
                pending_separator = true;
            }
            if child.places.base.is_some() {
                original_gap = self.gap_after(BlobSide::Base, child.places, frame)?;
            }
            previous = Some(child);
        }
        if let Some(last) = previous {
            self.keeps_layout_changes(frame, last.places, Places::default(), &siblings)?;
        }
        output.bytes.extend_from_slice(self.edge(places, SideLayout::trailing)?);
        Ok(())
    }

    fn gap_after(&self, side: BlobSide, left: Places, frame: Frame) -> PrintResult<Option<Gap>> {
        let layout = self.side(side);
        layout
            .pair_after(left.on(side))
            .map(|(left, right)| layout.gap(left, right, frame))
            .transpose()
    }

    fn gap_before(&self, side: BlobSide, right: Places, frame: Frame) -> PrintResult<Option<Gap>> {
        let layout = self.side(side);
        layout
            .pair_before(right.on(side))
            .map(|(left, right)| layout.gap(left, right, frame))
            .transpose()
    }

    fn gap_between(
        &self,
        side: BlobSide,
        left: Places,
        right: Places,
        frame: Frame,
    ) -> PrintResult<Option<Gap>> {
        let layout = self.side(side);
        layout
            .pair_after(left.on(side))
            .filter(|(_, next)| right.on(side) == Some(*next))
            .map(|(left, right)| layout.gap(left, right, frame))
            .transpose()
    }

    fn keeps_layout_changes(
        &self,
        frame: Frame,
        left: Places,
        right: Places,
        siblings: &Siblings,
    ) -> PrintResult<()> {
        if frame.reflowed {
            return Ok(());
        }
        for side in CHANGED_SIDES {
            let own = self.side(side);
            let printed = (left.on(side), right.on(side));
            for pairs in [
                (self.base.pair_after(left.base), own.pair_after(printed.0)),
                (self.base.pair_before(right.base), own.pair_before(printed.1)),
            ] {
                if let (Some(original), Some(changed)) = pairs
                    && printed != (Some(changed.0), Some(changed.1))
                    && siblings.paired(side, original.0, changed.0)
                    && siblings.paired(side, original.1, changed.1)
                    && self.base.gap(original.0, original.1, frame)?
                        != own.gap(changed.0, changed.1, frame)?
                {
                    return Err(PrintDeclineReason::AmbiguousLayout);
                }
            }
        }
        Ok(())
    }

    fn child_gap(
        &self,
        frame: Frame,
        left: &MergedChild,
        right: &MergedChild,
        original: Option<&Gap>,
    ) -> PrintResult<Gap> {
        let between = |side| self.gap_between(side, left.places, right.places, frame);
        let kept =
            settle(between(BlobSide::Base)?, between(BlobSide::Ours)?, between(BlobSide::Theirs)?)?;
        match kept {
            Some(gap) => Ok(gap),
            None if frame.reflowed => self.list_gap(frame, left, right),
            None => self.item_gap(frame, left, right.places, original),
        }
    }

    fn item_gap(
        &self,
        frame: Frame,
        left: &MergedChild,
        right: Places,
        original: Option<&Gap>,
    ) -> PrintResult<Gap> {
        let after = settle(
            None,
            self.gap_after(BlobSide::Ours, left.places, frame)?,
            self.gap_after(BlobSide::Theirs, left.places, frame)?,
        )?;
        let before = settle(
            None,
            self.gap_before(BlobSide::Ours, right, frame)?,
            self.gap_before(BlobSide::Theirs, right, frame)?,
        )?;
        match (after, before) {
            (Some(after), Some(_)) if left.role == ChildRole::Glue => Ok(after),
            (Some(after), Some(before)) if after == before || original == Some(&after) => {
                Ok(before)
            }
            (Some(after), Some(before)) if original == Some(&before) => Ok(after),
            (Some(gap), None) | (None, Some(gap)) => Ok(gap),
            _ => Err(PrintDeclineReason::AmbiguousLayout),
        }
    }

    fn list_gap(&self, frame: Frame, left: &MergedChild, right: &MergedChild) -> PrintResult<Gap> {
        let own = self.side(frame.side);
        let bracket = match (left.role, right.role) {
            (_, ChildRole::Token) => own.pair_before(right.places.on(frame.side)),
            (ChildRole::Token, _) => own.pair_after(left.places.on(frame.side)),
            _ => None,
        };
        if let Some((left, right)) = bracket {
            return own.gap(left, right, frame);
        }
        for side in CHANGED_SIDES {
            let layout = self.side(side);
            let pairs = [
                layout.pair_before(right.places.on(side)),
                layout.pair_after(left.places.on(side)),
            ];
            for pair in pairs.into_iter().flatten() {
                if layout.joins_items(pair)? {
                    return layout.gap(pair.0, pair.1, frame);
                }
            }
        }
        Ok(LIST_ITEM_GAP.to_vec())
    }
}
