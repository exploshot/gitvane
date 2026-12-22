use crate::copy;
use crate::model::mermaid_flowchart::{
    DiagramShape, Direction, EdgeSpec, Flowchart, LineStyle, MermaidError, Node, QUOTE,
    below_limit, body_lines, is_id_char, split_while,
};
use crate::model::mermaid_sequence::{checked_label, trailing_label};
use crate::theme;

const HEADERS: [&str; 2] = ["classDiagram", "classDiagram-v2"];
const CLASS_KEYWORD: &str = "class";
const NAMESPACE_KEYWORD: &str = "namespace";
const NOTE_KEYWORD: &str = "note";
const NOTE_TARGET: &str = "for ";
const DIRECTION_KEYWORD: &str = "direction";
const IGNORED_KEYWORDS: [&str; 5] = ["click", "link", "callback", "cssClass", "href"];
const BLOCK_OPEN: char = '{';
const BLOCK_CLOSE: &str = "}";
const MEMBER_SEPARATOR: char = ':';
const CLASS_MARK: &str = ":::";
const GENERIC_MARK: char = '~';
const ANNOTATION_OPEN: &str = "<<";
const ANNOTATION_CLOSE: &str = ">>";
const LABEL_BRACKETS: (char, char) = ('[', ']');
const BACK_HEADS: [&str; 4] = ["<|", "<", "*", "o"];
const TIP_HEADS: [&str; 4] = ["|>", ">", "*", "o"];
const LINES: [(&str, LineStyle); 2] = [("--", LineStyle::Solid), ("..", LineStyle::Dashed)];

struct Class {
    node: usize,
    name: String,
    annotation: Option<String>,
    members: Vec<String>,
}

struct Chart {
    flow: Flowchart,
    classes: Vec<Class>,
    members: usize,
    open: Option<usize>,
}

fn generics(text: &str) -> String {
    if text.matches(GENERIC_MARK).count() % 2 == 1 {
        return text.to_owned();
    }
    let mut opened = false;
    text.chars()
        .map(|mark| match mark {
            GENERIC_MARK => {
                opened = !opened;
                if opened { '<' } else { '>' }
            }
            _ => mark,
        })
        .collect()
}

fn annotation(text: &str) -> Option<(&str, &str)> {
    text.trim_start().strip_prefix(ANNOTATION_OPEN)?.split_once(ANNOTATION_CLOSE)
}

fn cardinality(text: &str) -> Result<(String, &str), MermaidError> {
    let text = text.trim_start();
    let Some(quoted) = text.strip_prefix(QUOTE) else { return Ok((String::new(), text)) };
    let (value, rest) = quoted.split_once(QUOTE).ok_or(MermaidError::Malformed)?;
    Ok((checked_label(value)?, rest.trim_start()))
}

fn head<'a>(text: &'a str, heads: &[&str]) -> (bool, &'a str) {
    match heads.iter().find_map(|head| text.strip_prefix(*head)) {
        Some(rest) => (true, rest),
        None => (false, text),
    }
}

impl Chart {
    fn class<'a>(&mut self, text: &'a str) -> Result<(usize, &'a str), MermaidError> {
        let (id, mut rest) = split_while(text.trim_start(), is_id_char);
        if id.is_empty() {
            return Err(MermaidError::Malformed);
        }
        let mut name = id.to_owned();
        if let Some((generic, after)) =
            rest.strip_prefix(GENERIC_MARK).and_then(|inner| inner.split_once(GENERIC_MARK))
        {
            name = generics(&format!("{id}{GENERIC_MARK}{generic}{GENERIC_MARK}"));
            rest = after;
        }
        if let Some(tagged) = rest.strip_prefix(CLASS_MARK) {
            let (class, after) = split_while(tagged, is_id_char);
            self.flow.styles.tag(id, class);
            rest = after;
        }
        let node = self.flow.node_index(Node::plain(id, DiagramShape::Table { header: 1 }))?;
        let index = match self.classes.iter().position(|class| class.node == node) {
            Some(index) => index,
            None => {
                self.classes.push(Class {
                    node,
                    name: id.to_owned(),
                    annotation: None,
                    members: Vec::new(),
                });
                self.classes.len() - 1
            }
        };
        if name != id {
            self.classes[index].name = name;
        }
        Ok((index, rest))
    }

    fn member(&mut self, class: usize, text: &str) -> Result<(), MermaidError> {
        if let Some((name, _)) = annotation(text) {
            self.classes[class].annotation = Some(checked_label(name)?);
            return Ok(());
        }
        below_limit(self.members, theme::CLASS_MAX_MEMBERS)?;
        self.members += 1;
        self.classes[class].members.push(checked_label(&generics(text))?);
        Ok(())
    }

    fn declaration(&mut self, rest: &str) -> Result<(), MermaidError> {
        let (index, rest) = self.class(rest)?;
        let (rest, opened) = match rest.trim().strip_suffix(BLOCK_OPEN) {
            Some(before) => (before.trim(), true),
            None => (rest.trim(), false),
        };
        let (open, close) = LABEL_BRACKETS;
        if let Some(label) = rest.strip_prefix(open).and_then(|text| text.strip_suffix(close)) {
            self.classes[index].name = checked_label(label)?;
        } else if !rest.is_empty() {
            return Err(MermaidError::Unsupported);
        }
        self.open = opened.then_some(index);
        Ok(())
    }

    fn relation(&mut self, from: usize, rest: &str) -> Result<(), MermaidError> {
        let (near, rest) = cardinality(rest)?;
        let (back, rest) = head(rest, &BACK_HEADS);
        let (line, rest) = LINES
            .iter()
            .find_map(|(mark, line)| Some((*line, rest.strip_prefix(*mark)?)))
            .ok_or(MermaidError::Unsupported)?;
        let (arrow, rest) = match head(rest, &TIP_HEADS) {
            (true, after) if after.starts_with(is_id_char) && rest.starts_with(is_id_char) => {
                (false, rest)
            }
            other => other,
        };
        let (far, rest) = cardinality(rest)?;
        let (to, rest) = self.class(rest)?;
        let parts = [near, trailing_label(rest)?, far];
        let label = parts.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" ");
        let label = Some(label).filter(|label| !label.is_empty());
        let (from, to) = (self.classes[from].node, self.classes[to].node);
        self.flow.link(from, to, EdgeSpec { label, arrow, back, line })
    }

    fn note(&mut self, rest: &str) -> Result<(), MermaidError> {
        let rest = rest.trim();
        let Some(named) = rest.strip_prefix(NOTE_TARGET) else {
            return self.flow.note(None, rest);
        };
        let (class, text) = self.class(named)?;
        self.flow.note(Some(self.classes[class].node), text)
    }

    fn keyword(&mut self, word: &str, rest: &str) -> Option<Result<(), MermaidError>> {
        match word {
            CLASS_KEYWORD => Some(self.declaration(rest)),
            NOTE_KEYWORD => Some(self.note(rest)),
            NAMESPACE_KEYWORD => Some(
                rest.strip_suffix(BLOCK_OPEN)
                    .ok_or(MermaidError::Malformed)
                    .and_then(checked_label)
                    .and_then(|name| self.flow.groups.open(&name.clone(), name)),
            ),
            DIRECTION_KEYWORD => Some(
                Direction::parse(rest.trim())
                    .ok_or(MermaidError::Unsupported)
                    .map(|direction| self.flow.direction = direction),
            ),
            _ => (IGNORED_KEYWORDS.contains(&word) || self.flow.styles.statement(word, rest))
                .then_some(Ok(())),
        }
    }

    fn statement(&mut self, line: &str) -> Result<(), MermaidError> {
        if line == BLOCK_CLOSE {
            return match self.open.take() {
                Some(_) => Ok(()),
                None => self.flow.groups.close(),
            };
        }
        if let Some(index) = self.open {
            return self.member(index, line);
        }
        if let Some((_, target)) = annotation(line) {
            let (index, _) = self.class(target)?;
            return self.member(index, line);
        }
        let (word, rest) = split_while(line, is_id_char);
        if rest.starts_with(char::is_whitespace)
            && let Some(done) = self.keyword(word, rest)
        {
            return done;
        }
        let (index, rest) = self.class(line)?;
        match rest.trim_start().strip_prefix(MEMBER_SEPARATOR) {
            Some(member) => self.member(index, member),
            None if rest.trim().is_empty() => Ok(()),
            None => self.relation(index, rest),
        }
    }

    fn finish(mut self) -> Result<Flowchart, MermaidError> {
        if self.open.is_some() {
            return Err(MermaidError::Malformed);
        }
        for class in self.classes {
            let heading = class.annotation.as_deref().map(copy::diagram_annotation);
            let header = 1 + heading.iter().count();
            let rows: Vec<String> =
                heading.into_iter().chain([class.name]).chain(class.members).collect();
            self.flow.relabel(class.node, rows.join("\n"), DiagramShape::Table { header });
        }
        self.flow.populated()
    }
}

pub fn parse_class_diagram(source: &str) -> Result<Flowchart, MermaidError> {
    let lines = body_lines(source, &HEADERS)?;
    let flow = Flowchart::empty(Direction::TopDown);
    let mut chart = Chart { flow, classes: Vec::new(), members: 0, open: None };
    for line in lines {
        chart.statement(line)?;
    }
    chart.finish()
}
