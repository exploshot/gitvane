use crate::copy;
use crate::model::mermaid_flowchart::{
    DiagramShape, Direction, EdgeSpec, Flowchart, MermaidError, Node, body_lines, is_id,
    is_id_char, split_id, split_while,
};
use crate::model::mermaid_sequence::{trailing_label, wrapped_label};

const HEADERS: [&str; 2] = ["stateDiagram", "stateDiagram-v2"];
const DIRECTION_KEYWORD: &str = "direction";
const STATE_KEYWORD: &str = "state";
const ALIAS_SEPARATOR: &str = " as ";
const TRANSITION: &str = "-->";
const LABEL_SEPARATOR: char = ':';
const CLASS_MARK: &str = ":::";
const NOTE_KEYWORD: &str = "note";
const NOTE_END: &str = "end note";
const NOTE_SIDES: [&str; 3] = ["left of ", "right of ", "over "];
const COMPOSITE_OPEN: char = '{';
const COMPOSITE_CLOSE: &str = "}";
const REGION_SEPARATOR: &str = "--";
const TERMINAL: &str = "[*]";
const IGNORED_KEYWORDS: [&str; 2] = ["hide", "scale"];
const MARKED_SHAPES: [(&str, DiagramShape); 3] = [
    ("<<choice>>", DiagramShape::Decision),
    ("<<fork>>", DiagramShape::Bar),
    ("<<join>>", DiagramShape::Bar),
];

fn endpoint(chart: &mut Flowchart, token: &str, terminal: &str) -> Result<usize, MermaidError> {
    let token = token.trim();
    if token == TERMINAL {
        let scope = chart.groups.current();
        return chart.state(
            &format!("{TERMINAL}{terminal}{scope:?}"),
            terminal,
            DiagramShape::Rounded,
        );
    }
    let (id, class) = match token.split_once(CLASS_MARK) {
        Some((id, class)) => (id, Some(class)),
        None => (token, None),
    };
    if !is_id(id) {
        return Err(MermaidError::Malformed);
    }
    if let Some(class) = class {
        chart.styles.tag(id, class);
    }
    chart.node_index(Node::plain(id, DiagramShape::Rounded))
}

fn describe(chart: &mut Flowchart, id: &str, text: &str) -> Result<(), MermaidError> {
    let label = wrapped_label(text)?;
    if !is_id(id) || label.is_empty() {
        return Err(MermaidError::Malformed);
    }
    chart.state(id, &label, DiagramShape::Rounded).map(drop)
}

fn declaration(chart: &mut Flowchart, rest: &str) -> Result<(), MermaidError> {
    let rest = rest.trim();
    if let Some((id, shape)) =
        MARKED_SHAPES.iter().find_map(|(mark, shape)| Some((rest.strip_suffix(*mark)?, *shape)))
    {
        let id = id.trim();
        return is_id(id)
            .then(|| chart.state(id, "", shape).map(drop))
            .ok_or(MermaidError::Malformed)?;
    }
    let (body, composite) = match rest.strip_suffix(COMPOSITE_OPEN) {
        Some(body) => (body.trim(), true),
        None => (rest, false),
    };
    let (text, id) = match body.rsplit_once(ALIAS_SEPARATOR) {
        Some((text, id)) => (text, id.trim()),
        None => (body, body),
    };
    match composite {
        true if is_id(id) => chart.groups.open(id, wrapped_label(text)?),
        true => Err(MermaidError::Malformed),
        false if text == id => endpoint(chart, id, id).map(drop),
        false => describe(chart, id, text),
    }
}

fn transition(chart: &mut Flowchart, source: &str, rest: &str) -> Result<(), MermaidError> {
    let rest = rest.trim_start();
    let named = match rest.strip_prefix(TERMINAL) {
        Some(after) => after,
        None => split_id(rest).1,
    };
    let tail = named.strip_prefix(CLASS_MARK).map_or(named, |class| split_id(class).1);
    let label = trailing_label(tail)?;
    let target = &rest[..rest.len() - tail.len()];
    let from = endpoint(chart, source, copy::DIAGRAM_STATE_START.as_str())?;
    let to = endpoint(chart, target, copy::DIAGRAM_STATE_END.as_str())?;
    chart.link(from, to, EdgeSpec::arrow(Some(label).filter(|label| !label.is_empty())))
}

fn statement(chart: &mut Flowchart, line: &str) -> Result<(), MermaidError> {
    let (word, rest) = split_while(line, is_id_char);
    if rest.starts_with(char::is_whitespace) && !rest.trim_start().starts_with(TRANSITION) {
        if word == DIRECTION_KEYWORD {
            let direction = Direction::parse(rest.trim()).ok_or(MermaidError::Unsupported)?;
            if chart.groups.current().is_none() {
                chart.direction = direction;
            }
            return Ok(());
        }
        if word == STATE_KEYWORD {
            return declaration(chart, rest);
        }
        if IGNORED_KEYWORDS.contains(&word) || chart.styles.statement(word, rest) {
            return Ok(());
        }
    }
    let (id, described) = split_id(line);
    if let Some(text) = described.trim_start().strip_prefix(LABEL_SEPARATOR)
        && !described.starts_with(CLASS_MARK)
    {
        return describe(chart, id, text);
    }
    match line.split_once(TRANSITION) {
        Some((source, rest)) => transition(chart, source, rest),
        None => endpoint(chart, line, copy::DIAGRAM_STATE_START.as_str()).map(drop),
    }
}

fn note_target<'a>(chart: &mut Flowchart, rest: &'a str) -> Result<(usize, &'a str), MermaidError> {
    let rest = rest.trim_start();
    let target = NOTE_SIDES.iter().find_map(|side| rest.strip_prefix(side));
    let (id, after) = split_id(target.ok_or(MermaidError::Unsupported)?.trim_start());
    Ok((endpoint(chart, id, id)?, after))
}

pub fn parse_state_diagram(source: &str) -> Result<Flowchart, MermaidError> {
    let mut lines = body_lines(source, &HEADERS)?;
    let mut chart = Flowchart::empty(Direction::TopDown);
    chart.composites = true;
    while let Some(line) = lines.next() {
        let (word, rest) = split_while(line, is_id_char);
        if word == NOTE_KEYWORD
            && rest.starts_with(char::is_whitespace)
            && !rest.trim_start().starts_with(TRANSITION)
        {
            let (target, after) = note_target(&mut chart, rest)?;
            let text = match after.trim_start().strip_prefix(LABEL_SEPARATOR) {
                Some(text) => text.to_owned(),
                None => lines
                    .by_ref()
                    .take_while(|line| *line != NOTE_END)
                    .collect::<Vec<_>>()
                    .join("\n"),
            };
            chart.note(Some(target), &text)?;
        } else if line == COMPOSITE_CLOSE {
            chart.groups.close()?;
        } else if line != REGION_SEPARATOR {
            statement(&mut chart, line)?;
        }
    }
    chart.populated()
}
