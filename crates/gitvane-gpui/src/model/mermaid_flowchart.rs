use crate::model::Vertex;
use crate::model::mermaid_groups::{GroupLayout, Groups, placed_group};
use crate::model::mermaid_sequence::{
    DiagramLayout, box_width, checked_label, label_size, push_dashes, text_width, wrapped_label,
};
use crate::model::mermaid_style::{NodeStyle, StyleSheet};
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MermaidError {
    WrongKind,
    Unsupported,
    Malformed,
    TooLarge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Direction {
    TopDown,
    BottomUp,
    LeftRight,
    RightLeft,
}

impl Direction {
    pub(super) fn parse(token: &str) -> Option<Self> {
        match token {
            "TD" | "TB" => Some(Self::TopDown),
            "BT" => Some(Self::BottomUp),
            "LR" => Some(Self::LeftRight),
            "RL" => Some(Self::RightLeft),
            _ => None,
        }
    }

    fn horizontal(self) -> bool {
        matches!(self, Self::LeftRight | Self::RightLeft)
    }

    fn reversed(self) -> bool {
        matches!(self, Self::BottomUp | Self::RightLeft)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagramShape {
    Box,
    Rounded,
    Circle,
    Decision,
    Bar,
    Table { header: usize },
    Group,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LineStyle {
    Solid,
    Dashed,
    Hidden,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Node {
    id: String,
    label: String,
    shape: DiagramShape,
    labelled: bool,
    group: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Edge {
    from: usize,
    to: usize,
    from_group: Option<usize>,
    to_group: Option<usize>,
    spec: EdgeSpec,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct EdgeSpec {
    pub(super) label: Option<String>,
    pub(super) arrow: bool,
    pub(super) back: bool,
    pub(super) line: LineStyle,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Flowchart {
    pub(super) direction: Direction,
    pub(super) groups: Groups,
    pub(super) styles: StyleSheet,
    pub(super) composites: bool,
    nodes: Vec<Node>,
    edges: Vec<Edge>,
}

const KEYWORDS: [&str; 2] = ["graph", "flowchart"];
const COMMENT_PREFIX: &str = "%%";
const DIRECTIVE_OPEN: &str = "%%{";
const DIRECTIVE_CLOSE: &str = "}%%";
const FRONT_MATTER_OPEN: &str = "---";
const FRONT_MATTER_CLOSE: &str = "\n---";
const ACCESSIBILITY_PREFIXES: [&str; 2] = ["accTitle", "accDescr"];
const SHAPE_DELIMITERS: [(&str, &str, DiagramShape); 14] = [
    ("(((", ")))", DiagramShape::Circle),
    ("((", "))", DiagramShape::Circle),
    ("([", "])", DiagramShape::Rounded),
    ("[(", ")]", DiagramShape::Box),
    ("[[", "]]", DiagramShape::Box),
    ("{{", "}}", DiagramShape::Rounded),
    ("[/", "/]", DiagramShape::Box),
    ("[/", "\\]", DiagramShape::Box),
    ("[\\", "/]", DiagramShape::Box),
    ("[\\", "\\]", DiagramShape::Box),
    (">", "]", DiagramShape::Box),
    ("[", "]", DiagramShape::Box),
    ("(", ")", DiagramShape::Rounded),
    ("{", "}", DiagramShape::Decision),
];
const EDGE_CHARS: [char; 5] = ['-', '=', '.', '>', '~'];
const LINE_CHARS: [char; 2] = ['-', '='];
const HIDDEN_MARK: char = '~';
const DASHED_MARK: char = '.';
const BACK_HEAD: char = '<';
const END_MARKERS: [char; 2] = ['o', 'x'];
const ID_JOINERS: [char; 2] = ['-', '.'];
const CLASS_MARK: &str = ":::";
const TITLE_OPEN: char = '[';
const TITLE_CLOSE: char = ']';
const NOTE_ID: &str = "[note]";
const LABEL_BAR: char = '|';
const GROUP_SEPARATOR: char = '&';
const TEXT_EDGES: [(&str, &[&str]); 3] = [
    ("--", &["-->", "---", "--o", "--x"]),
    ("==", &["==>", "===", "==o", "==x"]),
    ("-.", &[".->", ".-"]),
];
const IGNORED_KEYWORDS: [&str; 3] = ["linkStyle", "click", "direction"];
const SUBGRAPH_KEYWORD: &str = "subgraph";
const SUBGRAPH_END: &str = "end";
const OPEN_LINK_MIN: usize = 3;
const MAX_EDGE_LANES: usize = 1024;
const WIDE_RATIO: f32 = 3.0;
const WIDE_WRAP_CHARS: usize = 24;
const EXTERIOR_LABEL_CLEARANCE_FACTOR: f32 = 4.0;
pub(super) const QUOTE: char = '"';

fn title_statement(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("title")?.strip_prefix(char::is_whitespace)?.trim();
    (!rest.is_empty()
        && back_marker(rest).is_none()
        && !rest.starts_with(|c| EDGE_CHARS.contains(&c) || c == GROUP_SEPARATOR))
    .then_some(rest)
}

pub(super) fn content_lines(source: &str) -> impl Iterator<Item = &str> {
    let source = source.trim_start();
    let body = source
        .strip_prefix(FRONT_MATTER_OPEN)
        .and_then(|rest| rest.split_once(FRONT_MATTER_CLOSE))
        .map_or(source, |(_, body)| body);
    let mut in_directive = false;
    body.lines().map(str::trim).filter(move |line| {
        in_directive |= line.starts_with(DIRECTIVE_OPEN);
        let skipped = in_directive
            || line.is_empty()
            || line.starts_with(COMMENT_PREFIX)
            || ACCESSIBILITY_PREFIXES.iter().any(|prefix| line.starts_with(prefix));
        in_directive &= !line.ends_with(DIRECTIVE_CLOSE);
        !skipped
    })
}

pub(super) fn body_lines<'a>(
    source: &'a str,
    headers: &[&str],
) -> Result<impl Iterator<Item = &'a str>, MermaidError> {
    let mut lines = content_lines(source);
    match lines.next() {
        Some(header) if headers.contains(&header) => Ok(lines),
        _ => Err(MermaidError::WrongKind),
    }
}

pub(super) fn below_limit(count: usize, limit: usize) -> Result<(), MermaidError> {
    if count >= limit {
        return Err(MermaidError::TooLarge);
    }
    Ok(())
}

pub(super) fn is_id_char(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

pub(super) fn split_while(text: &str, keep: impl Fn(char) -> bool) -> (&str, &str) {
    match text.find(|character| !keep(character)) {
        Some(end) => text.split_at(end),
        None => (text, ""),
    }
}

pub(super) fn split_id(text: &str) -> (&str, &str) {
    let mut rest = text;
    loop {
        let (word, after) = split_while(rest, is_id_char);
        let joined = after.strip_prefix(ID_JOINERS).filter(|next| next.starts_with(is_id_char));
        match joined {
            Some(next) if !word.is_empty() => rest = next,
            _ => return text.split_at(text.len() - after.len()),
        }
    }
}

pub(super) fn is_id(text: &str) -> bool {
    let (id, rest) = split_id(text);
    !id.is_empty() && rest.is_empty()
}

impl Node {
    pub(super) fn plain(id: &str, shape: DiagramShape) -> Self {
        Self { id: id.to_owned(), label: id.to_owned(), shape, labelled: false, group: None }
    }

    fn size(&self, horizontal: bool) -> Vertex {
        let width = box_width(&self.label);
        let text = label_size(&self.label).1;
        let frame = theme::DIAGRAM_NODE_HEIGHT_PX - theme::DIAGRAM_LABEL_HEIGHT_PX;
        match self.shape {
            DiagramShape::Circle => {
                let diameter = width.max(text + frame);
                (diameter, diameter)
            }
            DiagramShape::Decision => {
                let height = text / theme::DIAGRAM_DIAMOND_TEXT_HEIGHT;
                let width = text_width(&self.label) / theme::DIAGRAM_DIAMOND_TEXT_WIDTH;
                (width.max(height), height)
            }
            DiagramShape::Bar if horizontal => {
                (theme::DIAGRAM_BAR_THICKNESS_PX, theme::DIAGRAM_BAR_LENGTH_PX)
            }
            DiagramShape::Bar => (theme::DIAGRAM_BAR_LENGTH_PX, theme::DIAGRAM_BAR_THICKNESS_PX),
            _ => (width, text + frame),
        }
    }
}

impl EdgeSpec {
    pub(super) fn arrow(label: Option<String>) -> Self {
        Self { label, arrow: true, back: false, line: LineStyle::Solid }
    }
}

fn parse_node(text: &str) -> Result<(Node, &str), MermaidError> {
    let text = text.trim_start();
    let (id, rest) = split_id(text);
    if id.is_empty() {
        return Err(MermaidError::Malformed);
    }
    let Some(&(open, ..)) = SHAPE_DELIMITERS.iter().find(|(open, ..)| rest.starts_with(open))
    else {
        return Ok((Node::plain(id, DiagramShape::Box), rest));
    };
    let inner = &rest[open.len()..];
    let quoted = inner
        .strip_prefix(QUOTE)
        .and_then(|text| text.find(QUOTE))
        .map_or(0, |at| at + QUOTE.len_utf8() * 2);
    let (close, shape, length) = inner[quoted..]
        .char_indices()
        .find_map(|(at, _)| {
            let at = quoted + at;
            let closed = |(candidate, close, _): &&(&str, &str, DiagramShape)| {
                *candidate == open && inner[at..].starts_with(close)
            };
            SHAPE_DELIMITERS.iter().find(closed).map(|(_, close, shape)| (*close, *shape, at))
        })
        .ok_or(MermaidError::Malformed)?;
    let label = wrapped_label(&inner[..length])?;
    let node = Node { label, labelled: true, ..Node::plain(id, shape) };
    Ok((node, &inner[length + close.len()..]))
}

fn end_marker(token: &str, rest: &str) -> Option<usize> {
    let after = rest.strip_prefix(END_MARKERS)?;
    let bounded = after.starts_with(|next: char| next.is_whitespace() || next == LABEL_BAR);
    (token.len() >= 2 && !token.ends_with('>') && bounded).then_some(rest.len() - after.len())
}

fn back_marker(text: &str) -> Option<&str> {
    let after = text.strip_prefix(BACK_HEAD).or_else(|| text.strip_prefix(END_MARKERS))?;
    after.starts_with(LINE_CHARS).then_some(after)
}

fn closes_edge(closer: &str, text: &str) -> bool {
    let line = closer.trim_end_matches(END_MARKERS);
    text.starts_with(closer) && (line == closer || end_marker(line, &text[line.len()..]).is_some())
}

fn edge_text(text: &str) -> Result<Option<String>, MermaidError> {
    wrapped_label(text).map(|label| Some(label).filter(|label| !label.is_empty()))
}

fn edge_token(text: &str) -> (&str, bool, &str) {
    let (token, rest) = split_while(text, |character| EDGE_CHARS.contains(&character));
    match end_marker(token, rest) {
        Some(skip) => (token, true, &rest[skip..]),
        None => (token, false, rest),
    }
}

fn parse_edge(text: &str) -> Result<(EdgeSpec, &str), MermaidError> {
    let text = text.trim_start();
    let (back, text) = match back_marker(text) {
        Some(after) => (true, after),
        None => (false, text),
    };
    let (mut token, mut marked, mut rest) = edge_token(text);
    let mut caption = None;
    if !marked && let Some((_, closers)) = TEXT_EDGES.iter().find(|(open, _)| *open == token) {
        let closing = |at: &usize| closers.iter().any(|closer| closes_edge(closer, &rest[*at..]));
        let at =
            rest.char_indices().map(|(at, _)| at).find(closing).ok_or(MermaidError::Unsupported)?;
        let (text, closer) = rest.split_at(at);
        caption = edge_text(text)?;
        (token, marked, rest) = edge_token(closer);
    }
    let arrow = marked || token.ends_with('>');
    let dashed = token.contains(DASHED_MARK);
    if token.len() < 2 || !(arrow || dashed || token.len() >= OPEN_LINK_MIN) {
        return Err(MermaidError::Unsupported);
    }
    let line = match dashed {
        true => LineStyle::Dashed,
        false if token.starts_with(HIDDEN_MARK) => LineStyle::Hidden,
        false => LineStyle::Solid,
    };
    let rest = rest.trim_start();
    let Some(labelled) = rest.strip_prefix(LABEL_BAR) else {
        return Ok((EdgeSpec { label: caption, arrow, back, line }, rest));
    };
    let (label, after) = labelled.split_once(LABEL_BAR).ok_or(MermaidError::Malformed)?;
    let label = caption.or(edge_text(label)?);
    Ok((EdgeSpec { label, arrow, back, line }, after))
}

impl Flowchart {
    pub fn title(source: &str) -> Option<&str> {
        let front = source
            .trim_start()
            .strip_prefix(FRONT_MATTER_OPEN)
            .and_then(|rest| rest.strip_prefix("\r\n").or_else(|| rest.strip_prefix('\n')))
            .and_then(|rest| rest.split_once(FRONT_MATTER_CLOSE))
            .filter(|(_, body)| {
                body.is_empty() || body.starts_with('\n') || body.starts_with("\r\n")
            });
        front
            .into_iter()
            .flat_map(|(front, _)| front.lines())
            .map(str::trim)
            .find_map(|line| line.strip_prefix("title:"))
            .or_else(|| content_lines(source).find_map(title_statement))
            .map(|title| title.trim().trim_matches([QUOTE, '\'']).trim())
            .filter(|title| !title.is_empty())
    }

    pub(super) fn node_index(&mut self, node: Node) -> Result<usize, MermaidError> {
        if let Some(index) = self.nodes.iter().position(|known| known.id == node.id) {
            let group = self.groups.adopt(self.nodes[index].group);
            if node.labelled {
                self.nodes[index] = node;
            }
            self.nodes[index].group = group;
            return Ok(index);
        }
        below_limit(self.nodes.len(), theme::DIAGRAM_MAX_NODES)?;
        self.nodes.push(Node { group: self.groups.current(), ..node });
        Ok(self.nodes.len() - 1)
    }

    pub(super) fn empty(direction: Direction) -> Self {
        Self {
            direction,
            groups: Groups::default(),
            styles: StyleSheet::default(),
            composites: false,
            nodes: Vec::new(),
            edges: Vec::new(),
        }
    }

    pub(super) fn state(
        &mut self,
        id: &str,
        label: &str,
        shape: DiagramShape,
    ) -> Result<usize, MermaidError> {
        self.node_index(Node { label: label.to_owned(), labelled: true, ..Node::plain(id, shape) })
    }

    pub(super) fn relabel(&mut self, node: usize, label: String, shape: DiagramShape) {
        let node = &mut self.nodes[node];
        (node.label, node.shape, node.labelled) = (label, shape, true);
    }

    pub(super) fn note(&mut self, target: Option<usize>, text: &str) -> Result<(), MermaidError> {
        let id = format!("{NOTE_ID}{}", self.nodes.len());
        let note = self.state(&id, &wrapped_label(text)?, DiagramShape::Box)?;
        let Some(target) = target else { return Ok(()) };
        let line = LineStyle::Dashed;
        self.link(target, note, EdgeSpec { label: None, arrow: false, back: false, line })
    }

    pub(super) fn link(
        &mut self,
        from: usize,
        to: usize,
        spec: EdgeSpec,
    ) -> Result<(), MermaidError> {
        below_limit(self.edges.len(), theme::DIAGRAM_MAX_EDGES)?;
        self.edges.push(Edge { from, to, from_group: None, to_group: None, spec });
        Ok(())
    }

    pub(super) fn populated(mut self) -> Result<Self, MermaidError> {
        if self.nodes.is_empty() || self.groups.current().is_some() {
            return Err(MermaidError::Malformed);
        }
        self.attach_groups();
        let ranks = self.ranks();
        let lanes = self.edges.iter().map(|edge| ranks[edge.from].abs_diff(ranks[edge.to])).sum();
        below_limit(lanes, MAX_EDGE_LANES)?;
        Ok(self)
    }

    fn attach_groups(&mut self) {
        for group in 0..self.groups.count() {
            let stands_for_group = |node: &Node| {
                (self.composites || !node.labelled)
                    && node.id == self.groups.id(group)
                    && !self.groups.holds(group, node.group)
            };
            let Some(proxy) = self.nodes.iter().position(stands_for_group) else { continue };
            if self.nodes[proxy].labelled {
                self.groups.retitle(group, &self.nodes[proxy].label);
            }
            let members: Vec<usize> = (0..self.nodes.len())
                .filter(|node| self.groups.holds(group, self.nodes[*node].group))
                .collect();
            let end = |outgoing: bool| {
                let inner = |node: &&usize| {
                    !self.edges.iter().any(|edge| {
                        let (near, far) =
                            if outgoing { (edge.from, edge.to) } else { (edge.to, edge.from) };
                        near == **node && members.contains(&far)
                    })
                };
                members.iter().find(inner).or(members.first()).copied()
            };
            let (Some(entry), Some(exit)) = (end(false), end(true)) else {
                self.nodes[proxy].label = self.groups.title(group).to_owned();
                continue;
            };
            let border = |known: Option<usize>, node: usize| {
                let around = |outer: &usize| self.groups.holds(*outer, self.nodes[node].group);
                known.filter(around).or(Some(group))
            };
            let shifted = |node: usize| if node > proxy { node - 1 } else { node };
            for edge in &mut self.edges {
                if edge.from == proxy {
                    edge.from = exit;
                    edge.from_group = border(edge.from_group, exit);
                }
                if edge.to == proxy {
                    edge.to = entry;
                    edge.to_group = border(edge.to_group, entry);
                }
                (edge.from, edge.to) = (shifted(edge.from), shifted(edge.to));
            }
            self.nodes.remove(proxy);
        }
    }

    fn node_group<'a>(&mut self, text: &'a str) -> Result<(Vec<usize>, &'a str), MermaidError> {
        let mut members = Vec::new();
        let mut rest = text;
        loop {
            let (node, mut after) = parse_node(rest)?;
            if let Some(class) = after.strip_prefix(CLASS_MARK) {
                let (name, left) = split_id(class);
                self.styles.tag(&node.id, name);
                after = left;
            }
            members.push(self.node_index(node)?);
            match after.trim_start().strip_prefix(GROUP_SEPARATOR) {
                Some(next) => rest = next,
                None => return Ok((members, after)),
            }
        }
    }

    fn statement(&mut self, text: &str) -> Result<(), MermaidError> {
        let (mut previous, mut rest) = self.node_group(text)?;
        while !rest.trim().is_empty() {
            let (spec, after_edge) = parse_edge(rest)?;
            let (next, after_group) = self.node_group(after_edge)?;
            for from in &previous {
                for to in &next {
                    self.link(*from, *to, spec.clone())?;
                }
            }
            previous = next;
            rest = after_group;
        }
        Ok(())
    }

    fn open_group(&mut self, rest: &str) -> Result<(), MermaidError> {
        let rest = rest.trim();
        let (id, title) = match rest.split_once(TITLE_OPEN) {
            Some((id, title)) if !rest.starts_with(QUOTE) => {
                (id.trim(), title.trim_end_matches(TITLE_CLOSE))
            }
            _ => (rest.trim_matches(QUOTE), rest),
        };
        self.groups.open(id, checked_label(title)?)
    }

    fn structural(&mut self, statement: &str) -> Result<bool, MermaidError> {
        if title_statement(statement).is_some() {
            return Ok(true);
        }
        if statement == SUBGRAPH_END {
            return self.groups.close().map(|()| true);
        }
        let (word, rest) = split_while(statement, is_id_char);
        if word == SUBGRAPH_KEYWORD && (rest.is_empty() || rest.starts_with(char::is_whitespace)) {
            return self.open_group(rest).map(|()| true);
        }
        let continues_edge = back_marker(rest.trim_start()).is_some()
            || rest.trim_start().starts_with(|character| {
                EDGE_CHARS.contains(&character) || character == GROUP_SEPARATOR
            });
        let spaced = rest.starts_with(char::is_whitespace) && !continues_edge;
        Ok(spaced && (IGNORED_KEYWORDS.contains(&word) || self.styles.statement(word, rest)))
    }

    pub fn parse(source: &str) -> Result<Self, MermaidError> {
        let mut lines = content_lines(source);
        let header = lines.next().ok_or(MermaidError::WrongKind)?;
        let mut words = header.trim_end_matches(';').split_whitespace();
        if !words.next().is_some_and(|word| KEYWORDS.contains(&word)) {
            return Err(MermaidError::WrongKind);
        }
        let direction = match words.next() {
            None => Direction::TopDown,
            Some(token) => Direction::parse(token).ok_or(MermaidError::Unsupported)?,
        };
        if words.next().is_some() {
            return Err(MermaidError::Unsupported);
        }
        let mut chart = Self::empty(direction);
        let statements = lines.flat_map(|line| {
            let mut quoted = false;
            line.split(move |character| {
                if character == QUOTE {
                    quoted = !quoted;
                }
                character == ';' && !quoted
            })
        });
        for statement in statements.map(str::trim) {
            if !statement.is_empty() && !chart.structural(statement)? {
                chart.statement(statement)?;
            }
        }
        chart.populated()
    }

    fn forward_edges(&self) -> Vec<(usize, usize)> {
        #[derive(Clone, Copy, PartialEq)]
        enum Visit {
            Fresh,
            Open,
            Done,
        }
        fn walk(
            node: usize,
            edges: &[Edge],
            state: &mut [Visit],
            forward: &mut Vec<(usize, usize)>,
        ) {
            state[node] = Visit::Open;
            for edge in edges.iter().filter(|edge| edge.from == node) {
                match state[edge.to] {
                    Visit::Open => {}
                    Visit::Done => forward.push((edge.from, edge.to)),
                    Visit::Fresh => {
                        forward.push((edge.from, edge.to));
                        walk(edge.to, edges, state, forward);
                    }
                }
            }
            state[node] = Visit::Done;
        }
        let mut state = vec![Visit::Fresh; self.nodes.len()];
        let mut forward = Vec::new();
        for node in 0..self.nodes.len() {
            if state[node] == Visit::Fresh {
                walk(node, &self.edges, &mut state, &mut forward);
            }
        }
        forward
    }

    fn ranks(&self) -> Vec<usize> {
        let forward = self.forward_edges();
        let mut ranks = vec![0; self.nodes.len()];
        for _ in 0..self.nodes.len() {
            for &(from, to) in &forward {
                ranks[to] = ranks[to].max(ranks[from] + 1);
            }
        }
        ranks
    }

    pub fn layout(&self) -> FlowchartLayout {
        let layout = self.layout_inner();
        if self.direction == Direction::LeftRight && layout.size.0 > layout.size.1 * WIDE_RATIO {
            let mut compact = self.clone();
            for label in compact
                .nodes
                .iter_mut()
                .filter(|node| !matches!(node.shape, DiagramShape::Table { .. }))
                .map(|node| &mut node.label)
                .chain(compact.edges.iter_mut().filter_map(|edge| edge.spec.label.as_mut()))
            {
                *label = crate::model::mermaid_sequence::wrap_at(label, WIDE_WRAP_CHARS);
            }
            return compact.layout_inner();
        }
        layout
    }

    fn layout_inner(&self) -> FlowchartLayout {
        let horizontal = self.direction.horizontal();
        let reversed = self.direction.reversed();
        let axes =
            |(width, height): Axes| if horizontal { (width, height) } else { (height, width) };
        let drawn = |edge: &Edge| edge.spec.line != LineStyle::Hidden;
        let rank = self.ranks();
        let is_rail_candidate =
            |edge: &Edge| drawn(edge) && edge.from != edge.to && rank[edge.from] >= rank[edge.to];
        let mut sizes: Vec<Axes> = self.nodes.iter().map(|node| node.size(horizontal)).collect();
        let mut entry_ports = vec![0usize; self.nodes.len()];
        let mut exit_ports = vec![0usize; self.nodes.len()];
        let mut loop_ports = vec![0usize; self.nodes.len()];
        let mut return_ports = vec![0usize; self.nodes.len()];
        for edge in self.edges.iter().filter(|edge| drawn(edge)) {
            if edge.from == edge.to {
                loop_ports[edge.from] += 2;
            } else if is_rail_candidate(edge) {
                return_ports[edge.from] += 1;
                return_ports[edge.to] += 1;
            } else {
                exit_ports[edge.from] += 1;
                entry_ports[edge.to] += 1;
            }
        }
        for (index, size) in sizes.iter_mut().enumerate() {
            let (main, cross) = axes(*size);
            let port_spacing = if loop_ports[index].max(return_ports[index]) > 0 {
                theme::DIAGRAM_MIN_PORT_GAP_PX * 2.0
            } else {
                theme::DIAGRAM_MIN_PORT_GAP_PX
            };
            let cross_min = (entry_ports[index].max(exit_ports[index]) + 1) as f32 * port_spacing;
            let main_min = if loop_ports[index].max(return_ports[index]) == 0
                || self.nodes[index].shape == DiagramShape::Bar
            {
                main
            } else {
                (loop_ports[index].max(return_ports[index]) + 1) as f32 * port_spacing
            };
            let (main, cross) = (main.max(main_min), cross.max(cross_min));
            *size = if self.nodes[index].shape == DiagramShape::Circle {
                (main.max(cross), main.max(cross))
            } else {
                axes((main, cross))
            };
        }
        let owners = self.nodes.iter().map(|node| node.group);
        let mut groups = GroupLayout::new(
            &self.groups,
            (horizontal, reversed),
            owners.zip(rank.iter().map(|level| level * theme::DIAGRAM_RANK_STEP)),
        );
        let mut items = Items::default();
        for (index, size) in sizes.iter().enumerate() {
            let (main, cross) = axes(*size);
            let level = rank[index] * theme::DIAGRAM_RANK_STEP;
            items.push(level, main, cross, self.nodes[index].group);
        }
        let mut chains = Vec::new();
        let mut loops = Vec::new();
        for (index, edge) in self.edges.iter().enumerate().filter(|(_, edge)| drawn(edge)) {
            let label = edge.spec.label.as_deref().map(|text| axes(label_size(text)));
            if edge.from == edge.to {
                let cross = label.map_or(0.0, |(_, cross)| cross);
                if let Some((main, _)) = label {
                    items.main[edge.from] = items.main[edge.from].max(main);
                }
                loops.push((index, items.extra[edge.from], cross));
                items.extra[edge.from] += theme::DIAGRAM_SELF_LOOP_PX
                    + theme::CANVAS_EDGE_WIDTH_PX / 2.0
                    + label.map_or(0.0, |size| size.1);
                continue;
            }
            let (upper, lower) = (edge.from, edge.to);
            let between = items.rank[upper] + 1..items.rank[lower];
            let label_step = between.len().saturating_sub(1) / 2;
            let owner = self.groups.common(items.owner[upper], items.owner[lower]);
            let mut path = vec![upper];
            for (step, level) in between.enumerate() {
                let carries = step == label_step && label.is_some();
                let (main, cross) = match label {
                    Some(size) if carries => size,
                    _ => (theme::DIAGRAM_EDGE_LANE_PX, theme::DIAGRAM_EDGE_LANE_PX),
                };
                let dummy = items.push(level, main, cross, owner);
                path.push(dummy);
            }
            path.push(lower);
            chains.push(Chain { edge: index, path });
        }
        let count = items.rank.len();
        let (mut up, mut down) = (vec![Vec::new(); count], vec![Vec::new(); count]);
        for pair in chains.iter().flat_map(|chain| chain.path.windows(2)) {
            down[pair[0]].push(pair[1]);
            up[pair[1]].push(pair[0]);
        }
        let depth = items.rank.iter().copied().max().map_or(0, |deepest| deepest + 1);
        let mut layers = vec![Vec::new(); depth];
        for item in 0..count {
            layers[items.rank[item]].push(item);
        }
        order_layers(&mut layers, &up, &down);
        let mut center = vec![0.0; count];
        for layer in &layers {
            place_layer(layer, &items, &mut center, |_, _| 0.0);
        }
        for _ in 0..theme::DIAGRAM_PLACE_PASSES {
            for layer in layers.iter().skip(1) {
                place_layer(layer, &items, &mut center, |item, at| {
                    mean_or(up[item].iter().map(|near| at[*near]), at[item])
                });
            }
            for layer in layers.iter().rev().skip(1) {
                place_layer(layer, &items, &mut center, |item, at| {
                    mean_or(down[item].iter().map(|near| at[*near]), at[item])
                });
            }
        }
        groups.arrange(&items, depth, &mut center);
        let next_gap = |level: usize| {
            let mut next = level + 1;
            while next < depth && layers[next].is_empty() {
                next += 1;
            }
            next
        };
        let mut gaps = vec![Vec::new(); depth + 1];
        for chain in &chains {
            let edge = &self.edges[chain.edge];
            if is_rail_candidate(edge) {
                gaps[next_gap(items.rank[edge.from])].push(chain.edge);
                gaps[items.rank[edge.to]].push(chain.edge);
            } else {
                for pair in chain.path.windows(2) {
                    gaps[items.rank[pair[1]]].push(chain.edge);
                }
            }
        }
        let mut lanes = vec![vec![0.0; depth + 1]; self.edges.len()];
        let mut band = vec![(0.0, 0.0); depth];
        let mut cursor = 0.0;
        for level in 0..=depth {
            for (slot, edge) in gaps[level].iter().enumerate() {
                lanes[*edge][level] = cursor + (slot + 1) as f32 * theme::DIAGRAM_EDGE_LANE_PX;
            }
            if !gaps[level].is_empty() || (level < depth && !layers[level].is_empty()) {
                cursor += theme::DIAGRAM_RANK_GAP_PX
                    + (gaps[level].len() + 1) as f32 * theme::DIAGRAM_EDGE_LANE_PX;
            }
            if level < depth && !layers[level].is_empty() {
                let extent = layers[level]
                    .iter()
                    .map(|item| items.main[*item])
                    .fold(groups.level_extent(level), f32::max);
                let (before, after) = groups.level_room(level);
                band[level] = (cursor + before, cursor + before + extent);
                cursor += before + extent + after;
            }
        }
        let frames = groups.frames(&band);
        let left = (0..count)
            .map(|item| center[item] - items.cross[item] / 2.0)
            .chain(frames.iter().flatten().map(|frame| frame.low.1))
            .fold(f32::MAX, f32::min);
        let mut rails = vec![None; self.edges.len()];
        let mut rail = left;
        for (index, edge) in
            self.edges.iter().enumerate().filter(|(_, edge)| is_rail_candidate(edge))
        {
            let room = edge.spec.label.as_deref().map_or(0.0, |label| axes(label_size(label)).1);
            rail -= theme::DIAGRAM_NODE_GAP_PX + room;
            rails[index] = Some(rail + room / 2.0);
        }
        let margin = theme::DIAGRAM_MARGIN_PX;
        let screen = |main: f32, cross: f32| {
            let main = if reversed { -main } else { main };
            if horizontal { (main, cross) } else { (cross, main) }
        };
        let middle = |item: usize| (band[items.rank[item]].0 + band[items.rank[item]].1) / 2.0;
        let mut nodes: Vec<PlacedNode> = self
            .nodes
            .iter()
            .enumerate()
            .map(|(index, node)| PlacedNode {
                label: node.label.clone(),
                shape: node.shape,
                center: screen(middle(index), center[index]),
                size: sizes[index],
                style: self.styles.node(&node.id),
            })
            .collect();
        let mut placed_groups: Vec<PlacedNode> = self
            .groups
            .entries()
            .filter_map(|(group, id, title)| {
                let frame = frames[group]?;
                let (a, b) = (screen(frame.low.0, frame.low.1), screen(frame.high.0, frame.high.1));
                Some(PlacedNode { style: self.styles.group(id), ..placed_group(title, a, b) })
            })
            .collect();
        let side = |edge: &Edge, tail: bool| {
            if edge.from == edge.to {
                (true, true)
            } else if is_rail_candidate(edge) {
                (true, false)
            } else {
                (false, tail)
            }
        };
        let port = |index: usize, tail: bool| {
            let edge = &self.edges[index];
            let node = if tail { edge.from } else { edge.to };
            let node_side = side(edge, tail);
            let peers = self
                .edges
                .iter()
                .enumerate()
                .filter(|(_, edge)| drawn(edge))
                .flat_map(|(index, edge)| [(index, edge, true), (index, edge, false)])
                .filter(|(_, edge, tail)| {
                    (if *tail { edge.from } else { edge.to }) == node
                        && node_side == side(edge, *tail)
                });
            let count = peers.clone().count();
            let before = peers.filter(|(other, _, end)| (*other, !*end) < (index, !tail)).count();
            let mut fraction = (before + 1) as f32 / (count + 1) as f32 - 0.5;
            let shape = self.nodes[node].shape;
            if shape == DiagramShape::Decision
                && !node_side.0
                && tail
                && count <= 3
                && loop_ports[node] == 0
                && return_ports[node] == 0
            {
                fraction = if count == 1 { 0.0 } else { before as f32 / (count - 1) as f32 - 0.5 };
            }
            if loop_ports[node].max(return_ports[node]) > 0 {
                fraction *= 0.5;
            }
            let (main, cross) = axes(sizes[node]);
            let (along, across) = if node_side.0 { (cross, main) } else { (main, cross) };
            let offset = fraction * across;
            let half = along / 2.0;
            let radius = match shape {
                DiagramShape::Rounded | DiagramShape::Circle => along.min(across) / 2.0,
                DiagramShape::Bar => theme::RADIUS_SM_PX,
                _ => theme::RADIUS_MD_PX,
            }
            .min(along.min(across) / 2.0);
            let corner = (offset.abs() - (across / 2.0 - radius)).max(0.0);
            let reach = if shape == DiagramShape::Decision {
                half * (1.0 - offset.abs() / (across / 2.0))
            } else {
                half - radius + (radius * radius - corner * corner).max(0.0).sqrt()
            };
            match node_side {
                (false, false) => (middle(node) - reach, center[node] + offset),
                (false, true) => (middle(node) + reach, center[node] + offset),
                (true, true) => (middle(node) + offset, center[node] + reach),
                (true, false) => (middle(node) + offset, center[node] - reach),
            }
        };
        let mut routes = Vec::new();
        for chain in &chains {
            let edge = &self.edges[chain.edge];
            let (start, end) = (port(chain.edge, true), port(chain.edge, false));
            let mut points = Vec::new();
            if let Some(rail) = rails[chain.edge] {
                let from = lanes[chain.edge][next_gap(items.rank[edge.from])];
                let to = lanes[chain.edge][items.rank[edge.to]];
                let leave = (start.0, start.1 - theme::DIAGRAM_EDGE_LANE_PX);
                let enter = (end.0, end.1 - theme::DIAGRAM_EDGE_LANE_PX);
                points.extend([
                    start,
                    leave,
                    (from, leave.1),
                    (from, rail),
                    (to, rail),
                    (to, enter.1),
                    enter,
                    end,
                ]);
            } else {
                let at = |item: usize| (middle(item), center[item]);
                for pair in chain.path.windows(2) {
                    let a = if pair[0] == edge.from { start } else { at(pair[0]) };
                    let b = if pair[1] == edge.to { end } else { at(pair[1]) };
                    let lane = lanes[chain.edge][items.rank[pair[1]]];
                    points.extend([a, (lane, a.1), (lane, b.1), b]);
                }
            }
            let border = |group: Option<usize>| group.and_then(|group| frames[group]);
            if let Some(frame) = border(edge.to_group) {
                frame.stop(&mut points);
            }
            if let Some(frame) = border(edge.from_group) {
                points.reverse();
                frame.stop(&mut points);
                points.reverse();
            }
            routes.push((chain.edge, crate::model::edge_router::simplified(points)));
        }
        for &(index, offset, _) in &loops {
            let edge = &self.edges[index];
            let (_, cross_size) = axes(sizes[edge.from]);
            let base = center[edge.from] + cross_size / 2.0;
            let rail = base + offset + theme::DIAGRAM_SELF_LOOP_PX;
            let (start, end) = (port(index, true), port(index, false));
            routes.push((index, vec![start, (start.0, rail), (end.0, rail), end]));
        }
        let mut routes: Vec<_> = routes
            .into_iter()
            .map(|(index, points)| {
                (
                    index,
                    points.into_iter().map(|(main, cross)| screen(main, cross)).collect::<Vec<_>>(),
                )
            })
            .collect();
        let labels = place_labels(&mut routes, &self.edges, &nodes, &placed_groups, horizontal);
        let mut edges = Vec::new();
        for ((index, points), label) in routes.into_iter().zip(labels) {
            let edge = &self.edges[index];
            let smooth = crate::model::rounded_polyline(&points, crate::model::CORNER_RADIUS_PX);
            for (step, pair) in smooth.windows(2).enumerate() {
                let tail = pair[0];
                edges.push(PlacedEdge {
                    tail,
                    tip: pair[1],
                    label: (step == 0 && label.is_some())
                        .then(|| edge.spec.label.clone())
                        .flatten(),
                    label_center: label.map_or(tail, |at| at),
                    arrow: edge.spec.arrow && step + 2 == smooth.len(),
                    back: edge.spec.back && step == 0,
                    dashed: edge.spec.line == LineStyle::Dashed,
                });
            }
        }
        let bounds = nodes.iter().chain(&placed_groups).map(|node| (node.center, node.size)).chain(
            edges.iter().flat_map(|edge| {
                [
                    (edge.tail, (theme::CANVAS_EDGE_WIDTH_PX, theme::CANVAS_EDGE_WIDTH_PX)),
                    (edge.tip, (theme::CANVAS_EDGE_WIDTH_PX, theme::CANVAS_EDGE_WIDTH_PX)),
                ]
                .into_iter()
                .chain(
                    [(edge.arrow, edge.tail, edge.tip), (edge.back, edge.tip, edge.tail)]
                        .into_iter()
                        .filter(|(drawn, a, b)| *drawn && a != b)
                        .map(|(_, a, b)| {
                            let span = (b.0 - a.0).hypot(b.1 - a.1);
                            let (dx, dy) = ((b.0 - a.0) / span, (b.1 - a.1) / span);
                            let base = (
                                b.0 - dx * theme::CANVAS_ARROW_LENGTH_PX,
                                b.1 - dy * theme::CANVAS_ARROW_LENGTH_PX,
                            );
                            let width = theme::CANVAS_ARROW_HALF_WIDTH_PX * 2.0;
                            (base, (dy.abs() * width, dx.abs() * width))
                        }),
                )
                .chain(edge.label.as_deref().map(|label| (edge.label_center, label_size(label))))
            }),
        );
        let (low, high) =
            bounds.fold(((f32::MAX, f32::MAX), (f32::MIN, f32::MIN)), |(low, high), (at, size)| {
                (
                    (low.0.min(at.0 - size.0 / 2.0), low.1.min(at.1 - size.1 / 2.0)),
                    (high.0.max(at.0 + size.0 / 2.0), high.1.max(at.1 + size.1 / 2.0)),
                )
            });
        let shift = |at: &mut Vertex| {
            at.0 += margin - low.0;
            at.1 += margin - low.1;
        };
        for node in nodes.iter_mut().chain(&mut placed_groups) {
            shift(&mut node.center);
        }
        for edge in &mut edges {
            shift(&mut edge.tail);
            shift(&mut edge.tip);
            shift(&mut edge.label_center);
        }
        FlowchartLayout {
            size: (high.0 - low.0 + margin * 2.0, high.1 - low.1 + margin * 2.0),
            groups: placed_groups,
            nodes,
            edges,
        }
    }
}

fn label_rect(center: Vertex, size: Vertex) -> crate::model::Rect {
    crate::model::Rect::new(center.0 - size.0 / 2.0, center.1 - size.1 / 2.0, size.0, size.1)
}

fn segment_rect(a: Vertex, b: Vertex) -> crate::model::Rect {
    crate::model::Rect::new(a.0.min(b.0), a.1.min(b.1), (a.0 - b.0).abs(), (a.1 - b.1).abs())
        .inflated(theme::CANVAS_EDGE_WIDTH_PX / 2.0)
}

fn place_labels(
    routes: &mut [(usize, Vec<Vertex>)],
    edges: &[Edge],
    nodes: &[PlacedNode],
    groups: &[PlacedNode],
    horizontal: bool,
) -> Vec<Option<Vertex>> {
    let clearance = crate::model::CORNER_RADIUS_PX + theme::CANVAS_EDGE_WIDTH_PX;
    let obstacles: Vec<_> = nodes
        .iter()
        .map(|node| label_rect(node.center, node.size))
        .chain(groups.iter().map(|group| {
            let size = label_size(&group.label);
            label_rect((group.center.0, group.center.1 - group.size.1 / 2.0 + size.1 / 2.0), size)
        }))
        .collect();
    let mut exterior = vec![None; routes.len()];
    loop {
        let mut labels = vec![None; routes.len()];
        let mut occupied = Vec::new();
        let mut rerouted = false;
        for (index, (edge, points)) in routes.iter().enumerate() {
            let Some(text) = edges[*edge].spec.label.as_deref() else { continue };
            let size = label_size(text);
            let candidate = points.windows(2).enumerate().find_map(|(segment, pair)| {
                let (a, b) = (pair[0], pair[1]);
                let fits = (a.1 == b.1 && (a.0 - b.0).abs() >= size.0 + clearance * 2.0)
                    || (a.0 == b.0 && (a.1 - b.1).abs() >= size.1 + clearance * 2.0);
                if !fits {
                    return None;
                }
                let center = match exterior[index] {
                    Some((span, center)) if segment == span => center,
                    Some(_) => return None,
                    None => ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0),
                };
                let rect = label_rect(center, size).inflated(clearance);
                let blocked =
                    obstacles.iter().chain(&occupied).any(|obstacle| rect.intersects(obstacle))
                        || routes.iter().enumerate().any(|(other, (_, path))| {
                            path.windows(2).enumerate().any(|(step, pair)| {
                                (other != index || step != segment)
                                    && rect.intersects(&segment_rect(pair[0], pair[1]))
                            })
                        });
                (!blocked).then_some(center)
            });
            if let Some(center) = candidate {
                labels[index] = Some(center);
                occupied.push(label_rect(center, size).inflated(clearance));
                continue;
            }
            let axes = |(x, y): Vertex| if horizontal { (x, y) } else { (y, x) };
            let (right, low, high) = routes
                .iter()
                .flat_map(|(_, path)| path.iter().copied())
                .chain(
                    obstacles
                        .iter()
                        .chain(&occupied)
                        .flat_map(|rect| [(rect.x, rect.y), (rect.right(), rect.bottom())]),
                )
                .map(axes)
                .fold((f32::MIN, f32::MAX, f32::MIN), |(right, low, high), point| {
                    (right.max(point.0), low.min(point.1), high.max(point.1))
                });
            let size = axes(size);
            let start = axes(points[0]);
            let end = axes(points[points.len() - 1]);
            let cross_port = start.0 == axes(points[1]).0;
            let self_loop = edges[*edge].from == edges[*edge].to;
            let keep = if cross_port && !self_loop && points.len() > 4 { 2 } else { 1 };
            let last = points.len() - keep - 1;
            let (mut a, mut b) = if points.len() > keep * 2 {
                (axes(points[keep]), axes(points[last]))
            } else {
                let middle = ((start.0 + end.0) / 2.0, (start.1 + end.1) / 2.0);
                (
                    ((start.0 + middle.0) / 2.0, (start.1 + middle.1) / 2.0),
                    ((end.0 + middle.0) / 2.0, (end.1 + middle.1) / 2.0),
                )
            };
            let side = if self_loop { 1.0 } else { -1.0 };
            let cross = if self_loop { high } else { low } + side * (size.1 + clearance * 2.0);
            let outer = right + size.0 + clearance * EXTERIOR_LABEL_CLEARANCE_FACTOR;
            let farther = cross + side * (size.1 + clearance * 2.0);
            let mut detour = points[..keep].to_vec();
            let loop_end = b;
            if self_loop {
                let source = &nodes[edges[*edge].from];
                let main = axes(source.center).0;
                let band_end = nodes
                    .iter()
                    .filter(|node| axes(node.center).0 == main)
                    .map(|node| main + axes(node.size).0 / 2.0)
                    .fold(main, f32::max);
                detour.push(axes(a));
                a.0 = band_end + clearance;
                b.0 = band_end + clearance * 2.0;
            }
            let label_segment = detour.len() + 1;
            detour.extend(
                [a, (a.0, cross), (outer, cross), (outer, farther), (b.0, farther), b]
                    .into_iter()
                    .map(axes),
            );
            if self_loop {
                detour.push(axes(loop_end));
            }
            detour.extend_from_slice(&points[points.len() - keep..]);
            exterior[index] =
                Some((label_segment, axes((outer - size.0 / 2.0 - clearance * 2.0, cross))));
            routes[index].1 = detour;
            rerouted = true;
            break;
        }
        if !rerouted {
            return labels;
        }
    }
}

pub(super) type Axes = (f32, f32);

#[derive(Default)]
pub(super) struct Items {
    pub(super) rank: Vec<usize>,
    pub(super) cross: Vec<f32>,
    pub(super) extra: Vec<f32>,
    pub(super) owner: Vec<Option<usize>>,
    main: Vec<f32>,
}

impl Items {
    fn push(&mut self, rank: usize, main: f32, cross: f32, owner: Option<usize>) -> usize {
        self.rank.push(rank);
        self.main.push(main);
        self.cross.push(cross);
        self.extra.push(0.0);
        self.owner.push(owner);
        self.rank.len() - 1
    }
}

struct Chain {
    edge: usize,
    path: Vec<usize>,
}

fn mean_or(values: impl Iterator<Item = f32>, fallback: f32) -> f32 {
    let (sum, count) = values.fold((0.0, 0.0), |(sum, count), value| (sum + value, count + 1.0));
    if count > 0.0 { sum / count } else { fallback }
}

fn order_layers(layers: &mut [Vec<usize>], up: &[Vec<usize>], down: &[Vec<usize>]) {
    let mut slot = vec![0.0_f32; up.len()];
    for item in layers.iter().flat_map(|layer| layer.iter().enumerate()) {
        slot[*item.1] = item.0 as f32;
    }
    for sweep in 0..theme::DIAGRAM_ORDER_SWEEPS {
        let downward = sweep % 2 == 0;
        let near = if downward { up } else { down };
        let mut levels: Vec<usize> = (0..layers.len()).collect();
        if !downward {
            levels.reverse();
        }
        for level in levels {
            let mut keyed: Vec<(f32, usize)> = layers[level]
                .iter()
                .map(|item| {
                    (mean_or(near[*item].iter().map(|other| slot[*other]), slot[*item]), *item)
                })
                .collect();
            keyed.sort_by(|a, b| a.0.total_cmp(&b.0));
            for (position, (_, item)) in keyed.iter().enumerate() {
                slot[*item] = position as f32;
            }
            layers[level] = keyed.into_iter().map(|(_, item)| item).collect();
        }
    }
}

fn place_layer(
    layer: &[usize],
    items: &Items,
    center: &mut [f32],
    wanted: impl Fn(usize, &[f32]) -> f32,
) {
    let mut end: Option<f32> = None;
    for &item in layer {
        let half = items.cross[item] / 2.0;
        let want = wanted(item, center);
        let at = match end {
            Some(end) => want.max(end + theme::DIAGRAM_NODE_GAP_PX + half),
            None => want,
        };
        center[item] = at;
        end = Some(at + half + items.extra[item]);
    }
}

#[derive(Debug, Clone)]
pub struct PlacedNode {
    pub label: String,
    pub shape: DiagramShape,
    pub center: Vertex,
    pub size: (f32, f32),
    pub style: NodeStyle,
}

impl PlacedNode {
    pub(super) fn boxed(label: String, center: Vertex, size: (f32, f32)) -> Self {
        Self { label, shape: DiagramShape::Box, center, size, style: NodeStyle::default() }
    }
}

#[derive(Debug, Clone)]
pub struct PlacedEdge {
    pub tail: Vertex,
    pub tip: Vertex,
    pub label: Option<String>,
    pub label_center: Vertex,
    pub arrow: bool,
    pub back: bool,
    pub dashed: bool,
}

#[derive(Debug, Clone)]
pub struct FlowchartLayout {
    pub size: (f32, f32),
    pub groups: Vec<PlacedNode>,
    pub nodes: Vec<PlacedNode>,
    pub edges: Vec<PlacedEdge>,
}

impl From<FlowchartLayout> for DiagramLayout {
    fn from(layout: FlowchartLayout) -> Self {
        let mut diagram = Self {
            size: layout.size,
            groups: layout.groups,
            nodes: layout.nodes,
            ..Self::default()
        };
        for edge in layout.edges {
            if !edge.dashed || push_dashes(&mut diagram.strokes, edge.tail, edge.tip).is_err() {
                diagram.strokes.push((edge.tail, edge.tip));
            }
            if edge.arrow {
                diagram.arrows.push((edge.tail, edge.tip));
            }
            if edge.back {
                diagram.arrows.push((edge.tip, edge.tail));
            }
            if let Some(label) = edge.label {
                let (width, height) = label_size(&label);
                let (x, y) = edge.label_center;
                diagram.labels.push(((x - width / 2.0, y - height / 2.0), label));
            }
        }
        diagram
    }
}
