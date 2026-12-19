use crate::copy;
use crate::model::mermaid_flowchart::{
    DiagramShape, Direction, Flowchart, MermaidError, QUOTE, content_lines, is_id_char, split_while,
};

const HEADERS: [&str; 2] = ["stateDiagram", "stateDiagram-v2"];
const DIRECTION_KEYWORD: &str = "direction";
const STATE_KEYWORD: &str = "state";
const ALIAS_KEYWORD: &str = "as";
const TRANSITION: &str = "-->";
const LABEL_SEPARATOR: char = ':';
const NOTE_KEYWORD: &str = "note";
const NOTE_END: &str = "end note";
const COMPOSITE_OPEN: char = '{';
const COMPOSITE_CLOSE: &str = "}";
const TERMINAL: &str = "[*]";
const START_ID: &str = "[*]start";
const END_ID: &str = "[*]end";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Source,
    Target,
}

fn endpoint(chart: &mut Flowchart, token: &str, side: Side) -> Result<usize, MermaidError> {
    let token = token.trim();
    if token == TERMINAL {
        return match side {
            Side::Source => chart.state(START_ID, copy::DIAGRAM_STATE_START, DiagramShape::Rounded),
            Side::Target => chart.state(END_ID, copy::DIAGRAM_STATE_END, DiagramShape::Rounded),
        };
    }
    if token.is_empty() || !token.chars().all(is_id_char) {
        return Err(MermaidError::Malformed);
    }
    match chart.known_state(token) {
        Some(index) => Ok(index),
        None => chart.state(token, token, DiagramShape::Rounded),
    }
}

fn describe(chart: &mut Flowchart, id: &str, text: &str) -> Result<(), MermaidError> {
    let label = text.trim().trim_matches(QUOTE).trim();
    if id.is_empty() || !id.chars().all(is_id_char) || label.is_empty() {
        return Err(MermaidError::Malformed);
    }
    chart.state(id, label, DiagramShape::Rounded)?;
    Ok(())
}

fn alias_declaration(chart: &mut Flowchart, rest: &str) -> Result<(), MermaidError> {
    let rest = rest.trim_start().strip_prefix(QUOTE).ok_or(MermaidError::Unsupported)?;
    let (text, after) = rest.split_once(QUOTE).ok_or(MermaidError::Malformed)?;
    let id = after
        .trim()
        .strip_prefix(ALIAS_KEYWORD)
        .filter(|id| id.starts_with(char::is_whitespace))
        .ok_or(MermaidError::Unsupported)?;
    describe(chart, id.trim(), text)
}

fn is_endpoint(token: &str) -> bool {
    let token = token.trim();
    token == TERMINAL || (!token.is_empty() && token.chars().all(is_id_char))
}

fn transition(chart: &mut Flowchart, line: &str) -> Result<(), MermaidError> {
    let (source, rest) = line.split_once(TRANSITION).ok_or(MermaidError::Unsupported)?;
    let (target, label) = match rest.split_once(LABEL_SEPARATOR) {
        Some((target, text)) => (target, Some(text.trim().to_owned()).filter(|t| !t.is_empty())),
        None => (rest, None),
    };
    if !is_endpoint(source) || !is_endpoint(target) {
        return Err(MermaidError::Malformed);
    }
    let from = endpoint(chart, source, Side::Source)?;
    let to = endpoint(chart, target, Side::Target)?;
    chart.connect(from, to, label, true)
}

fn describe_line(chart: &mut Flowchart, line: &str) -> Result<(), MermaidError> {
    match line.split_once(LABEL_SEPARATOR) {
        Some((id, text)) => describe(chart, id.trim(), text),
        None => Err(MermaidError::Unsupported),
    }
}

fn statement(
    chart: &mut Flowchart,
    direction: &mut Direction,
    line: &str,
) -> Result<(), MermaidError> {
    let (word, rest) = split_while(line, is_id_char);
    let spaced = rest.starts_with(char::is_whitespace);
    if word == DIRECTION_KEYWORD && spaced {
        *direction = Direction::parse(rest.trim()).ok_or(MermaidError::Unsupported)?;
        return Ok(());
    }
    if word == STATE_KEYWORD && spaced && line.ends_with(COMPOSITE_OPEN) {
        return Ok(());
    }
    if word == STATE_KEYWORD && spaced {
        return alias_declaration(chart, rest);
    }
    let arrow_at = line.find(TRANSITION);
    let label_at = line.find(LABEL_SEPARATOR);
    match (arrow_at, label_at) {
        (Some(arrow), Some(label)) if label < arrow => describe_line(chart, line),
        (Some(_), _) => transition(chart, line),
        _ => describe_line(chart, line),
    }
}

pub fn parse_state_diagram(source: &str) -> Result<Flowchart, MermaidError> {
    let mut lines = content_lines(source);
    if !lines.next().is_some_and(|header| HEADERS.contains(&header)) {
        return Err(MermaidError::WrongKind);
    }
    let mut direction = Direction::TopDown;
    let mut chart = Flowchart::empty(direction);
    let mut in_note = false;
    for line in lines {
        if in_note {
            in_note = line != NOTE_END;
            continue;
        }
        let (word, rest) = split_while(line, is_id_char);
        if word == NOTE_KEYWORD && rest.starts_with(char::is_whitespace) {
            in_note = !line.contains(LABEL_SEPARATOR);
            continue;
        }
        if line == COMPOSITE_CLOSE {
            continue;
        }
        statement(&mut chart, &mut direction, line)?;
    }
    if chart.is_empty() {
        return Err(MermaidError::Malformed);
    }
    chart.set_direction(direction);
    Ok(chart)
}
