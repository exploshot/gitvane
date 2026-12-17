use crate::model::Vertex;
use crate::model::mermaid_flowchart::{
    COMMENT_PREFIX, DiagramShape, MermaidError, PlacedNode, QUOTE, is_id_char, split_while,
};
use crate::theme;

const HEADER: &str = "sequenceDiagram";
const PARTICIPANT_KEYWORDS: [&str; 2] = ["participant", "actor"];
const NOTE_KEYWORD: &str = "Note";
const NOTE_OVER: &str = "over";
const NOTE_LEFT: &str = "left of";
const NOTE_RIGHT: &str = "right of";
const ALIAS_KEYWORD: &str = "as";
const ARROW_SOLID_HEAD: &str = "->>";
const ARROW_DASHED_HEAD: &str = "-->>";
const ARROW_SOLID_OPEN: &str = "->";
const ARROW_DASHED_OPEN: &str = "-->";
const ARROW_CHARS: [char; 2] = ['-', '>'];
const LABEL_SEPARATOR: char = ':';
const NOTE_TARGET_SEPARATOR: char = ',';

#[derive(Debug, Clone, PartialEq, Eq)]
struct Participant {
    id: String,
    label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NotePlacement {
    Over(usize, usize),
    LeftOf(usize),
    RightOf(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Event {
    Message { from: usize, to: usize, label: String, dashed: bool, arrow: bool },
    Note { placement: NotePlacement, label: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SequenceDiagram {
    participants: Vec<Participant>,
    events: Vec<Event>,
}

#[derive(Debug, Clone)]
pub struct SequenceLayout {
    pub size: (f32, f32),
    pub nodes: Vec<PlacedNode>,
    pub strokes: Vec<(Vertex, Vertex)>,
    pub arrows: Vec<(Vertex, Vertex)>,
    pub labels: Vec<(Vertex, String)>,
}

fn checked_label(text: &str) -> Result<String, MermaidError> {
    let label = text.trim().trim_matches(QUOTE).trim();
    if label.chars().count() > theme::DIAGRAM_MAX_LABEL_CHARS {
        return Err(MermaidError::TooLarge);
    }
    Ok(label.to_owned())
}

fn parse_arrow(token: &str) -> Result<(bool, bool), MermaidError> {
    match token {
        ARROW_SOLID_HEAD => Ok((false, true)),
        ARROW_DASHED_HEAD => Ok((true, true)),
        ARROW_SOLID_OPEN => Ok((false, false)),
        ARROW_DASHED_OPEN => Ok((true, false)),
        _ => Err(MermaidError::Unsupported),
    }
}

fn within_budget(strokes: &[(Vertex, Vertex)]) -> Result<(), MermaidError> {
    if strokes.len() > theme::SEQUENCE_MAX_STROKE_SEGMENTS {
        return Err(MermaidError::TooLarge);
    }
    Ok(())
}

fn text_width(text: &str) -> f32 {
    text.chars().count() as f32 * theme::DIAGRAM_CHAR_WIDTH_PX
}

fn box_width(text: &str) -> f32 {
    text_width(text) + theme::DIAGRAM_NODE_PAD_PX * 2.0
}

fn dashes(from: Vertex, to: Vertex) -> Vec<(Vertex, Vertex)> {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let length = dx.hypot(dy);
    if length == 0.0 {
        return Vec::new();
    }
    let step = theme::DIAGRAM_DASH_PX + theme::DIAGRAM_DASH_GAP_PX;
    let at = |distance: f32| {
        let along = distance.min(length) / length;
        (from.0 + dx * along, from.1 + dy * along)
    };
    let count = (length / step).ceil() as usize;
    (0..count)
        .map(|index| {
            let start = index as f32 * step;
            (at(start), at(start + theme::DIAGRAM_DASH_PX))
        })
        .collect()
}

impl SequenceDiagram {
    fn participant_index(&mut self, id: &str, label: Option<&str>) -> Result<usize, MermaidError> {
        if let Some(index) = self.participants.iter().position(|known| known.id == id) {
            if let Some(label) = label {
                self.participants[index].label = checked_label(label)?;
            }
            return Ok(index);
        }
        if self.participants.len() >= theme::SEQUENCE_MAX_PARTICIPANTS {
            return Err(MermaidError::TooLarge);
        }
        let label = checked_label(label.unwrap_or(id))?;
        self.participants.push(Participant { id: id.to_owned(), label });
        Ok(self.participants.len() - 1)
    }

    fn push_event(&mut self, event: Event) -> Result<(), MermaidError> {
        if self.events.len() >= theme::SEQUENCE_MAX_EVENTS {
            return Err(MermaidError::TooLarge);
        }
        self.events.push(event);
        Ok(())
    }

    fn declaration(&mut self, rest: &str) -> Result<(), MermaidError> {
        let (id, after) = split_while(rest.trim_start(), is_id_char);
        if id.is_empty() {
            return Err(MermaidError::Malformed);
        }
        let after = after.trim();
        if after.is_empty() {
            self.participant_index(id, None)?;
            return Ok(());
        }
        let alias = after
            .strip_prefix(ALIAS_KEYWORD)
            .filter(|alias| alias.starts_with(char::is_whitespace))
            .ok_or(MermaidError::Malformed)?;
        self.participant_index(id, Some(alias))?;
        Ok(())
    }

    fn note(&mut self, rest: &str) -> Result<(), MermaidError> {
        let (head, text) = rest.split_once(LABEL_SEPARATOR).ok_or(MermaidError::Malformed)?;
        let head = head.trim();
        let label = checked_label(text)?;
        let placement = if let Some(targets) = head.strip_prefix(NOTE_OVER) {
            let mut ids = targets.split(NOTE_TARGET_SEPARATOR).map(str::trim);
            let first = self.note_target(ids.next())?;
            let second = match ids.next() {
                Some(id) => self.note_target(Some(id))?,
                None => first,
            };
            if ids.next().is_some() {
                return Err(MermaidError::Unsupported);
            }
            NotePlacement::Over(first.min(second), first.max(second))
        } else if let Some(target) = head.strip_prefix(NOTE_LEFT) {
            NotePlacement::LeftOf(self.note_target(Some(target.trim()))?)
        } else if let Some(target) = head.strip_prefix(NOTE_RIGHT) {
            NotePlacement::RightOf(self.note_target(Some(target.trim()))?)
        } else {
            return Err(MermaidError::Unsupported);
        };
        self.push_event(Event::Note { placement, label })
    }

    fn note_target(&mut self, id: Option<&str>) -> Result<usize, MermaidError> {
        match id {
            Some(id) if !id.is_empty() && id.chars().all(is_id_char) => {
                self.participant_index(id, None)
            }
            _ => Err(MermaidError::Malformed),
        }
    }

    fn message(&mut self, line: &str) -> Result<(), MermaidError> {
        let (from_id, rest) = split_while(line, is_id_char);
        if from_id.is_empty() {
            return Err(MermaidError::Malformed);
        }
        let (token, rest) =
            split_while(rest.trim_start(), |character| ARROW_CHARS.contains(&character));
        let (dashed, arrow) = parse_arrow(token)?;
        let (to_id, rest) = split_while(rest.trim_start(), is_id_char);
        if to_id.is_empty() {
            return Err(MermaidError::Malformed);
        }
        let label = match rest.trim_start().strip_prefix(LABEL_SEPARATOR) {
            Some(text) => checked_label(text)?,
            None if rest.trim().is_empty() => String::new(),
            None => return Err(MermaidError::Malformed),
        };
        let from = self.participant_index(from_id, None)?;
        let to = self.participant_index(to_id, None)?;
        if from == to {
            return Err(MermaidError::Unsupported);
        }
        self.push_event(Event::Message { from, to, label, dashed, arrow })
    }

    fn statement(&mut self, line: &str) -> Result<(), MermaidError> {
        let (word, rest) = split_while(line, is_id_char);
        if PARTICIPANT_KEYWORDS.contains(&word) && rest.starts_with(char::is_whitespace) {
            return self.declaration(rest);
        }
        match (word == NOTE_KEYWORD, rest.starts_with(char::is_whitespace)) {
            (true, true) => self.note(rest.trim_start()),
            _ => self.message(line),
        }
    }

    pub fn parse(source: &str) -> Result<Self, MermaidError> {
        let mut lines = source
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with(COMMENT_PREFIX));
        if lines.next() != Some(HEADER) {
            return Err(MermaidError::WrongKind);
        }
        let mut diagram = Self { participants: Vec::new(), events: Vec::new() };
        for line in lines {
            diagram.statement(line)?;
        }
        if diagram.participants.is_empty() {
            return Err(MermaidError::Malformed);
        }
        Ok(diagram)
    }

    pub fn layout(&self) -> Result<SequenceLayout, MermaidError> {
        let widest_box = self.participants.iter().map(|p| box_width(&p.label)).fold(0.0, f32::max);
        let label_pitch = self
            .events
            .iter()
            .filter_map(|event| match event {
                Event::Message { from, to, label, .. } => {
                    Some(box_width(label) / from.abs_diff(*to) as f32)
                }
                Event::Note { .. } => None,
            })
            .fold(0.0, f32::max);
        let pitch = widest_box.max(label_pitch) + theme::SEQUENCE_COLUMN_GAP_PX;
        let column = |index: usize| index as f32 * pitch + widest_box / 2.0;
        let height = theme::DIAGRAM_NODE_HEIGHT_PX;
        let top = height / 2.0;
        let bottom = height + theme::SEQUENCE_ROW_PX * (self.events.len() + 1) as f32 + top;
        let mut nodes = Vec::new();
        for (index, participant) in self.participants.iter().enumerate() {
            let size = (box_width(&participant.label), height);
            for y in [top, bottom] {
                nodes.push(PlacedNode {
                    label: participant.label.clone(),
                    shape: DiagramShape::Box,
                    center: (column(index), y),
                    size,
                });
            }
        }
        let mut strokes = Vec::new();
        let mut arrows = Vec::new();
        let mut labels = Vec::new();
        for index in 0..self.participants.len() {
            strokes.extend(dashes((column(index), top + top), (column(index), bottom - top)));
            within_budget(&strokes)?;
        }
        for (row, event) in self.events.iter().enumerate() {
            let y = height + theme::SEQUENCE_ROW_PX * (row + 1) as f32;
            match event {
                Event::Message { from, to, label, dashed, arrow } => {
                    let (tail, tip) = ((column(*from), y), (column(*to), y));
                    if *dashed {
                        strokes.extend(dashes(tail, tip));
                        within_budget(&strokes)?;
                    } else {
                        strokes.push((tail, tip));
                    }
                    if *arrow {
                        arrows.push((tail, tip));
                    }
                    if !label.is_empty() {
                        let middle = (tail.0 + tip.0) / 2.0 - text_width(label) / 2.0;
                        labels.push(((middle, y - theme::SEQUENCE_LABEL_RISE_PX), label.clone()));
                    }
                }
                Event::Note { placement, label } => {
                    let own = box_width(label);
                    let (center, width) = match *placement {
                        NotePlacement::Over(first, last) => {
                            let span = column(last) - column(first);
                            ((column(first) + column(last)) / 2.0, own.max(span))
                        }
                        NotePlacement::LeftOf(target) => {
                            (column(target) - theme::SEQUENCE_NOTE_GAP_PX - own / 2.0, own)
                        }
                        NotePlacement::RightOf(target) => {
                            (column(target) + theme::SEQUENCE_NOTE_GAP_PX + own / 2.0, own)
                        }
                    };
                    nodes.push(PlacedNode {
                        label: label.clone(),
                        shape: DiagramShape::Box,
                        center: (center, y),
                        size: (width, height),
                    });
                }
            }
        }
        let margin = theme::DIAGRAM_MARGIN_PX;
        let left =
            nodes.iter().map(|node| node.center.0 - node.size.0 / 2.0).fold(f32::MAX, f32::min);
        let right =
            nodes.iter().map(|node| node.center.0 + node.size.0 / 2.0).fold(f32::MIN, f32::max);
        let shift = |point: Vertex| (point.0 - left + margin, point.1 + margin);
        for node in &mut nodes {
            node.center = shift(node.center);
        }
        let shift_pair = |(a, b): (Vertex, Vertex)| (shift(a), shift(b));
        Ok(SequenceLayout {
            size: (right - left + margin * 2.0, bottom + top + margin * 2.0),
            nodes,
            strokes: strokes.into_iter().map(shift_pair).collect(),
            arrows: arrows.into_iter().map(shift_pair).collect(),
            labels: labels.into_iter().map(|(point, text)| (shift(point), text)).collect(),
        })
    }
}
