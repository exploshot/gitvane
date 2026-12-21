use crate::model::Vertex;
use crate::model::mermaid_sequence::{box_width, label_size};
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
    Decision,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Node {
    id: String,
    label: String,
    shape: DiagramShape,
    labelled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Edge {
    from: usize,
    to: usize,
    label: Option<String>,
    arrow: bool,
    visible: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct EdgeSpec {
    label: Option<String>,
    arrow: bool,
    visible: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Flowchart {
    direction: Direction,
    nodes: Vec<Node>,
    edges: Vec<Edge>,
}

const KEYWORDS: [&str; 2] = ["graph", "flowchart"];
const COMMENT_PREFIX: &str = "%%";
const LABEL_ESCAPES: [(&str, &str); 3] = [("<br/>", "\n"), ("&lt;", "<"), ("&gt;", ">")];
const SHAPE_DELIMITERS: [(&str, &str, DiagramShape); 13] = [
    ("((", "))", DiagramShape::Rounded),
    ("([", "])", DiagramShape::Rounded),
    ("[(", ")]", DiagramShape::Box),
    ("[[", "]]", DiagramShape::Box),
    ("{{", "}}", DiagramShape::Decision),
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
const INVISIBLE_LINK: char = '~';
const END_MARKERS: [char; 2] = ['o', 'x'];
const DASH: char = '-';
const LABEL_BAR: char = '|';
const GROUP_SEPARATOR: char = '&';
const TEXT_EDGE_OPEN: &str = "--";
const TEXT_EDGE_CLOSERS: [&str; 2] = ["-->", "---"];
const IGNORED_KEYWORDS: [&str; 6] =
    ["style", "classDef", "class", "linkStyle", "click", "direction"];
const SUBGRAPH_KEYWORD: &str = "subgraph";
const SUBGRAPH_END: &str = "end";
const OPEN_LINK_MIN: usize = 3;
pub(super) const QUOTE: char = '"';

pub(super) fn content_lines(source: &str) -> impl Iterator<Item = &str> {
    source
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with(COMMENT_PREFIX))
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

fn parse_node(text: &str) -> Result<(Node, &str), MermaidError> {
    let text = text.trim_start();
    let (id, rest) = split_while(text, is_id_char);
    if id.is_empty() {
        return Err(MermaidError::Malformed);
    }
    let Some(&(open, ..)) = SHAPE_DELIMITERS.iter().find(|(open, ..)| rest.starts_with(open))
    else {
        let node = Node {
            id: id.to_owned(),
            label: id.to_owned(),
            shape: DiagramShape::Box,
            labelled: false,
        };
        return Ok((node, rest));
    };
    let inner = &rest[open.len()..];
    let (close, shape, length) = SHAPE_DELIMITERS
        .iter()
        .filter(|(candidate, ..)| *candidate == open)
        .filter_map(|(_, close, shape)| inner.find(close).map(|at| (*close, *shape, at)))
        .min_by_key(|(.., at)| *at)
        .ok_or(MermaidError::Malformed)?;
    let label = inner[..length].trim().trim_matches(QUOTE).trim();
    if label.is_empty() {
        return Err(MermaidError::Malformed);
    }
    let label =
        LABEL_ESCAPES.iter().fold(label.to_owned(), |label, &(from, to)| label.replace(from, to));
    let node = Node { id: id.to_owned(), label, shape, labelled: true };
    Ok((node, &inner[length + close.len()..]))
}

fn end_marker(token: &str, rest: &str) -> Option<usize> {
    let dashes = token.len() >= 2 && token.chars().all(|character| character == DASH);
    let after = rest.strip_prefix(END_MARKERS)?;
    (dashes && after.starts_with(char::is_whitespace)).then_some(rest.len() - after.len())
}

fn parse_edge(text: &str) -> Result<(EdgeSpec, &str), MermaidError> {
    let text = text.trim_start();
    let (token, rest) = split_while(text, |character| EDGE_CHARS.contains(&character));
    let (marked, rest) = match end_marker(token, rest) {
        Some(skip) => (true, &rest[skip..]),
        None => (false, rest),
    };
    if !marked && token == TEXT_EDGE_OPEN {
        let (caption, closer) = TEXT_EDGE_CLOSERS
            .iter()
            .filter_map(|closer| rest.find(closer).map(|at| (at, closer)))
            .min_by_key(|(at, _)| *at)
            .map(|(at, _)| rest.split_at(at))
            .ok_or(MermaidError::Unsupported)?;
        let label = caption.trim().trim_matches(QUOTE).trim();
        let (closing, after) = parse_edge(closer)?;
        let label = Some(label.to_owned()).filter(|label| !label.is_empty());
        return Ok((EdgeSpec { label, ..closing }, after));
    }
    let arrow = marked || token.ends_with('>');
    if token.len() < 2 || !(arrow || token.len() >= OPEN_LINK_MIN) {
        return Err(MermaidError::Unsupported);
    }
    let visible = !token.starts_with(INVISIBLE_LINK);
    let rest = rest.trim_start();
    let Some(labelled) = rest.strip_prefix(LABEL_BAR) else {
        return Ok((EdgeSpec { label: None, arrow, visible }, rest));
    };
    let Some(length) = labelled.find(LABEL_BAR) else { return Err(MermaidError::Malformed) };
    let label = labelled[..length].trim().trim_matches(QUOTE).to_owned();
    let label = Some(label).filter(|label| !label.is_empty());
    Ok((EdgeSpec { label, arrow, visible }, &labelled[length + 1..]))
}

impl Flowchart {
    fn node_index(&mut self, node: Node) -> Result<usize, MermaidError> {
        if let Some(index) = self.nodes.iter().position(|known| known.id == node.id) {
            if node.labelled {
                self.nodes[index] = node;
            }
            return Ok(index);
        }
        if self.nodes.len() >= theme::DIAGRAM_MAX_NODES {
            return Err(MermaidError::TooLarge);
        }
        self.nodes.push(node);
        Ok(self.nodes.len() - 1)
    }

    pub(super) fn empty(direction: Direction) -> Self {
        Self { direction, nodes: Vec::new(), edges: Vec::new() }
    }

    pub(super) fn state(
        &mut self,
        id: &str,
        label: &str,
        shape: DiagramShape,
    ) -> Result<usize, MermaidError> {
        self.node_index(Node { id: id.to_owned(), label: label.to_owned(), shape, labelled: true })
    }

    pub(super) fn known_state(&self, id: &str) -> Option<usize> {
        self.nodes.iter().position(|node| node.id == id)
    }

    pub(super) fn connect(
        &mut self,
        from: usize,
        to: usize,
        label: Option<String>,
        arrow: bool,
    ) -> Result<(), MermaidError> {
        self.link(from, to, EdgeSpec { label, arrow, visible: true })
    }

    fn link(&mut self, from: usize, to: usize, spec: EdgeSpec) -> Result<(), MermaidError> {
        if self.edges.len() >= theme::DIAGRAM_MAX_EDGES {
            return Err(MermaidError::TooLarge);
        }
        let EdgeSpec { label, arrow, visible } = spec;
        self.edges.push(Edge { from, to, label, arrow, visible });
        Ok(())
    }

    pub(super) fn set_direction(&mut self, direction: Direction) {
        self.direction = direction;
    }

    pub(super) fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    fn node_group<'a>(&mut self, text: &'a str) -> Result<(Vec<usize>, &'a str), MermaidError> {
        let mut members = Vec::new();
        let mut rest = text;
        loop {
            let (node, after) = parse_node(rest)?;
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

    fn is_structural(statement: &str) -> bool {
        let (word, rest) = split_while(statement, is_id_char);
        let spaced = rest.starts_with(char::is_whitespace);
        let continues_edge = rest.trim_start().starts_with(|character| {
            EDGE_CHARS.contains(&character) || character == GROUP_SEPARATOR
        });
        statement == SUBGRAPH_END
            || (word == SUBGRAPH_KEYWORD && spaced)
            || (IGNORED_KEYWORDS.contains(&word) && spaced && !continues_edge)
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
        let mut chart = Self { direction, nodes: Vec::new(), edges: Vec::new() };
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
            if !statement.is_empty() && !Self::is_structural(statement) {
                chart.statement(statement)?;
            }
        }
        if chart.nodes.is_empty() {
            return Err(MermaidError::Malformed);
        }
        Ok(chart)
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
        let horizontal = self.direction.horizontal();
        let reversed = self.direction.reversed();
        let axes =
            |(width, height): Axes| if horizontal { (width, height) } else { (height, width) };
        let rank = self.ranks();
        let sizes: Vec<Axes> = self
            .nodes
            .iter()
            .map(|node| {
                let width = node.label.lines().map(box_width).fold(0.0, f32::max);
                let extra_lines = node.label.lines().count().saturating_sub(1);
                let height = theme::DIAGRAM_NODE_HEIGHT_PX
                    + extra_lines as f32 * theme::DIAGRAM_LABEL_HEIGHT_PX;
                (width, height)
            })
            .collect();
        let mut items = Items::default();
        for (index, size) in sizes.iter().enumerate() {
            let (main, cross) = axes(*size);
            items.push(rank[index] * RANK_STEP, main, cross);
        }
        let mut chains = Vec::new();
        let mut loops = Vec::new();
        for (index, edge) in self.edges.iter().enumerate().filter(|(_, edge)| edge.visible) {
            let label = edge.label.as_deref().map(|text| axes(label_size(text)));
            if edge.from == edge.to {
                let cross = label.map_or(0.0, |(_, cross)| cross);
                if let Some((main, _)) = label {
                    items.main[edge.from] = items.main[edge.from].max(main);
                }
                loops.push(SelfLoop {
                    edge: index,
                    offset: items.extra[edge.from],
                    label_cross: cross,
                });
                items.extra[edge.from] += theme::DIAGRAM_SELF_LOOP_PX + cross;
                continue;
            }
            let flipped = rank[edge.from] > rank[edge.to];
            let (upper, lower) = if flipped { (edge.to, edge.from) } else { (edge.from, edge.to) };
            let between = items.rank[upper] + 1..items.rank[lower];
            let label_step = between.len().saturating_sub(1) / 2;
            let mut path = vec![upper];
            let mut label_item = None;
            for (step, level) in between.enumerate() {
                let carries = step == label_step && label.is_some();
                let (main, cross) = match label {
                    Some(size) if carries => size,
                    _ => (theme::DIAGRAM_EDGE_LANE_PX, theme::DIAGRAM_EDGE_LANE_PX),
                };
                let dummy = items.push(level, main, cross);
                if carries {
                    label_item = Some(dummy);
                }
                path.push(dummy);
            }
            path.push(lower);
            chains.push(Chain { edge: index, path, flipped, label: label_item });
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
        let mut band = vec![(0.0, 0.0); depth];
        let mut cursor = 0.0;
        for (level, layer) in layers.iter().enumerate().filter(|(_, layer)| !layer.is_empty()) {
            let extent = layer.iter().map(|item| items.main[*item]).fold(0.0, f32::max);
            band[level] = (cursor, cursor + extent);
            cursor += extent + theme::DIAGRAM_RANK_GAP_PX;
        }
        let total_main = (cursor - theme::DIAGRAM_RANK_GAP_PX).max(0.0);
        let left =
            (0..count).map(|item| center[item] - items.cross[item] / 2.0).fold(f32::MAX, f32::min);
        let total_cross = (0..count)
            .map(|item| center[item] + items.cross[item] / 2.0 + items.extra[item])
            .fold(f32::MIN, f32::max)
            - left;
        let margin = theme::DIAGRAM_MARGIN_PX;
        let screen = |main: f32, cross: f32| {
            let main = margin + if reversed { total_main - main } else { main };
            let cross = cross - left + margin;
            if horizontal { (main, cross) } else { (cross, main) }
        };
        let middle = |item: usize| (band[items.rank[item]].0 + band[items.rank[item]].1) / 2.0;
        let nodes: Vec<PlacedNode> = self
            .nodes
            .iter()
            .enumerate()
            .map(|(index, node)| PlacedNode {
                label: node.label.clone(),
                shape: node.shape,
                center: screen(middle(index), center[index]),
                size: sizes[index],
            })
            .collect();
        let mut edges = Vec::new();
        for chain in &chains {
            let edge = &self.edges[chain.edge];
            let mut points: Vec<Axes> = Vec::new();
            for (step, &item) in chain.path.iter().enumerate() {
                let (start, end) = band[items.rank[item]];
                let at = center[item];
                let half = if item < sizes.len() { Some(axes(sizes[item]).0 / 2.0) } else { None };
                if step > 0 {
                    points.push((start, at));
                    points.extend(half.map(|half| (middle(item) - half, at)));
                }
                if step + 1 < chain.path.len() {
                    points.extend(half.map(|half| (middle(item) + half, at)));
                    points.push((end, at));
                }
            }
            points.dedup();
            if chain.flipped {
                points.reverse();
            }
            let segments = points.len() - 1;
            for (step, pair) in points.windows(2).enumerate() {
                let tail = screen(pair[0].0, pair[0].1);
                let carries = step == 0 && chain.label.is_some();
                edges.push(PlacedEdge {
                    tail,
                    tip: screen(pair[1].0, pair[1].1),
                    label: edge.label.clone().filter(|_| carries),
                    label_center: chain
                        .label
                        .map_or(tail, |item| screen(middle(item), center[item])),
                    arrow: edge.arrow && step + 1 == segments,
                });
            }
        }
        for self_loop in &loops {
            let edge = &self.edges[self_loop.edge];
            let (main_size, cross_size) = axes(sizes[edge.from]);
            let (main, base) = (middle(edge.from), center[edge.from] + cross_size / 2.0);
            let rail = base + self_loop.offset + theme::DIAGRAM_SELF_LOOP_PX;
            let quarter = main_size / 4.0;
            let corners = [
                (main - quarter, base),
                (main - quarter, rail),
                (main + quarter, rail),
                (main + quarter, base),
            ];
            let label_center = screen(main, rail + self_loop.label_cross / 2.0);
            for (step, pair) in corners.windows(2).enumerate() {
                edges.push(PlacedEdge {
                    tail: screen(pair[0].0, pair[0].1),
                    tip: screen(pair[1].0, pair[1].1),
                    label: edge.label.clone().filter(|_| step == 1),
                    label_center,
                    arrow: edge.arrow && step == 2,
                });
            }
        }
        let (width, height) =
            if horizontal { (total_main, total_cross) } else { (total_cross, total_main) };
        FlowchartLayout { size: (width + margin * 2.0, height + margin * 2.0), nodes, edges }
    }
}

const RANK_STEP: usize = 2;

type Axes = (f32, f32);

#[derive(Default)]
struct Items {
    rank: Vec<usize>,
    main: Vec<f32>,
    cross: Vec<f32>,
    extra: Vec<f32>,
}

impl Items {
    fn push(&mut self, rank: usize, main: f32, cross: f32) -> usize {
        self.rank.push(rank);
        self.main.push(main);
        self.cross.push(cross);
        self.extra.push(0.0);
        self.rank.len() - 1
    }
}

struct Chain {
    edge: usize,
    path: Vec<usize>,
    flipped: bool,
    label: Option<usize>,
}

struct SelfLoop {
    edge: usize,
    offset: f32,
    label_cross: f32,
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
}

#[derive(Debug, Clone)]
pub struct PlacedEdge {
    pub tail: Vertex,
    pub tip: Vertex,
    pub label: Option<String>,
    pub label_center: Vertex,
    pub arrow: bool,
}

#[derive(Debug, Clone)]
pub struct FlowchartLayout {
    pub size: (f32, f32),
    pub nodes: Vec<PlacedNode>,
    pub edges: Vec<PlacedEdge>,
}
