use crate::copy;
use crate::model::mermaid_flowchart::{
    DiagramShape, MermaidError, PlacedNode, QUOTE, content_lines, split_while,
};
use crate::model::mermaid_sequence::{DiagramLayout, checked_label, text_width};
use crate::theme;

const HEADER: &str = "pie";
const SHOW_DATA: &str = "showData";
const TITLE_KEYWORD: &str = "title";
const VALUE_SEPARATOR: char = ':';
const PERCENT: f32 = 100.0;

struct Slice {
    label: String,
    value: f32,
}

fn title(text: &str) -> Result<Option<String>, MermaidError> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let (word, rest) = split_while(text, char::is_alphabetic);
    match word == TITLE_KEYWORD && rest.starts_with(char::is_whitespace) {
        true => checked_label(rest).map(Some),
        false => Err(MermaidError::Malformed),
    }
}

fn slice(line: &str) -> Result<Slice, MermaidError> {
    let quoted = line.strip_prefix(QUOTE).ok_or(MermaidError::Malformed)?;
    let (label, rest) = quoted.split_once(QUOTE).ok_or(MermaidError::Malformed)?;
    let number = rest.trim_start().strip_prefix(VALUE_SEPARATOR).ok_or(MermaidError::Malformed)?;
    let value = number.trim().parse::<f32>().map_err(|_| MermaidError::Malformed)?;
    match value.is_finite() && value > 0.0 {
        true => Ok(Slice { label: checked_label(label)?, value }),
        false => Err(MermaidError::Malformed),
    }
}

pub fn pie_layout(source: &str) -> Result<DiagramLayout, MermaidError> {
    let mut lines = content_lines(source);
    let header = lines.next().and_then(|line| line.strip_prefix(HEADER));
    let rest = header
        .filter(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
        .ok_or(MermaidError::WrongKind)?
        .trim_start();
    let (show_data, rest) = match rest.strip_prefix(SHOW_DATA) {
        Some(after) => (true, after),
        None => (false, rest),
    };
    let mut heading = title(rest)?;
    let mut slices = Vec::new();
    for line in lines {
        if line.starts_with(TITLE_KEYWORD) {
            heading = title(line)?;
        } else if slices.len() < theme::PIE_MAX_SLICES {
            slices.push(slice(line)?);
        } else {
            return Err(MermaidError::TooLarge);
        }
    }
    if slices.is_empty() {
        return Err(MermaidError::Malformed);
    }
    let total: f32 = slices.iter().map(|slice| slice.value).sum();
    let margin = theme::DIAGRAM_MARGIN_PX;
    let height = theme::DIAGRAM_NODE_HEIGHT_PX;
    let pitch = height + theme::DIAGRAM_NODE_GAP_PX;
    let (mut nodes, mut labels) = (Vec::new(), Vec::new());
    let (mut y, mut right) = (margin, margin);
    if let Some(heading) = heading {
        right = right.max(margin + text_width(&heading));
        labels.push(((margin, y), heading));
        y += pitch;
    }
    for slice in &slices {
        let share = slice.value / total;
        let width = (share * theme::PIE_BAR_MAX_WIDTH_PX).max(theme::PIE_BAR_MIN_WIDTH_PX);
        nodes.push(PlacedNode {
            label: String::new(),
            shape: DiagramShape::Box,
            center: (margin + width / 2.0, y + height / 2.0),
            size: (width, height),
        });
        let text = copy::diagram_pie_slice(&slice.label, slice.value, share * PERCENT, show_data);
        let at = margin + width + theme::DIAGRAM_NODE_PAD_PX;
        right = right.max(at + text_width(&text));
        labels.push(((at, y + theme::DIAGRAM_NODE_PAD_PX / 2.0), text));
        y += pitch;
    }
    Ok(DiagramLayout {
        size: (right + margin, y - theme::DIAGRAM_NODE_GAP_PX + margin),
        nodes,
        strokes: Vec::new(),
        arrows: Vec::new(),
        labels,
    })
}
