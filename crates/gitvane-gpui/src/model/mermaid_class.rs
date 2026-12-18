use crate::model::Vertex;
use crate::model::mermaid_flowchart::{
    DiagramShape, MermaidError, PlacedNode, QUOTE, content_lines, is_id_char, split_while,
};
use crate::model::mermaid_sequence::{
    DiagramLayout, box_width, checked_label, dashes, text_width, within_budget,
};
use crate::theme;

const HEADER: &str = "classDiagram";
const CLASS_KEYWORD: &str = "class";
const BLOCK_OPEN: &str = "{";
const BLOCK_CLOSE: &str = "}";
const MEMBER_SEPARATOR: char = ':';
const RELATIONS: [&str; 14] = [
    "<|--", "--|>", "*--", "--*", "o--", "--o", "<--", "-->", "<|..", "..|>", "<..", "..>", "--",
    "..",
];
const RELATION_CHARS: [char; 7] = ['<', '|', '*', 'o', '-', '.', '>'];
const TAIL_HEADS: [char; 3] = ['<', '*', 'o'];
const TIP_HEADS: [char; 3] = ['>', '*', 'o'];
const DASH: char = '.';
const CIRCLE_HEAD: char = 'o';

#[derive(Debug, Clone, PartialEq, Eq)]
struct Class {
    name: String,
    members: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Relation {
    from: usize,
    to: usize,
    from_cardinality: String,
    to_cardinality: String,
    label: String,
    head_at_from: bool,
    head_at_to: bool,
    dashed: bool,
}

#[derive(Default)]
struct Chart {
    classes: Vec<Class>,
    relations: Vec<Relation>,
    members: usize,
    open: Option<usize>,
}

fn cardinality(text: &str) -> Result<(String, &str), MermaidError> {
    let text = text.trim_start();
    let Some(quoted) = text.strip_prefix(QUOTE) else { return Ok((String::new(), text)) };
    let (value, rest) = quoted.split_once(QUOTE).ok_or(MermaidError::Malformed)?;
    Ok((checked_label(value)?, rest.trim_start()))
}

impl Chart {
    fn class(&mut self, name: &str) -> Result<usize, MermaidError> {
        if name.is_empty() || !name.chars().all(is_id_char) {
            return Err(MermaidError::Malformed);
        }
        if let Some(index) = self.classes.iter().position(|class| class.name == name) {
            return Ok(index);
        }
        if self.classes.len() >= theme::DIAGRAM_MAX_NODES {
            return Err(MermaidError::TooLarge);
        }
        self.classes.push(Class { name: name.to_owned(), members: Vec::new() });
        Ok(self.classes.len() - 1)
    }

    fn member(&mut self, class: usize, text: &str) -> Result<(), MermaidError> {
        if self.members >= theme::CLASS_MAX_MEMBERS {
            return Err(MermaidError::TooLarge);
        }
        self.members += 1;
        self.classes[class].members.push(checked_label(text)?);
        Ok(())
    }

    fn declaration(&mut self, rest: &str) -> Result<(), MermaidError> {
        let (name, after) = split_while(rest.trim_start(), is_id_char);
        let index = self.class(name)?;
        match after.trim() {
            "" => Ok(()),
            BLOCK_OPEN => {
                self.open = Some(index);
                Ok(())
            }
            _ => Err(MermaidError::Unsupported),
        }
    }

    fn relation(&mut self, from_name: &str, rest: &str) -> Result<(), MermaidError> {
        let (from_cardinality, rest) = cardinality(rest)?;
        let (token, after) = split_while(rest, |character| RELATION_CHARS.contains(&character));
        let (token, rest) = match token.strip_suffix(CIRCLE_HEAD) {
            Some(shorter) if after.starts_with(is_id_char) => rest.split_at(shorter.len()),
            _ => (token, after),
        };
        if !RELATIONS.contains(&token) {
            return Err(MermaidError::Unsupported);
        }
        if self.relations.len() >= theme::DIAGRAM_MAX_EDGES {
            return Err(MermaidError::TooLarge);
        }
        let (to_cardinality, rest) = cardinality(rest)?;
        let (to_name, rest) = split_while(rest, is_id_char);
        let label = match rest.trim_start().strip_prefix(MEMBER_SEPARATOR) {
            Some(text) => checked_label(text)?,
            None if rest.trim().is_empty() => String::new(),
            None => return Err(MermaidError::Malformed),
        };
        let (from, to) = (self.class(from_name)?, self.class(to_name)?);
        if from == to {
            return Err(MermaidError::Unsupported);
        }
        self.relations.push(Relation {
            from,
            to,
            from_cardinality,
            to_cardinality,
            label,
            head_at_from: token.starts_with(TAIL_HEADS),
            head_at_to: token.ends_with(TIP_HEADS),
            dashed: token.contains(DASH),
        });
        Ok(())
    }

    fn statement(&mut self, line: &str) -> Result<(), MermaidError> {
        if let Some(index) = self.open {
            return match line {
                BLOCK_CLOSE => {
                    self.open = None;
                    Ok(())
                }
                _ => self.member(index, line),
            };
        }
        let (word, rest) = split_while(line, is_id_char);
        if word == CLASS_KEYWORD && rest.starts_with(char::is_whitespace) {
            return self.declaration(rest);
        }
        match rest.trim_start().strip_prefix(MEMBER_SEPARATOR) {
            Some(member) => {
                let index = self.class(word)?;
                self.member(index, member)
            }
            None => self.relation(word, rest),
        }
    }
}

fn clip(center: Vertex, size: Vertex, toward: Vertex) -> Vertex {
    let (dx, dy) = (toward.0 - center.0, toward.1 - center.1);
    let reach = (size.0 / 2.0 / dx.abs()).min(size.1 / 2.0 / dy.abs());
    (center.0 + dx * reach, center.1 + dy * reach)
}

pub fn class_layout(source: &str) -> Result<DiagramLayout, MermaidError> {
    let mut lines = content_lines(source);
    if lines.next() != Some(HEADER) {
        return Err(MermaidError::WrongKind);
    }
    let mut chart = Chart::default();
    for line in lines {
        chart.statement(line)?;
    }
    if chart.open.is_some() || chart.classes.is_empty() {
        return Err(MermaidError::Malformed);
    }
    let margin = theme::DIAGRAM_MARGIN_PX;
    let header = theme::DIAGRAM_NODE_HEIGHT_PX;
    let sizes: Vec<Vertex> = chart
        .classes
        .iter()
        .map(|class| {
            let widest = class
                .members
                .iter()
                .map(|member| box_width(member))
                .fold(box_width(&class.name), f32::max);
            (widest, header + class.members.len() as f32 * theme::CLASS_MEMBER_ROW_PX)
        })
        .collect();
    let cell_width = sizes.iter().map(|size| size.0).fold(0.0, f32::max) + theme::CLASS_GRID_GAP_PX;
    let cell_height =
        sizes.iter().map(|size| size.1).fold(0.0, f32::max) + theme::CLASS_GRID_GAP_PX;
    let columns = (chart.classes.len() as f32).sqrt().ceil() as usize;
    let (mut nodes, mut strokes, mut arrows, mut labels) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut centers = Vec::new();
    for (index, (class, size)) in chart.classes.iter().zip(&sizes).enumerate() {
        let left = margin + (index % columns) as f32 * cell_width;
        let top = margin + (index / columns) as f32 * cell_height;
        let x = left + size.0 / 2.0;
        centers.push(((x, top + size.1 / 2.0), *size));
        nodes.push(PlacedNode {
            label: class.name.clone(),
            shape: DiagramShape::Box,
            center: (x, top + header / 2.0),
            size: (size.0, header),
        });
        if !class.members.is_empty() {
            let body = size.1 - header;
            nodes.push(PlacedNode {
                label: String::new(),
                shape: DiagramShape::Box,
                center: (x, top + header + body / 2.0),
                size: (size.0, body),
            });
        }
        for (row, member) in class.members.iter().enumerate() {
            let y = top + header + row as f32 * theme::CLASS_MEMBER_ROW_PX;
            labels.push(((left + theme::DIAGRAM_NODE_PAD_PX / 2.0, y), member.clone()));
        }
    }
    for relation in &chart.relations {
        let ((from_center, from_size), (to_center, to_size)) =
            (centers[relation.from], centers[relation.to]);
        let tail = clip(from_center, from_size, to_center);
        let tip = clip(to_center, to_size, from_center);
        match relation.dashed {
            true => strokes.extend(dashes(tail, tip)),
            false => strokes.push((tail, tip)),
        }
        within_budget(&strokes)?;
        if relation.head_at_to {
            arrows.push((tail, tip));
        }
        if relation.head_at_from {
            arrows.push((tip, tail));
        }
        let middle = ((tail.0 + tip.0) / 2.0, (tail.1 + tip.1) / 2.0);
        let ends = [(tail, &relation.from_cardinality), (tip, &relation.to_cardinality)];
        labels.extend(
            ends.into_iter()
                .filter(|(_, text)| !text.is_empty())
                .map(|(at, text)| (at, text.clone())),
        );
        if !relation.label.is_empty() {
            labels.push((
                (middle.0 - text_width(&relation.label) / 2.0, middle.1),
                relation.label.clone(),
            ));
        }
    }
    let right = nodes.iter().map(|node| node.center.0 + node.size.0 / 2.0).fold(0.0, f32::max);
    let bottom = nodes.iter().map(|node| node.center.1 + node.size.1 / 2.0).fold(0.0, f32::max);
    Ok(DiagramLayout { size: (right + margin, bottom + margin), nodes, strokes, arrows, labels })
}
