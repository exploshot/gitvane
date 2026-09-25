use std::ops::Range;

use shared_errors::Result;

use crate::structural_merge::{
    ChildRole, MergePlan, MergedChild, MergedNode, Separator, STRUCTURAL_MERGE_VERSION,
};
use crate::structural_parse::{
    parse_structural_triplet, BlobSide, ParsedBlob, ParsedTriplet, StructuralDeclineReason,
    StructuralLanguage, StructuralParseOutcome, MAX_STRUCTURAL_BLOB_BYTES,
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

struct FrameChild {
    index: usize,
    span: Range<usize>,
}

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
    let mut candidate = match render(triplet, root, 0) {
        Ok(candidate) => candidate,
        Err(reason) => return Ok(PrintOutcome::Declined(reason)),
    };
    if triplet.language == StructuralLanguage::VueScript {
        let source = &triplet.ours.source;
        let ours_root = node_span(triplet, BlobSide::Ours, 0);
        let span = match ours_root {
            Ok(span) => span,
            Err(reason) => return Ok(PrintOutcome::Declined(reason)),
        };
        let prefix = source.get(..span.start);
        let suffix = source.get(span.end..);
        let (Some(prefix), Some(suffix)) = (prefix, suffix) else {
            return Ok(PrintOutcome::Declined(PrintDeclineReason::MalformedPlan));
        };
        let mut document = Vec::with_capacity(prefix.len() + candidate.len() + suffix.len());
        document.extend_from_slice(prefix);
        document.append(&mut candidate);
        document.extend_from_slice(suffix);
        candidate = document;
    }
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

fn blob(triplet: &ParsedTriplet, side: BlobSide) -> &ParsedBlob {
    match side {
        BlobSide::Base => &triplet.base,
        BlobSide::Ours => &triplet.ours,
        BlobSide::Theirs => &triplet.theirs,
    }
}

fn node_span(triplet: &ParsedTriplet, side: BlobSide, node: usize) -> PrintResult<Range<usize>> {
    let source = blob(triplet, side);
    let span = source.nodes.get(node).ok_or(PrintDeclineReason::MalformedPlan)?.span.clone();
    if span.start > span.end || span.end > source.source.len() {
        return Err(PrintDeclineReason::MalformedPlan);
    }
    Ok(span)
}

fn render(triplet: &ParsedTriplet, merged: &MergedNode, depth: usize) -> PrintResult<Vec<u8>> {
    if depth > crate::structural_parse::MAX_STRUCTURAL_DEPTH {
        return Err(PrintDeclineReason::MalformedPlan);
    }
    match merged {
        MergedNode::Source { side, node, .. } => {
            let source = blob(triplet, *side);
            let span = node_span(triplet, *side, *node)?;
            Ok(source.source[span].to_vec())
        }
        MergedNode::Rebuilt { side, node, children, separator } => {
            render_frame(triplet, *side, *node, children, separator.as_ref(), depth)
        }
        MergedNode::Conflict { .. } => Err(PrintDeclineReason::UnresolvedConflict),
    }
}

fn frame_children(
    frame: &ParsedBlob,
    parent: usize,
    parent_span: &Range<usize>,
    separator: Option<&Separator>,
) -> PrintResult<Vec<FrameChild>> {
    let mut children = Vec::new();
    let mut cursor = parent_span.start;
    for (index, node) in frame.nodes.iter().enumerate() {
        if node.parent != Some(parent) {
            continue;
        }
        let span = node.span.clone();
        if span.start < cursor || span.end > parent_span.end || span.start > span.end {
            return Err(PrintDeclineReason::OverlappingSpans);
        }
        cursor = span.end;
        if separator.is_some() && frame.source.get(span.clone()) == Some(COMMA) {
            continue;
        }
        children.push(FrameChild { index, span });
    }
    Ok(children)
}

fn anchor(merged: &MergedNode, side: BlobSide, parent: usize, frame: &ParsedBlob) -> Option<usize> {
    match merged {
        MergedNode::Source { side: own, node, .. }
        | MergedNode::Rebuilt { side: own, node, .. }
            if *own == side && frame.nodes.get(*node).is_some_and(|n| n.parent == Some(parent)) =>
        {
            Some(*node)
        }
        _ => None,
    }
}

fn gap(
    frame: &ParsedBlob,
    left: usize,
    right: usize,
    separator: Option<&Separator>,
) -> PrintResult<Vec<u8>> {
    let bytes = frame.source.get(left..right).ok_or(PrintDeclineReason::OverlappingSpans)?;
    let mut bytes = bytes.to_vec();
    if separator.is_some() {
        let comma = bytes.iter().position(|byte| *byte == COMMA[0]);
        if let Some(position) = comma {
            bytes.remove(position);
        }
    }
    if !bytes.iter().all(u8::is_ascii_whitespace) {
        return Err(PrintDeclineReason::MalformedPlan);
    }
    Ok(bytes)
}

fn layout_gap(
    frame: &ParsedBlob,
    children: &[FrameChild],
    previous: Option<usize>,
    previous_role: Option<ChildRole>,
    current: Option<usize>,
    current_role: ChildRole,
    separator: Option<&Separator>,
) -> PrintResult<Vec<u8>> {
    if let (Some(left), Some(right)) = (previous, current) {
        if let Some(pair) =
            children.windows(2).find(|pair| pair[0].index == left && pair[1].index == right)
        {
            return gap(frame, pair[0].span.end, pair[1].span.start, separator);
        }
    }
    if let Some(left) = previous {
        if let Some(pair) = children.windows(2).find(|pair| {
            pair[0].index == left
                && (frame.nodes[pair[1].index].named != (current_role == ChildRole::Token))
        }) {
            return gap(frame, pair[0].span.end, pair[1].span.start, separator);
        }
    }
    if let Some(right) = current {
        if let Some(pair) = children.windows(2).find(|pair| {
            pair[1].index == right
                && previous_role.is_some_and(|role| {
                    frame.nodes[pair[0].index].named != (role == ChildRole::Token)
                })
        }) {
            return gap(frame, pair[0].span.end, pair[1].span.start, separator);
        }
    }
    if let Some(pair) = children
        .windows(2)
        .find(|pair| frame.nodes[pair[0].index].named && frame.nodes[pair[1].index].named)
    {
        return gap(frame, pair[0].span.end, pair[1].span.start, separator);
    }
    match children.windows(2).next() {
        Some(pair) => gap(frame, pair[0].span.end, pair[1].span.start, separator),
        None => Ok(Vec::new()),
    }
}

fn render_frame(
    triplet: &ParsedTriplet,
    side: BlobSide,
    node: usize,
    children: &[MergedChild],
    separator: Option<&Separator>,
    depth: usize,
) -> PrintResult<Vec<u8>> {
    let frame = blob(triplet, side);
    let span = node_span(triplet, side, node)?;
    let original = frame_children(frame, node, &span, separator)?;
    if children.is_empty() && !original.is_empty() {
        return Err(PrintDeclineReason::MalformedPlan);
    }
    let first = original.first().map_or(span.end, |child| child.span.start);
    let mut output = frame.source[span.start..first].to_vec();
    let mut previous = None;
    let mut previous_role = None;
    let mut pending_separator = false;
    let mut seen = std::collections::BTreeSet::new();
    let mut used_spans: Vec<(BlobSide, Range<usize>)> = Vec::new();
    for (position, child) in children.iter().enumerate() {
        if let MergedNode::Source { side, node, .. } | MergedNode::Rebuilt { side, node, .. } =
            &child.node
        {
            let span = node_span(triplet, *side, *node)?;
            if used_spans.iter().any(|(used_side, used)| {
                *used_side == *side && span.start < used.end && used.start < span.end
            }) {
                return Err(PrintDeclineReason::OverlappingSpans);
            }
            used_spans.push((*side, span));
        }
        let current = anchor(&child.node, side, node, frame);
        if let Some(index) = current {
            if !seen.insert(index) {
                return Err(PrintDeclineReason::OverlappingSpans);
            }
        }
        if position > 0 {
            let separator_due = pending_separator
                && separator
                    .is_some_and(|separator| child.role != ChildRole::Token || separator.trailing);
            if let Some(separator) = separator.filter(|_| separator_due) {
                output.extend_from_slice(separator.text.as_bytes());
                pending_separator = false;
            }
            output.extend(layout_gap(
                frame,
                &original,
                previous,
                previous_role,
                current,
                child.role,
                separator,
            )?);
        }
        output.extend(render(triplet, &child.node, depth + 1)?);
        if child.role == ChildRole::Element {
            pending_separator = true;
        }
        previous = current;
        previous_role = Some(child.role);
    }
    let last = original.last().map_or(span.start, |child| child.span.end);
    if let Some(separator) = separator.filter(|separator| pending_separator && separator.trailing) {
        output.extend_from_slice(separator.text.as_bytes());
    }
    output.extend_from_slice(&frame.source[last..span.end]);
    Ok(output)
}
