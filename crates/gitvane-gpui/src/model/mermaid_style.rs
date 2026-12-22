use std::collections::HashMap;

use crate::theme;

const STYLE_KEYWORD: &str = "style";
const CLASS_DEFINITION_KEYWORD: &str = "classDef";
const CLASS_USE_KEYWORD: &str = "class";
const DEFAULT_CLASS: &str = "default";
const MAX_CLASSES_PER_NODE: usize = 16;
const HEX_MARK: char = '#';
const HEX_RADIX: u32 = 16;
const SHORT_HEX_DIGITS: usize = 3;
const LONG_HEX_DIGITS: usize = 6;
const CHANNEL_MASK: u32 = 0xff;
const LUMA_WEIGHTS: [(u32, u32); 3] = [(16, 299), (8, 587), (0, 114)];
const LIGHT_FILL_LUMA: u32 = 128_000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NodeStyle {
    pub fill: Option<u32>,
    pub stroke: Option<u32>,
    pub text: Option<u32>,
}

fn colour(value: &str) -> Option<u32> {
    let digits = value.trim().strip_prefix(HEX_MARK)?;
    if !digits.chars().all(|digit| digit.is_ascii_hexdigit()) {
        return None;
    }
    let digits: String = match digits.len() {
        SHORT_HEX_DIGITS => digits.chars().flat_map(|digit| [digit, digit]).collect(),
        LONG_HEX_DIGITS => digits.to_owned(),
        _ => return None,
    };
    u32::from_str_radix(&digits, HEX_RADIX).ok()
}

impl NodeStyle {
    fn parse(properties: &str) -> Self {
        let mut style = Self::default();
        for (name, value) in properties.split([',', ';']).filter_map(|entry| entry.split_once(':'))
        {
            match name.trim() {
                "fill" => style.fill = colour(value),
                "stroke" => style.stroke = colour(value),
                "color" => style.text = colour(value),
                _ => {}
            }
        }
        style
    }

    fn over(self, base: Self) -> Self {
        Self {
            fill: self.fill.or(base.fill),
            stroke: self.stroke.or(base.stroke),
            text: self.text.or(base.text),
        }
    }

    pub fn ink(self) -> Option<u32> {
        let readable = |fill: u32| {
            let luma: u32 = LUMA_WEIGHTS
                .iter()
                .map(|(shift, weight)| ((fill >> shift) & CHANNEL_MASK) * weight)
                .sum();
            if luma > LIGHT_FILL_LUMA {
                theme::DIAGRAM_INK_ON_LIGHT
            } else {
                theme::DIAGRAM_INK_ON_DARK
            }
        };
        self.text.or(self.fill.map(readable))
    }
}

type Rules = HashMap<String, NodeStyle>;

fn add_rule(rules: &mut Rules, name: &str, rule: NodeStyle) {
    let known = rules.entry(name.to_owned()).or_default();
    *known = rule.over(*known);
}

fn layered(rules: &Rules, name: &str, base: NodeStyle) -> NodeStyle {
    rules.get(name).map_or(base, |rule| rule.over(base))
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct StyleSheet {
    classes: Rules,
    direct: Rules,
    tags: HashMap<String, Vec<String>>,
}

impl StyleSheet {
    pub(super) fn statement(&mut self, keyword: &str, rest: &str) -> bool {
        let Some((names, value)) = rest.trim().split_once(char::is_whitespace) else {
            return false;
        };
        let names = names.split(',');
        let rules = match keyword {
            STYLE_KEYWORD => &mut self.direct,
            CLASS_DEFINITION_KEYWORD => &mut self.classes,
            CLASS_USE_KEYWORD => {
                names.for_each(|name| self.tag(name, value.trim()));
                return true;
            }
            _ => return false,
        };
        let rule = NodeStyle::parse(value);
        names.for_each(|name| add_rule(rules, name, rule));
        true
    }

    pub(super) fn tag(&mut self, id: &str, class: &str) {
        let classes = self.tags.entry(id.to_owned()).or_default();
        if classes.len() < MAX_CLASSES_PER_NODE {
            classes.push(class.to_owned());
        }
    }

    pub(super) fn group(&self, id: &str) -> NodeStyle {
        self.resolve(id, NodeStyle::default())
    }

    pub(super) fn node(&self, id: &str) -> NodeStyle {
        self.resolve(id, layered(&self.classes, DEFAULT_CLASS, NodeStyle::default()))
    }

    fn resolve(&self, id: &str, base: NodeStyle) -> NodeStyle {
        let tagged = self
            .tags
            .get(id)
            .into_iter()
            .flatten()
            .fold(base, |style, class| layered(&self.classes, class, style));
        layered(&self.direct, id, tagged)
    }
}
