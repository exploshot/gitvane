use std::collections::BTreeMap;
use std::ops::Range;

use shared_errors::Result;

use crate::structural_merge::{
    ChildRole, MergePlan, MergedChild, MergedNode, Places, STRUCTURAL_MERGE_VERSION, Separator,
    is_reflowed_list,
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
    let candidate = match Printer::new(triplet).document(root) {
        Ok(candidate) => candidate,
        Err(reason) => return Ok(PrintOutcome::Declined(reason)),
    };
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
    match parse_structural_triplet(path, &candidate, &candidate, &candidate)? {
        StructuralParseOutcome::Parsed(_) => Ok(PrintOutcome::Printed(candidate)),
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

    fn document(&self, root: &MergedNode) -> PrintResult<Vec<u8>> {
        let mut document = self.edge(ROOT_PLACES, SideLayout::before_node)?.to_vec();
        document.extend(self.render(ROOT_PLACES, root, 0)?);
        document.extend_from_slice(self.edge(ROOT_PLACES, SideLayout::after_node)?);
        Ok(document)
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

    fn render(&self, places: Places, merged: &MergedNode, depth: usize) -> PrintResult<Vec<u8>> {
        if depth > crate::structural_parse::MAX_STRUCTURAL_DEPTH {
            return Err(PrintDeclineReason::MalformedPlan);
        }
        match merged {
            MergedNode::Source { side, node, .. } => {
                let layout = self.side(*side);
                Ok(layout.text(layout.node(*node)?.span.clone())?.to_vec())
            }
            MergedNode::Rebuilt { side, node, children, separator } => {
                let frame = Frame {
                    side: *side,
                    node: *node,
                    commas: separator.is_some(),
                    reflowed: is_reflowed_list(&self.side(*side).node(*node)?.kind),
                };
                self.render_frame(frame, places, children, separator.as_ref(), depth)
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
    ) -> PrintResult<Vec<u8>> {
        if children.is_empty() && self.side(frame.side).first.contains_key(&frame.node) {
            return Err(PrintDeclineReason::MalformedPlan);
        }
        let matched: BTreeMap<usize, Places> = children
            .iter()
            .filter_map(|child| child.places.base.map(|base| (base, child.places)))
            .collect();
        let mut output = self.edge(places, SideLayout::leading)?.to_vec();
        let mut previous: Option<&MergedChild> = None;
        let mut original_gap = None;
        let mut pending_separator = false;
        let mut used_spans: Vec<(BlobSide, &Range<usize>)> = Vec::new();
        for child in children {
            if let MergedNode::Source { side, node, .. } | MergedNode::Rebuilt { side, node, .. } =
                &child.node
            {
                let span = &self.side(*side).node(*node)?.span;
                if used_spans.iter().any(|(used_side, used)| {
                    used_side == side && span.start < used.end && used.start < span.end
                }) {
                    return Err(PrintDeclineReason::OverlappingSpans);
                }
                used_spans.push((*side, span));
            }
            if let Some(left) = previous {
                if let Some(separator) = separator.filter(|separator| {
                    pending_separator && (child.role != ChildRole::Token || separator.trailing)
                }) {
                    output.extend_from_slice(separator.text.as_bytes());
                    pending_separator = false;
                }
                output.extend(if frame.reflowed {
                    self.list_gap(frame, left, child)?
                } else {
                    self.keeps_layout_changes(frame, left.places, child.places, &matched)?;
                    self.item_gap(frame, left.places, child.places, original_gap.as_ref())?
                });
            }
            output.extend(self.render(child.places, &child.node, depth + 1)?);
            if child.role == ChildRole::Element {
                pending_separator = true;
            }
            if child.places.base.is_some() {
                original_gap = self.gap_after(BlobSide::Base, child.places, frame)?;
            }
            previous = Some(child);
        }
        if let Some(separator) =
            separator.filter(|separator| pending_separator && separator.trailing)
        {
            output.extend_from_slice(separator.text.as_bytes());
        }
        output.extend_from_slice(self.edge(places, SideLayout::trailing)?);
        Ok(output)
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
        matched: &BTreeMap<usize, Places>,
    ) -> PrintResult<()> {
        let Some((_, base_next)) = self.base.pair_after(left.base) else {
            return Ok(());
        };
        let Some(partner) = matched.get(&base_next).filter(|partner| **partner != right) else {
            return Ok(());
        };
        let original = self.gap_after(BlobSide::Base, left, frame)?;
        for side in CHANGED_SIDES {
            let kept = self.gap_between(side, left, *partner, frame)?;
            if kept.is_some() && kept != original {
                return Err(PrintDeclineReason::AmbiguousLayout);
            }
        }
        Ok(())
    }

    fn item_gap(
        &self,
        frame: Frame,
        left: Places,
        right: Places,
        original: Option<&Gap>,
    ) -> PrintResult<Gap> {
        let between = |side| self.gap_between(side, left, right, frame);
        if let Some(gap) =
            settle(between(BlobSide::Base)?, between(BlobSide::Ours)?, between(BlobSide::Theirs)?)?
        {
            return Ok(gap);
        }
        let after = settle(
            None,
            self.gap_after(BlobSide::Ours, left, frame)?,
            self.gap_after(BlobSide::Theirs, left, frame)?,
        )?;
        let before = settle(
            None,
            self.gap_before(BlobSide::Ours, right, frame)?,
            self.gap_before(BlobSide::Theirs, right, frame)?,
        )?;
        match (after, before) {
            (Some(after), Some(before)) if after == before || original == Some(&after) => {
                Ok(before)
            }
            (Some(after), Some(before)) if original == Some(&before) => Ok(after),
            (Some(gap), None) | (None, Some(gap)) => Ok(gap),
            _ => Err(PrintDeclineReason::AmbiguousLayout),
        }
    }

    fn list_gap(&self, frame: Frame, left: &MergedChild, right: &MergedChild) -> PrintResult<Gap> {
        let between = |side| self.gap_between(side, left.places, right.places, frame);
        let (base, ours, theirs) =
            (between(BlobSide::Base)?, between(BlobSide::Ours)?, between(BlobSide::Theirs)?);
        let kept = if ours == base { theirs.or(ours) } else { ours.or(theirs) };
        if let Some(gap) = kept {
            return Ok(gap);
        }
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
