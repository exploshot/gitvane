use crate::copy;
use crate::model::Vertex;
use crate::model::mermaid_flowchart::{
    DiagramShape, MermaidError, PlacedNode, QUOTE, content_lines, is_id_char, split_while,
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
const FRAME_KEYWORDS: [&str; 7] = ["loop", "alt", "opt", "par", "critical", "break", "rect"];
const BRANCHES: [(&str, &str); 3] = [("else", "alt"), ("and", "par"), ("option", "critical")];
const RECT_FRAME: &str = "rect";
const AUTONUMBER_KEYWORD: &str = "autonumber";
const AUTONUMBER_OFF: &str = "off";
const TITLE_KEYWORD: &str = "title";
const CREATE_KEYWORD: &str = "create";
const DESTROY_KEYWORD: &str = "destroy";
const DEFAULT_NUMBER: usize = 1;
const DEFAULT_STEP: usize = 1;
const MAX_NUMBER_ARGUMENTS: usize = 2;
const CLOSE_KEYWORD: &str = "end";
const ACTIVATE_KEYWORD: &str = "activate";
const DEACTIVATE_KEYWORD: &str = "deactivate";
const ACTIVATE_MARK: char = '+';
const DEACTIVATE_MARK: char = '-';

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
    Open { keyword: &'static str, label: String },
    Branch { frame: &'static str, label: String },
    Close,
    Activate(usize),
    Deactivate(usize),
    Create(usize),
    Destroy(usize),
}

impl Event {
    fn takes_row(&self) -> bool {
        !matches!(
            self,
            Self::Close
                | Self::Activate(_)
                | Self::Deactivate(_)
                | Self::Create(_)
                | Self::Destroy(_)
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SequenceDiagram {
    participants: Vec<Participant>,
    events: Vec<Event>,
    numbering: Option<(Option<usize>, usize)>,
    title: Option<String>,
}

#[derive(Debug, Clone)]
pub struct DiagramLayout {
    pub size: (f32, f32),
    pub nodes: Vec<PlacedNode>,
    pub strokes: Vec<(Vertex, Vertex)>,
    pub arrows: Vec<(Vertex, Vertex)>,
    pub labels: Vec<(Vertex, String)>,
}

pub(super) fn checked_label(text: &str) -> Result<String, MermaidError> {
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

pub(super) fn within_budget(strokes: &[(Vertex, Vertex)]) -> Result<(), MermaidError> {
    if strokes.len() > theme::SEQUENCE_MAX_STROKE_SEGMENTS {
        return Err(MermaidError::TooLarge);
    }
    Ok(())
}

pub(super) fn text_width(text: &str) -> f32 {
    text.chars().count() as f32 * theme::DIAGRAM_CHAR_WIDTH_PX
}

pub fn label_size(text: &str) -> (f32, f32) {
    (text_width(text) + theme::DIAGRAM_LABEL_PAD_PX * 2.0, theme::DIAGRAM_LABEL_HEIGHT_PX)
}

pub(super) fn box_width(text: &str) -> f32 {
    text_width(text) + theme::DIAGRAM_NODE_PAD_PX * 2.0
}

pub(super) fn dashes(from: Vertex, to: Vertex) -> Vec<(Vertex, Vertex)> {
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

    fn declaration(&mut self, rest: &str) -> Result<usize, MermaidError> {
        let (id, after) = split_while(rest.trim_start(), is_id_char);
        if id.is_empty() {
            return Err(MermaidError::Malformed);
        }
        let after = after.trim();
        if after.is_empty() {
            return self.participant_index(id, None);
        }
        let alias = after
            .strip_prefix(ALIAS_KEYWORD)
            .filter(|alias| alias.starts_with(char::is_whitespace))
            .ok_or(MermaidError::Malformed)?;
        self.participant_index(id, Some(alias))
    }

    fn creation(&mut self, rest: &str) -> Result<(), MermaidError> {
        let (keyword, after) = split_while(rest.trim_start(), is_id_char);
        if !PARTICIPANT_KEYWORDS.contains(&keyword) || !after.starts_with(char::is_whitespace) {
            return Err(MermaidError::Malformed);
        }
        let index = self.declaration(after)?;
        self.push_event(Event::Create(index))
    }

    fn autonumber(&mut self, rest: &str) -> Result<(), MermaidError> {
        let arguments: Vec<&str> = rest.split_whitespace().collect();
        if arguments == [AUTONUMBER_OFF] {
            self.numbering = None;
            return Ok(());
        }
        if arguments.len() > MAX_NUMBER_ARGUMENTS {
            return Err(MermaidError::Malformed);
        }
        let number = |index: usize, default: usize| match arguments.get(index) {
            Some(text) => text.parse::<usize>().map_err(|_| MermaidError::Malformed),
            None => Ok(default),
        };
        self.numbering = Some((Some(number(0, DEFAULT_NUMBER)?), number(1, DEFAULT_STEP)?));
        Ok(())
    }

    fn numbered(&mut self, label: String) -> Result<String, MermaidError> {
        let Some((pending, step)) = self.numbering else { return Ok(label) };
        let next = pending.ok_or(MermaidError::Unsupported)?;
        self.numbering = Some((next.checked_add(step), step));
        Ok(copy::diagram_numbered_label(next, &label))
    }

    fn validate_lifecycles(&self) -> Result<(), MermaidError> {
        let mut seen = vec![false; self.participants.len()];
        let mut destroyed = seen.clone();
        let mut farewell_sent = seen.clone();
        for event in &self.events {
            let touched = match event {
                Event::Message { from, to, .. } if from == to => vec![*from],
                Event::Message { from, to, .. } => vec![*from, *to],
                Event::Note { placement: NotePlacement::Over(first, last), .. } => {
                    vec![*first, *last]
                }
                Event::Note {
                    placement: NotePlacement::LeftOf(target) | NotePlacement::RightOf(target),
                    ..
                } => vec![*target],
                Event::Activate(target)
                | Event::Deactivate(target)
                | Event::Create(target)
                | Event::Destroy(target) => vec![*target],
                _ => Vec::new(),
            };
            for participant in touched {
                let created_late = matches!(event, Event::Create(_)) && seen[participant];
                let last_message = matches!(event, Event::Message { .. })
                    && destroyed[participant]
                    && !farewell_sent[participant];
                let farewell_close = matches!(event, Event::Deactivate(_))
                    && destroyed[participant]
                    && farewell_sent[participant];
                if last_message {
                    farewell_sent[participant] = true;
                } else if !farewell_close && (destroyed[participant] || created_late) {
                    return Err(MermaidError::Unsupported);
                }
                seen[participant] = true;
            }
            if let Event::Destroy(participant) = event {
                destroyed[*participant] = true;
            }
        }
        Ok(())
    }

    fn heading(&mut self, rest: &str) -> Result<(), MermaidError> {
        let text = match rest.trim_start().strip_prefix(LABEL_SEPARATOR) {
            Some(after) => after,
            None => rest,
        };
        let title = checked_label(text)?;
        if title.is_empty() {
            return Err(MermaidError::Malformed);
        }
        self.title = Some(title);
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
        let (token, deactivate) = match token.strip_suffix(DEACTIVATE_MARK) {
            Some(bare) if bare.contains('>') => (bare, true),
            _ => (token, false),
        };
        let (dashed, arrow) = parse_arrow(token)?;
        let rest = rest.trim_start();
        let (activate, rest) = match rest.strip_prefix(ACTIVATE_MARK) {
            Some(after) => (true, after),
            None => (false, rest),
        };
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
        let label = self.numbered(label)?;
        self.push_event(Event::Message { from, to, label, dashed, arrow })?;
        if activate {
            self.push_event(Event::Activate(to))?;
        }
        if deactivate {
            self.push_event(Event::Deactivate(from))?;
        }
        Ok(())
    }

    fn lifeline(&mut self, rest: &str, event: fn(usize) -> Event) -> Result<(), MermaidError> {
        let id = rest.trim();
        if id.is_empty() || !id.chars().all(is_id_char) {
            return Err(MermaidError::Malformed);
        }
        let index = self.participant_index(id, None)?;
        self.push_event(event(index))
    }

    fn statement(&mut self, line: &str) -> Result<(), MermaidError> {
        let (word, rest) = split_while(line, is_id_char);
        let spaced = rest.starts_with(char::is_whitespace);
        if PARTICIPANT_KEYWORDS.contains(&word) && spaced {
            return self.declaration(rest).map(drop);
        }
        let blockish = spaced || rest.is_empty();
        let frame = FRAME_KEYWORDS.iter().copied().find(|keyword| *keyword == word);
        if let Some(keyword) = frame.filter(|_| blockish) {
            let label = match keyword {
                RECT_FRAME => String::new(),
                _ => checked_label(rest)?,
            };
            return self.push_event(Event::Open { keyword, label });
        }
        let branch = BRANCHES.iter().find(|(keyword, _)| *keyword == word);
        if let Some(&(_, frame)) = branch.filter(|_| blockish) {
            return self.push_event(Event::Branch { frame, label: checked_label(rest)? });
        }
        match word {
            NOTE_KEYWORD if spaced => self.note(rest.trim_start()),
            CLOSE_KEYWORD if rest.is_empty() => self.push_event(Event::Close),
            ACTIVATE_KEYWORD if spaced => self.lifeline(rest, Event::Activate),
            DEACTIVATE_KEYWORD if spaced => self.lifeline(rest, Event::Deactivate),
            DESTROY_KEYWORD if spaced => self.lifeline(rest, Event::Destroy),
            CREATE_KEYWORD if spaced => self.creation(rest),
            AUTONUMBER_KEYWORD if blockish => self.autonumber(rest),
            TITLE_KEYWORD if spaced || rest.starts_with(LABEL_SEPARATOR) => self.heading(rest),
            _ => self.message(line),
        }
    }

    pub fn parse(source: &str) -> Result<Self, MermaidError> {
        let mut lines = content_lines(source);
        if lines.next() != Some(HEADER) {
            return Err(MermaidError::WrongKind);
        }
        let mut diagram =
            Self { participants: Vec::new(), events: Vec::new(), numbering: None, title: None };
        for line in lines {
            diagram.statement(line)?;
        }
        if diagram.participants.is_empty() {
            return Err(MermaidError::Malformed);
        }
        diagram.validate_lifecycles()?;
        Ok(diagram)
    }

    pub fn layout(&self) -> Result<DiagramLayout, MermaidError> {
        let widest_box = self.participants.iter().map(|p| box_width(&p.label)).fold(0.0, f32::max);
        let label_pitch = self
            .events
            .iter()
            .filter_map(|event| match event {
                Event::Message { from, to, label, .. } if from != to => {
                    Some(box_width(label) / from.abs_diff(*to) as f32)
                }
                Event::Message { from, label, .. } if from + 1 < self.participants.len() => {
                    Some(text_width(label) + widest_box / 2.0)
                }
                _ => None,
            })
            .fold(0.0, f32::max);
        let pitch = widest_box.max(label_pitch) + theme::SEQUENCE_COLUMN_GAP_PX;
        let column = |index: usize| index as f32 * pitch + widest_box / 2.0;
        let height = theme::DIAGRAM_NODE_HEIGHT_PX;
        let top = height / 2.0;
        let rows = self.events.iter().filter(|event| event.takes_row()).count();
        let bottom = height + theme::SEQUENCE_ROW_PX * (rows + 1) as f32 + top;
        let mut starts = vec![top; self.participants.len()];
        let mut destroyed: Vec<Option<f32>> = vec![None; self.participants.len()];
        let mut awaiting_farewell = vec![false; self.participants.len()];
        let mut bar_ends =
            vec![height + theme::SEQUENCE_ROW_PX * rows as f32; self.participants.len()];
        let mut next_row = height;
        for event in &self.events {
            let row = next_row + theme::SEQUENCE_ROW_PX;
            match event {
                Event::Create(participant) => starts[*participant] = row,
                Event::Destroy(participant) => {
                    destroyed[*participant] = Some(row);
                    bar_ends[*participant] = row;
                    awaiting_farewell[*participant] = true;
                }
                Event::Message { from, to, .. } => {
                    for participant in [*from, *to] {
                        if std::mem::take(&mut awaiting_farewell[participant]) {
                            destroyed[participant] = Some(row);
                            bar_ends[participant] = row;
                        }
                    }
                }
                _ => {}
            }
            if event.takes_row() {
                next_row += theme::SEQUENCE_ROW_PX;
            }
        }
        let mut nodes = Vec::new();
        for (index, participant) in self.participants.iter().enumerate() {
            let size = (box_width(&participant.label), height);
            let end = match destroyed[index] {
                Some(at) => PlacedNode {
                    label: copy::DIAGRAM_DESTROY_MARK.to_owned(),
                    shape: DiagramShape::Box,
                    center: (column(index), at),
                    size: (height, height),
                },
                None => PlacedNode {
                    label: participant.label.clone(),
                    shape: DiagramShape::Box,
                    center: (column(index), bottom),
                    size,
                },
            };
            nodes.push(PlacedNode {
                label: participant.label.clone(),
                shape: DiagramShape::Box,
                center: (column(index), starts[index]),
                size,
            });
            nodes.push(end);
        }
        let mut strokes = Vec::new();
        let mut arrows = Vec::new();
        let mut labels = Vec::new();
        for index in 0..self.participants.len() {
            let end = destroyed[index].map_or(bottom - top, |at| at - top);
            strokes.extend(dashes((column(index), starts[index] + top), (column(index), end)));
            within_budget(&strokes)?;
        }
        let half_row = theme::SEQUENCE_ROW_PX / 2.0;
        let frame_left = column(0) - widest_box / 2.0;
        let frame_right = column(self.participants.len() - 1) + widest_box / 2.0;
        let frame_span = |depth: usize| {
            let inset = depth as f32 * theme::SEQUENCE_FRAME_INSET_PX;
            (frame_left + inset, frame_right - inset)
        };
        let lift = self.title.as_ref().map_or(0.0, |_| theme::SEQUENCE_TITLE_PX);
        if let Some(title) = &self.title {
            let middle =
                ((frame_left + frame_right) / 2.0 - text_width(title) / 2.0).max(frame_left);
            labels.push(((middle, -lift), title.clone()));
        }
        let inset = |participant: usize, y: f32| {
            if starts[participant] == y {
                box_width(&self.participants[participant].label) / 2.0
            } else if destroyed[participant] == Some(y) {
                height / 2.0
            } else {
                0.0
            }
        };
        let mut y = height;
        let mut frames: Vec<(&str, f32)> = Vec::new();
        let mut bars: Vec<Vec<f32>> = vec![Vec::new(); self.participants.len()];
        let bar_node = |participant: usize, from: f32, to: f32, depth: usize| PlacedNode {
            label: String::new(),
            shape: DiagramShape::Box,
            center: (
                column(participant) + depth as f32 * theme::SEQUENCE_ACTIVATION_WIDTH_PX / 2.0,
                (from + to) / 2.0,
            ),
            size: (
                theme::SEQUENCE_ACTIVATION_WIDTH_PX,
                to - from + theme::SEQUENCE_ACTIVATION_PAD_PX * 2.0,
            ),
        };
        for event in &self.events {
            if event.takes_row() {
                y += theme::SEQUENCE_ROW_PX;
            }
            match event {
                Event::Message { from, to, label, dashed, arrow } => {
                    let legs = if from == to {
                        let (near, far) =
                            (column(*from), column(*from) + theme::DIAGRAM_SELF_LOOP_PX);
                        let drop = y + theme::SEQUENCE_SELF_MESSAGE_DROP_PX;
                        vec![
                            ((near, y), (far, y)),
                            ((far, y), (far, drop)),
                            ((far, drop), (near, drop)),
                        ]
                    } else {
                        let toward = if column(*to) >= column(*from) { 1.0 } else { -1.0 };
                        let tail = (column(*from) + toward * inset(*from, y), y);
                        let tip = (column(*to) - toward * inset(*to, y), y);
                        vec![(tail, tip)]
                    };
                    for leg in &legs {
                        if *dashed {
                            strokes.extend(dashes(leg.0, leg.1));
                            within_budget(&strokes)?;
                        } else {
                            strokes.push(*leg);
                        }
                    }
                    if *arrow {
                        arrows.extend(legs.last().copied());
                    }
                    if !label.is_empty() {
                        let middle = if from == to {
                            legs[0].0.0
                        } else {
                            (legs[0].0.0 + legs[0].1.0) / 2.0 - text_width(label) / 2.0
                        };
                        labels.push(((middle, y - theme::SEQUENCE_LABEL_RISE_PX), label.clone()));
                    }
                }
                Event::Note { placement, label } => {
                    let own = box_width(label);
                    let (center, width) = match *placement {
                        NotePlacement::Over(first, last) => {
                            let span = column(last) - column(first);
                            let reach = span + theme::SEQUENCE_NOTE_GAP_PX * 2.0;
                            ((column(first) + column(last)) / 2.0, own.max(reach))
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
                Event::Open { keyword, label } => {
                    let top = y - half_row;
                    if *keyword != RECT_FRAME {
                        let text = copy::diagram_frame_label(keyword, label);
                        let at = (frame_span(frames.len()).0 + theme::SEQUENCE_NOTE_GAP_PX, top);
                        labels.push((at, text));
                    }
                    frames.push((*keyword, top));
                }
                Event::Branch { frame, label } => {
                    let (keyword, _) = frames.last().ok_or(MermaidError::Malformed)?;
                    if keyword != frame {
                        return Err(MermaidError::Malformed);
                    }
                    let (left, right) = frame_span(frames.len() - 1);
                    let line = y - half_row;
                    strokes.extend(dashes((left, line), (right, line)));
                    within_budget(&strokes)?;
                    labels.push((
                        (left + theme::SEQUENCE_NOTE_GAP_PX, line),
                        copy::diagram_branch_label(label),
                    ));
                }
                Event::Close => {
                    let (_, top) = frames.pop().ok_or(MermaidError::Malformed)?;
                    let (left, right) = frame_span(frames.len());
                    let base = y + half_row;
                    strokes.extend([
                        ((left, top), (right, top)),
                        ((right, top), (right, base)),
                        ((right, base), (left, base)),
                        ((left, base), (left, top)),
                    ]);
                }
                Event::Create(_) | Event::Destroy(_) => {}
                Event::Activate(participant) => bars[*participant].push(y),
                Event::Deactivate(participant) => {
                    let start = bars[*participant].pop().ok_or(MermaidError::Malformed)?;
                    let depth = bars[*participant].len();
                    nodes.push(bar_node(*participant, start, y.min(bar_ends[*participant]), depth));
                }
            }
        }
        if !frames.is_empty() {
            return Err(MermaidError::Malformed);
        }
        for (participant, open) in bars.iter().enumerate() {
            for (depth, start) in open.iter().enumerate() {
                nodes.push(bar_node(participant, *start, bar_ends[participant], depth));
            }
        }
        let margin = theme::DIAGRAM_MARGIN_PX;
        let left = nodes
            .iter()
            .map(|node| node.center.0 - node.size.0 / 2.0)
            .chain(strokes.iter().map(|stroke| stroke.0.0.min(stroke.1.0)))
            .chain(labels.iter().map(|(point, _)| point.0))
            .fold(frame_left, f32::min);
        let right = nodes
            .iter()
            .map(|node| node.center.0 + node.size.0 / 2.0)
            .chain(strokes.iter().map(|stroke| stroke.0.0.max(stroke.1.0)))
            .chain(labels.iter().map(|(point, text)| point.0 + label_size(text).0))
            .fold(frame_right, f32::max);
        let shift = |point: Vertex| (point.0 - left + margin, point.1 + margin + lift);
        for node in &mut nodes {
            node.center = shift(node.center);
        }
        let shift_pair = |(a, b): (Vertex, Vertex)| (shift(a), shift(b));
        Ok(DiagramLayout {
            size: (right - left + margin * 2.0, bottom + top + margin * 2.0 + lift),
            nodes,
            strokes: strokes.into_iter().map(shift_pair).collect(),
            arrows: arrows.into_iter().map(shift_pair).collect(),
            labels: labels.into_iter().map(|(point, text)| (shift(point), text)).collect(),
        })
    }
}
