use crate::model::Vertex;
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
const SHAPE_DELIMITERS: [(&str, &str, DiagramShape); 12] = [
    ("((", "))", DiagramShape::Rounded),
    ("([", "])", DiagramShape::Rounded),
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
    let node = Node { id: id.to_owned(), label: label.to_owned(), shape, labelled: true };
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
        for statement in lines.flat_map(|line| line.split(';')).map(str::trim) {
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

    fn layers(&self, ranks: &[usize]) -> Vec<Vec<usize>> {
        let Some(deepest) = ranks.iter().copied().max() else { return Vec::new() };
        let depth = deepest + 1;
        let mut layers = vec![Vec::new(); depth];
        for (node, rank) in ranks.iter().enumerate() {
            layers[*rank].push(node);
        }
        let mut slot = vec![0.0_f32; self.nodes.len()];
        for layer in &mut layers {
            let barycenter = |node: &usize, slot: &[f32]| {
                let parents: Vec<f32> = self
                    .edges
                    .iter()
                    .filter(|edge| edge.to == *node && ranks[edge.from] < ranks[*node])
                    .map(|edge| slot[edge.from])
                    .collect();
                if parents.is_empty() {
                    f32::MAX
                } else {
                    parents.iter().sum::<f32>() / parents.len() as f32
                }
            };
            layer.sort_by(|a, b| barycenter(a, &slot).total_cmp(&barycenter(b, &slot)));
            for (position, node) in layer.iter().enumerate() {
                slot[*node] = position as f32;
            }
        }
        layers
    }

    pub fn layout(&self) -> FlowchartLayout {
        let ranks = self.ranks();
        let layers = self.layers(&ranks);
        let horizontal = self.direction.horizontal();
        let sizes: Vec<(f32, f32)> = self
            .nodes
            .iter()
            .map(|node| {
                let width = node.label.chars().count() as f32 * theme::DIAGRAM_CHAR_WIDTH_PX
                    + theme::DIAGRAM_NODE_PAD_PX * 2.0;
                (width, theme::DIAGRAM_NODE_HEIGHT_PX)
            })
            .collect();
        let main_size = |node: usize| if horizontal { sizes[node].0 } else { sizes[node].1 };
        let cross_size = |node: usize| if horizontal { sizes[node].1 } else { sizes[node].0 };
        let layer_main: Vec<f32> = layers
            .iter()
            .map(|layer| layer.iter().map(|node| main_size(*node)).fold(0.0, f32::max))
            .collect();
        let layer_cross: Vec<f32> = layers
            .iter()
            .map(|layer| {
                layer.iter().map(|node| cross_size(*node)).sum::<f32>()
                    + theme::DIAGRAM_NODE_GAP_PX * layer.len().saturating_sub(1) as f32
            })
            .collect();
        let total_cross = layer_cross.iter().copied().fold(0.0, f32::max);
        let total_main = layer_main.iter().sum::<f32>()
            + theme::DIAGRAM_LAYER_GAP_PX * layers.len().saturating_sub(1) as f32;
        let mut centers = vec![(0.0, 0.0); self.nodes.len()];
        let mut main_start = 0.0;
        for (index, layer) in layers.iter().enumerate() {
            let main_center = main_start + layer_main[index] / 2.0;
            let mut cross = (total_cross - layer_cross[index]) / 2.0;
            for node in layer {
                let cross_center = cross + cross_size(*node) / 2.0;
                let main =
                    if self.direction.reversed() { total_main - main_center } else { main_center };
                centers[*node] =
                    if horizontal { (main, cross_center) } else { (cross_center, main) };
                cross += cross_size(*node) + theme::DIAGRAM_NODE_GAP_PX;
            }
            main_start += layer_main[index] + theme::DIAGRAM_LAYER_GAP_PX;
        }
        let margin = theme::DIAGRAM_MARGIN_PX;
        let (width, height) =
            if horizontal { (total_main, total_cross) } else { (total_cross, total_main) };
        let placed: Vec<PlacedNode> = self
            .nodes
            .iter()
            .enumerate()
            .map(|(index, node)| PlacedNode {
                label: node.label.clone(),
                shape: node.shape,
                center: (centers[index].0 + margin, centers[index].1 + margin),
                size: sizes[index],
            })
            .collect();
        let mut edges = Vec::new();
        for edge in self.edges.iter().filter(|edge| edge.visible) {
            let (from, to) = (&placed[edge.from], &placed[edge.to]);
            if edge.from == edge.to {
                edges.extend(self_loop(from, edge.label.clone(), edge.arrow));
                continue;
            }
            edges.push(PlacedEdge {
                tail: border_point(from, to.center),
                tip: border_point(to, from.center),
                label: edge.label.clone(),
                arrow: edge.arrow,
            });
        }
        let loop_pad = self
            .edges
            .iter()
            .filter(|edge| edge.visible && edge.from == edge.to)
            .map(|edge| {
                theme::DIAGRAM_SELF_LOOP_PX
                    + edge.label.as_deref().map_or(0.0, crate::model::mermaid_sequence::text_width)
            })
            .fold(0.0, f32::max);
        FlowchartLayout {
            size: (width + margin * 2.0 + loop_pad, height + margin * 2.0),
            nodes: placed,
            edges,
        }
    }
}

fn self_loop(node: &PlacedNode, label: Option<String>, arrow: bool) -> [PlacedEdge; 3] {
    let right = node.center.0 + node.size.0 / 2.0;
    let out = right + theme::DIAGRAM_SELF_LOOP_PX;
    let quarter = node.size.1 / 4.0;
    let (upper, lower) = (node.center.1 - quarter, node.center.1 + quarter);
    [
        PlacedEdge { tail: (right, upper), tip: (out, upper), label: None, arrow: false },
        PlacedEdge { tail: (out, upper), tip: (out, lower), label, arrow: false },
        PlacedEdge { tail: (out, lower), tip: (right, lower), label: None, arrow },
    ]
}

fn border_point(node: &PlacedNode, toward: Vertex) -> Vertex {
    let (dx, dy) = (toward.0 - node.center.0, toward.1 - node.center.1);
    let reach = |half: f32, delta: f32| if delta == 0.0 { f32::MAX } else { half / delta.abs() };
    let scale = reach(node.size.0 / 2.0, dx).min(reach(node.size.1 / 2.0, dy));
    if scale == f32::MAX {
        return node.center;
    }
    (node.center.0 + dx * scale, node.center.1 + dy * scale)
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
    pub arrow: bool,
}

#[derive(Debug, Clone)]
pub struct FlowchartLayout {
    pub size: (f32, f32),
    pub nodes: Vec<PlacedNode>,
    pub edges: Vec<PlacedEdge>,
}
