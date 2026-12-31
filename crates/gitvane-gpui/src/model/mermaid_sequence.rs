use crate::symbols;
use std::cmp::Reverse;

use crate::copy;
use crate::model::Vertex;
use crate::model::mermaid_flowchart::{
    MermaidError, PlacedNode, below_limit, body_lines, is_id_char, split_while,
};
use crate::model::mermaid_groups::placed_group;
use crate::theme;

const HEADER: &str = "sequenceDiagram";
const PARTICIPANT_KEYWORDS: [&str; 2] = ["participant", "actor"];
const NOTE_KEYWORD: &str = "note";
const NOTE_OVER: &str = "over";
const NOTE_LEFT: &str = "left of";
const NOTE_RIGHT: &str = "right of";
const ALIAS_SEPARATOR: &str = " as ";
const METADATA_OPEN: &str = "@{";
const HEAD: char = '>';
const ARROWS: [(&str, Arrow); 10] = [
    ("<<-->>", Arrow { dashed: true, tip: Tip::Arrow, back: true }),
    ("<<->>", Arrow { dashed: false, tip: Tip::Arrow, back: true }),
    ("-->>", Arrow { dashed: true, tip: Tip::Arrow, back: false }),
    ("->>", Arrow { dashed: false, tip: Tip::Arrow, back: false }),
    ("-->", Arrow { dashed: true, tip: Tip::Open, back: false }),
    ("->", Arrow { dashed: false, tip: Tip::Open, back: false }),
    ("--x", Arrow { dashed: true, tip: Tip::Cross, back: false }),
    ("-x", Arrow { dashed: false, tip: Tip::Cross, back: false }),
    ("--)", Arrow { dashed: true, tip: Tip::Arrow, back: false }),
    ("-)", Arrow { dashed: false, tip: Tip::Arrow, back: false }),
];
const LABEL_QUOTES: [char; 2] = ['"', '`'];
const LABEL_ESCAPES: [(&str, &str); 16] = [
    ("<br/>", "\n"),
    ("<br />", "\n"),
    ("<br>", "\n"),
    ("\\n", "\n"),
    ("**", ""),
    ("<b>", ""),
    ("</b>", ""),
    ("<i>", ""),
    ("</i>", ""),
    ("&nbsp;", " "),
    ("&quot;", "\""),
    ("#quot;", "\""),
    ("&#39;", "'"),
    ("&lt;", "<"),
    ("&gt;", ">"),
    ("&amp;", "&"),
];
const MAX_LABEL_LINES: usize = 24;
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
const BOX_KEYWORD: &str = "box";
const BOX_COLOUR_CLOSE: char = ')';
const BOX_COLOUR_FUNCTIONS: [&str; 4] = ["rgb(", "rgba(", "hsl(", "hsla("];
const BOX_COLOUR_NAMES: [&str; 16] = [
    "transparent",
    "aqua",
    "black",
    "blue",
    "gray",
    "green",
    "grey",
    "lightblue",
    "lightgray",
    "lightgreen",
    "lightyellow",
    "orange",
    "pink",
    "purple",
    "red",
    "yellow",
];
const IGNORED_KEYWORDS: [&str; 4] = ["link", "links", "properties", "details"];
const ACTIVATE_KEYWORD: &str = "activate";
const DEACTIVATE_KEYWORD: &str = "deactivate";
const ACTIVATE_MARK: char = '+';
const DEACTIVATE_MARK: char = '-';

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tip {
    Open,
    Arrow,
    Cross,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Arrow {
    dashed: bool,
    tip: Tip,
    back: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Participant {
    id: String,
    label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Enclosure {
    title: String,
    first: usize,
    last: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NotePlacement {
    Over(usize, usize),
    LeftOf(usize),
    RightOf(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Event {
    Message { from: usize, to: usize, label: String, arrow: Arrow },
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
    fn row_height(&self) -> f32 {
        match self {
            Self::Message { label, .. } | Self::Note { label, .. } => {
                theme::SEQUENCE_ROW_PX + extra_height(label)
            }
            Self::Open { .. } | Self::Branch { .. } => theme::SEQUENCE_ROW_PX,
            _ => 0.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SequenceDiagram {
    participants: Vec<Participant>,
    events: Vec<Event>,
    numbering: Option<(Option<usize>, usize)>,
    title: Option<String>,
    boxes: Vec<Enclosure>,
    open_box: Option<(String, usize)>,
}

#[derive(Debug, Clone, Default)]
pub struct DiagramLayout {
    pub size: (f32, f32),
    pub groups: Vec<PlacedNode>,
    pub nodes: Vec<PlacedNode>,
    pub strokes: Vec<(Vertex, Vertex)>,
    pub arrows: Vec<(Vertex, Vertex)>,
    pub labels: Vec<(Vertex, String)>,
}

pub(super) fn checked_label(text: &str) -> Result<String, MermaidError> {
    let bare = text.trim().trim_matches(LABEL_QUOTES).trim();
    let label = LABEL_ESCAPES
        .iter()
        .fold(bare.to_owned(), |label, (escape, plain)| label.replace(escape, plain));
    if label.chars().count() > theme::DIAGRAM_MAX_LABEL_CHARS
        || label.lines().count() > MAX_LABEL_LINES
    {
        return Err(MermaidError::TooLarge);
    }
    Ok(label)
}

pub(super) fn wrapped_label(text: &str) -> Result<String, MermaidError> {
    Ok(wrap_at(&checked_label(text)?, theme::DIAGRAM_WRAP_CHARS))
}

pub(super) fn wrap_at(label: &str, width: usize) -> String {
    let mut lines: Vec<String> = Vec::new();
    for line in label.lines() {
        let mut current = String::new();
        for word in line.split_whitespace() {
            let length = current.chars().count() + word.chars().count();
            if !current.is_empty() && length >= width {
                lines.push(std::mem::take(&mut current));
            }
            if !current.is_empty() {
                current.push(' ');
            }
            current.push_str(word);
        }
        lines.push(current);
    }
    lines.join("\n")
}

pub(super) fn trailing_label(rest: &str) -> Result<String, MermaidError> {
    match rest.trim_start().strip_prefix(LABEL_SEPARATOR) {
        Some(text) => wrapped_label(text),
        None if rest.trim().is_empty() => Ok(String::new()),
        None => Err(MermaidError::Malformed),
    }
}

fn split_arrow(route: &str) -> Option<(&str, Arrow, &str)> {
    let earliest = |headed: bool| {
        ARROWS
            .iter()
            .filter(|(token, _)| token.contains(HEAD) == headed)
            .filter_map(|(token, arrow)| route.find(token).map(|at| (at, token.len(), *arrow)))
            .min_by_key(|(at, length, _)| (*at, Reverse(*length)))
    };
    let (at, length, arrow) = earliest(true).or_else(|| earliest(false))?;
    Some((&route[..at], arrow, &route[at + length..]))
}

fn box_title(text: &str) -> Result<String, MermaidError> {
    let text = text.trim();
    let named = split_while(text, |character| !character.is_whitespace());
    let title = if BOX_COLOUR_FUNCTIONS.iter().any(|function| text.starts_with(function)) {
        text.split_once(BOX_COLOUR_CLOSE).ok_or(MermaidError::Malformed)?.1
    } else if BOX_COLOUR_NAMES.contains(&named.0.to_ascii_lowercase().as_str()) {
        named.1
    } else {
        text
    };
    checked_label(title)
}

pub(super) fn text_width(text: &str) -> f32 {
    let widest = text.lines().map(|line| line.chars().count()).fold(0, usize::max);
    widest as f32 * theme::DIAGRAM_CHAR_WIDTH_PX
}

fn extra_height(text: &str) -> f32 {
    text.lines().count().saturating_sub(1) as f32 * theme::DIAGRAM_LABEL_HEIGHT_PX
}

pub fn label_size(text: &str) -> (f32, f32) {
    let width = text_width(text) + theme::DIAGRAM_LABEL_PAD_PX * 2.0;
    (width, theme::DIAGRAM_LABEL_HEIGHT_PX + extra_height(text))
}

pub(super) fn box_width(text: &str) -> f32 {
    text_width(text) + theme::DIAGRAM_NODE_PAD_PX * 2.0
}

pub(super) fn push_dashes(
    strokes: &mut Vec<(Vertex, Vertex)>,
    from: Vertex,
    to: Vertex,
) -> Result<(), MermaidError> {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let length = dx.hypot(dy);
    if length == 0.0 {
        return Ok(());
    }
    if !length.is_finite() {
        return Err(MermaidError::Malformed);
    }
    let step = theme::DIAGRAM_DASH_PX + theme::DIAGRAM_DASH_GAP_PX;
    let at = |distance: f32| {
        let along = distance.min(length) / length;
        (from.0 + dx * along, from.1 + dy * along)
    };
    let count = (length / step).ceil() as usize;
    if strokes.len().saturating_add(count) > theme::SEQUENCE_MAX_STROKE_SEGMENTS {
        return Err(MermaidError::TooLarge);
    }
    strokes.extend((0..count).map(|index| {
        let start = index as f32 * step;
        (at(start), at(start + theme::DIAGRAM_DASH_PX))
    }));
    Ok(())
}

impl SequenceDiagram {
    fn participant_index(&mut self, id: &str) -> Result<usize, MermaidError> {
        let id = id.trim();
        if id.is_empty() {
            return Err(MermaidError::Malformed);
        }
        if let Some(index) = self.participants.iter().position(|known| known.id == id) {
            return Ok(index);
        }
        below_limit(self.participants.len(), theme::SEQUENCE_MAX_PARTICIPANTS)?;
        self.participants.push(Participant { id: id.to_owned(), label: checked_label(id)? });
        Ok(self.participants.len() - 1)
    }

    fn push_event(&mut self, event: Event) -> Result<(), MermaidError> {
        below_limit(self.events.len(), theme::SEQUENCE_MAX_EVENTS)?;
        self.events.push(event);
        Ok(())
    }

    fn declaration(&mut self, rest: &str) -> Result<usize, MermaidError> {
        let (id, alias) = match rest.split_once(ALIAS_SEPARATOR) {
            Some((id, alias)) => (id, Some(alias)),
            None => (rest, None),
        };
        let index =
            self.participant_index(id.split_once(METADATA_OPEN).map_or(id, |(id, _)| id))?;
        if let Some(alias) = alias {
            self.participants[index].label = wrapped_label(alias)?;
        }
        Ok(index)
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
        let label = wrapped_label(text)?;
        let placement = if let Some(targets) = head.strip_prefix(NOTE_OVER) {
            let (first, second) = match targets.split_once(NOTE_TARGET_SEPARATOR) {
                Some((first, second)) => {
                    (self.participant_index(first)?, self.participant_index(second)?)
                }
                None => {
                    let only = self.participant_index(targets)?;
                    (only, only)
                }
            };
            NotePlacement::Over(first.min(second), first.max(second))
        } else if let Some(target) = head.strip_prefix(NOTE_LEFT) {
            NotePlacement::LeftOf(self.participant_index(target)?)
        } else if let Some(target) = head.strip_prefix(NOTE_RIGHT) {
            NotePlacement::RightOf(self.participant_index(target)?)
        } else {
            return Err(MermaidError::Unsupported);
        };
        self.push_event(Event::Note { placement, label })
    }

    fn message(&mut self, line: &str) -> Result<(), MermaidError> {
        let (route, label) = match line.split_once(LABEL_SEPARATOR) {
            Some((route, text)) => (route, wrapped_label(text)?),
            None => (line, String::new()),
        };
        let (from, arrow, to) = split_arrow(route).ok_or(MermaidError::Unsupported)?;
        let to = to.trim_start();
        let marks = (to.strip_prefix(ACTIVATE_MARK), to.strip_prefix(DEACTIVATE_MARK));
        let (activate, deactivate, to) = match marks {
            (Some(bare), _) => (true, false, bare),
            (_, Some(bare)) => (false, true, bare),
            _ => (false, false, to),
        };
        let from = self.participant_index(from)?;
        let to = self.participant_index(to)?;
        let label = self.numbered(label)?;
        self.push_event(Event::Message { from, to, label, arrow })?;
        if activate {
            self.push_event(Event::Activate(to))?;
        }
        if deactivate {
            self.push_event(Event::Deactivate(from))?;
        }
        Ok(())
    }

    fn lifeline(&mut self, rest: &str, event: fn(usize) -> Event) -> Result<(), MermaidError> {
        let index = self.participant_index(rest)?;
        self.push_event(event(index))
    }

    fn statement(&mut self, line: &str) -> Result<(), MermaidError> {
        let (word, rest) = split_while(line, is_id_char);
        let word = word.to_ascii_lowercase();
        let word = word.as_str();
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
            BOX_KEYWORD if blockish => match self.open_box {
                Some(_) => Err(MermaidError::Malformed),
                None => {
                    self.open_box = Some((box_title(rest)?, self.participants.len()));
                    Ok(())
                }
            },
            CLOSE_KEYWORD if rest.is_empty() => match self.open_box.take() {
                Some((title, first)) => {
                    let last = self.participants.len().checked_sub(1);
                    let last = last.filter(|last| *last >= first);
                    self.boxes.extend(last.map(|last| Enclosure { title, first, last }));
                    Ok(())
                }
                None => self.push_event(Event::Close),
            },
            _ if IGNORED_KEYWORDS.contains(&word) && spaced => Ok(()),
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
        let lines = body_lines(source, &[HEADER])?;
        let mut diagram = Self {
            participants: Vec::new(),
            events: Vec::new(),
            numbering: None,
            title: None,
            boxes: Vec::new(),
            open_box: None,
        };
        for line in lines {
            diagram.statement(line)?;
        }
        if diagram.participants.is_empty() || diagram.open_box.is_some() {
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
        let mark = theme::DIAGRAM_NODE_HEIGHT_PX;
        let height =
            mark + self.participants.iter().map(|p| extra_height(&p.label)).fold(0.0, f32::max);
        let top = height / 2.0;
        let mut last_row = height;
        let rows: Vec<f32> = self
            .events
            .iter()
            .map(|event| {
                last_row += event.row_height();
                last_row
            })
            .collect();
        let bottom = last_row + theme::SEQUENCE_ROW_PX + top;
        let following_row = |index: usize| {
            let mut later = self.events.iter().zip(&rows).skip(index);
            let next = later.find(|(event, _)| event.row_height() > 0.0);
            next.map_or(rows[index] + theme::SEQUENCE_ROW_PX, |(_, row)| *row)
        };
        let mut starts = vec![top; self.participants.len()];
        let mut destroyed: Vec<Option<f32>> = vec![None; self.participants.len()];
        let mut awaiting_farewell = vec![false; self.participants.len()];
        let mut bar_ends = vec![last_row; self.participants.len()];
        for (index, event) in self.events.iter().enumerate() {
            match event {
                Event::Create(participant) => starts[*participant] = following_row(index),
                Event::Destroy(participant) => {
                    destroyed[*participant] = Some(following_row(index));
                    bar_ends[*participant] = following_row(index);
                    awaiting_farewell[*participant] = true;
                }
                Event::Message { from, to, .. } => {
                    for participant in [*from, *to] {
                        if std::mem::take(&mut awaiting_farewell[participant]) {
                            destroyed[participant] = Some(rows[index]);
                            bar_ends[participant] = rows[index];
                        }
                    }
                }
                _ => {}
            }
        }
        let mut nodes = Vec::new();
        for (index, participant) in self.participants.iter().enumerate() {
            let size = (box_width(&participant.label), height);
            let label = &participant.label;
            nodes.push(PlacedNode::boxed(label.clone(), (column(index), starts[index]), size));
            nodes.push(match destroyed[index] {
                Some(at) => {
                    let label = symbols::DIAGRAM_DESTROY_MARK.to_owned();
                    PlacedNode::boxed(label, (column(index), at), (mark, mark))
                }
                None => PlacedNode::boxed(label.clone(), (column(index), bottom), size),
            });
        }
        let mut strokes = Vec::new();
        let mut arrows = Vec::new();
        let mut labels = Vec::new();
        for index in 0..self.participants.len() {
            let end = destroyed[index].map_or(bottom - top, |at| at - mark / 2.0);
            let start = (column(index), starts[index] + top);
            push_dashes(&mut strokes, start, (column(index), end))?;
        }
        let half_row = theme::SEQUENCE_ROW_PX / 2.0;
        let frame_left = column(0) - widest_box / 2.0;
        let frame_right = column(self.participants.len() - 1) + widest_box / 2.0;
        let frame_span = |depth: usize| {
            let inset = depth as f32 * theme::SEQUENCE_FRAME_INSET_PX;
            (frame_left + inset, frame_right - inset)
        };
        let pad = theme::DIAGRAM_GROUP_PAD_PX;
        let (box_head, box_foot) = match self.boxes.is_empty() {
            true => (0.0, 0.0),
            false => (theme::DIAGRAM_LABEL_HEIGHT_PX + pad, pad),
        };
        let mut groups: Vec<PlacedNode> = self
            .boxes
            .iter()
            .map(|Enclosure { title, first, last }| {
                let left = column(*first) - widest_box / 2.0 - pad;
                let right = column(*last) + widest_box / 2.0 + pad;
                let right = right.max(left + box_width(title));
                placed_group(title, (left, -box_head), (right, bottom + top + pad))
            })
            .collect();
        let lift = self.title.as_ref().map_or(box_head, |_| box_head + theme::SEQUENCE_TITLE_PX);
        if let Some(title) = &self.title {
            let middle =
                ((frame_left + frame_right) / 2.0 - text_width(title) / 2.0).max(frame_left);
            labels.push(((middle, -lift), title.clone()));
        }
        let inset = |participant: usize, y: f32| {
            if starts[participant] == y {
                box_width(&self.participants[participant].label) / 2.0
            } else if destroyed[participant] == Some(y) {
                mark / 2.0
            } else {
                0.0
            }
        };
        let mut frames: Vec<(&str, f32)> = Vec::new();
        let mut bars: Vec<Vec<f32>> = vec![Vec::new(); self.participants.len()];
        let bar_node = |participant: usize, from: f32, to: f32, depth: usize| {
            let shift = depth as f32 * theme::SEQUENCE_ACTIVATION_WIDTH_PX / 2.0;
            let height = to - from + theme::SEQUENCE_ACTIVATION_PAD_PX * 2.0;
            PlacedNode::boxed(
                String::new(),
                (column(participant) + shift, (from + to) / 2.0),
                (theme::SEQUENCE_ACTIVATION_WIDTH_PX, height),
            )
        };
        for (event, &y) in self.events.iter().zip(&rows) {
            match event {
                Event::Message { from, to, label, arrow } => {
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
                        if arrow.dashed {
                            push_dashes(&mut strokes, leg.0, leg.1)?;
                        } else {
                            strokes.push(*leg);
                        }
                    }
                    if arrow.tip == Tip::Arrow {
                        arrows.extend(legs.last().copied());
                    }
                    if arrow.back {
                        arrows.extend(legs.first().map(|(tail, tip)| (*tip, *tail)));
                    }
                    if let (Tip::Cross, Some((_, (x, y)))) = (arrow.tip, legs.last().copied()) {
                        let arm = theme::SEQUENCE_CROSS_ARM_PX;
                        strokes.push(((x - arm, y - arm), (x + arm, y + arm)));
                        strokes.push(((x - arm, y + arm), (x + arm, y - arm)));
                    }
                    if !label.is_empty() {
                        let middle = if from == to {
                            legs[0].0.0
                        } else {
                            (legs[0].0.0 + legs[0].1.0) / 2.0 - text_width(label) / 2.0
                        };
                        let rise = theme::SEQUENCE_LABEL_RISE_PX + extra_height(label);
                        labels.push(((middle, y - rise), label.clone()));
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
                    let extra = extra_height(label);
                    let middle = (center, y - extra / 2.0);
                    nodes.push(PlacedNode::boxed(label.clone(), middle, (width, mark + extra)));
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
                    push_dashes(&mut strokes, (left, line), (right, line))?;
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
            .chain(&groups)
            .map(|node| node.center.0 - node.size.0 / 2.0)
            .chain(strokes.iter().map(|stroke| stroke.0.0.min(stroke.1.0)))
            .chain(labels.iter().map(|(point, _)| point.0))
            .fold(frame_left, f32::min);
        let right = nodes
            .iter()
            .chain(&groups)
            .map(|node| node.center.0 + node.size.0 / 2.0)
            .chain(strokes.iter().map(|stroke| stroke.0.0.max(stroke.1.0)))
            .chain(labels.iter().map(|(point, text)| point.0 + label_size(text).0))
            .fold(frame_right, f32::max);
        let shift = |point: Vertex| (point.0 - left + margin, point.1 + margin + lift);
        for node in nodes.iter_mut().chain(&mut groups) {
            node.center = shift(node.center);
        }
        let shift_pair = |(a, b): (Vertex, Vertex)| (shift(a), shift(b));
        Ok(DiagramLayout {
            size: (right - left + margin * 2.0, bottom + top + margin * 2.0 + lift + box_foot),
            groups,
            nodes,
            strokes: strokes.into_iter().map(shift_pair).collect(),
            arrows: arrows.into_iter().map(shift_pair).collect(),
            labels: labels.into_iter().map(|(point, text)| (shift(point), text)).collect(),
        })
    }
}
