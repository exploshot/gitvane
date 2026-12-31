use std::collections::HashSet;

use shared_types::{ReviewRelationKind, ReviewRole};

use crate::hunk_walk::{HunkWalk, WalkUnit};

pub const FIT_LINKS_PER_PART: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FitGap {
    Unconnected,
    Unused,
    Untested,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FitLink {
    pub unit: usize,
    pub kind: ReviewRelationKind,
    pub via: Option<String>,
    pub incoming: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FitPart {
    pub unit: usize,
    pub links: Vec<FitLink>,
    pub more_links: usize,
    pub gaps: Vec<FitGap>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FitStep {
    pub title: String,
    pub parts: Vec<FitPart>,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FitReport<'a> {
    pub steps: Vec<FitStep>,
    pub units: &'a [WalkUnit],
}

fn names(content: &str, name: &str) -> bool {
    let joins = |character: char| character.is_alphanumeric() || character == '_';
    content.match_indices(name).any(|(start, found)| {
        !content[..start].chars().next_back().is_some_and(joins)
            && !content[start + found.len()..].chars().next().is_some_and(joins)
    })
}

pub fn line_naming<'a>(lines: impl IntoIterator<Item = (u32, &'a str)>, name: &str) -> Option<u32> {
    lines.into_iter().find(|(_, content)| names(content, name)).map(|(line, _)| line)
}

fn links(walk: &HunkWalk) -> Vec<Vec<FitLink>> {
    let mut links = vec![Vec::new(); walk.units.len()];
    for edge in walk.edges.iter().chain(&walk.beyond) {
        if edge.kind == ReviewRelationKind::SiblingPath {
            continue;
        }
        for (own, unit, incoming) in [(edge.to, edge.from, true), (edge.from, edge.to, false)] {
            if let Some(list) = links.get_mut(own) {
                list.push(FitLink { unit, kind: edge.kind, via: edge.via.clone(), incoming });
            }
        }
    }
    for list in &mut links {
        list.sort_by_key(|link| (!link.incoming, link.kind, link.unit));
    }
    links
}

fn tested_files<'a>(walk: &'a HunkWalk, links: &[Vec<FitLink>]) -> HashSet<&'a str> {
    let tests = |link: &FitLink| {
        !link.incoming
            && (link.kind == ReviewRelationKind::TestSubject
                || walk.units.get(link.unit).is_some_and(|other| other.role == ReviewRole::Test))
    };
    walk.units
        .iter()
        .zip(links)
        .filter(|(_, links)| links.iter().any(tests))
        .map(|(unit, _)| unit.file_id.as_str())
        .collect()
}

fn gaps(unit: &WalkUnit, links: &[FitLink], tested: bool) -> Vec<FitGap> {
    let behaviour = match unit.role {
        ReviewRole::Contract | ReviewRole::Core | ReviewRole::Caller => true,
        ReviewRole::Isolated => unit.defines,
        ReviewRole::Test | ReviewRole::Derived => false,
    };
    let used =
        links.iter().any(|link| !link.incoming && link.kind != ReviewRelationKind::TestSubject);
    [
        (links.is_empty(), FitGap::Unconnected),
        (unit.defines && !links.is_empty() && !used && behaviour, FitGap::Unused),
        (behaviour && !tested, FitGap::Untested),
    ]
    .into_iter()
    .filter_map(|(present, gap)| present.then_some(gap))
    .collect()
}

impl HunkWalk {
    pub fn fit(&self) -> Vec<FitStep> {
        let mut links = links(self);
        let tested = tested_files(self, &links);
        self.stacks
            .iter()
            .map(|stack| FitStep {
                title: stack.title.clone(),
                parts: stack
                    .units
                    .iter()
                    .filter_map(|&index| {
                        let unit = self.units.get(index)?;
                        let mut own = std::mem::take(links.get_mut(index)?);
                        let gaps = gaps(unit, &own, tested.contains(unit.file_id.as_str()));
                        let more_links = own.len().saturating_sub(FIT_LINKS_PER_PART);
                        own.truncate(FIT_LINKS_PER_PART);
                        Some(FitPart { unit: index, links: own, more_links, gaps })
                    })
                    .collect(),
            })
            .collect()
    }
}
