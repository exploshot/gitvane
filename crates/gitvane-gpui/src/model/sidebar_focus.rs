use std::collections::HashSet;

use gpui::Keystroke;

use super::commit_card::{CardMove, cursor_target};
use super::ref_folders::{RefEntry, group_entries};
use super::repository::{RefSection, RefSectionKind, SectionStates};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidebarTarget {
    Section(RefSectionKind),
    Folder(String),
    Row(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SidebarStop {
    pub target: SidebarTarget,
    pub row: usize,
    level: usize,
    expanded: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarKey {
    Move(CardMove),
    Collapse,
    Expand,
    Open,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidebarStep {
    Moved(SidebarStop),
    Toggle(SidebarTarget),
    Open(SidebarTarget),
}

#[derive(Debug, Default)]
pub struct SidebarFocus {
    cursor: Option<SidebarTarget>,
}

impl SidebarKey {
    pub fn of(keystroke: &Keystroke) -> Option<Self> {
        let modifiers = &keystroke.modifiers;
        if modifiers.control || modifiers.shift || modifiers.platform || modifiers.alt {
            return None;
        }
        match keystroke.key.as_str() {
            "down" => Some(Self::Move(CardMove::Next)),
            "up" => Some(Self::Move(CardMove::Previous)),
            "home" => Some(Self::Move(CardMove::First)),
            "end" => Some(Self::Move(CardMove::Last)),
            "left" => Some(Self::Collapse),
            "right" => Some(Self::Expand),
            "enter" => Some(Self::Open),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidebarRow {
    Header { section: usize },
    Heading { section: usize, label: String },
    Entry { section: usize, entry: RefEntry, indented: bool },
}

pub fn sidebar_rows(
    sections: &[RefSection],
    states: &SectionStates,
    collapsed_folders: &HashSet<String>,
) -> Vec<SidebarRow> {
    let mut rows = Vec::new();
    for (section, entry) in sections.iter().enumerate() {
        rows.push(SidebarRow::Header { section });
        if !entry.expanded(states) {
            continue;
        }
        for group in &entry.groups {
            if let Some(label) = &group.heading {
                rows.push(SidebarRow::Heading { section, label: label.clone() });
            }
            let indented = group.heading.is_some();
            rows.extend(
                group_entries(entry.kind, group, collapsed_folders)
                    .into_iter()
                    .map(|entry| SidebarRow::Entry { section, entry, indented }),
            );
        }
    }
    rows
}

pub fn sidebar_stops(
    sections: &[RefSection],
    states: &SectionStates,
    collapsed_folders: &HashSet<String>,
) -> Vec<SidebarStop> {
    sidebar_rows(sections, states, collapsed_folders)
        .into_iter()
        .enumerate()
        .filter_map(|(row, item)| match item {
            SidebarRow::Header { section } => {
                let entry = sections.get(section)?;
                Some(SidebarStop {
                    target: SidebarTarget::Section(entry.kind),
                    row,
                    level: 0,
                    expanded: Some(entry.expanded(states)),
                })
            }
            SidebarRow::Heading { .. } => None,
            SidebarRow::Entry { entry: RefEntry::Folder(folder), .. } => Some(SidebarStop {
                target: SidebarTarget::Folder(folder.key),
                row,
                level: folder.depth + 1,
                expanded: Some(folder.expanded),
            }),
            SidebarRow::Entry { entry: RefEntry::Leaf { row: leaf, depth }, .. } => {
                Some(SidebarStop {
                    target: SidebarTarget::Row(leaf.id),
                    row,
                    level: depth + 1,
                    expanded: None,
                })
            }
        })
        .collect()
}

impl SidebarFocus {
    pub fn cursor(&self) -> Option<&SidebarTarget> {
        self.cursor.as_ref()
    }

    pub fn place(&mut self, target: SidebarTarget) {
        self.cursor = Some(target);
    }

    pub fn press(&mut self, key: SidebarKey, stops: &[SidebarStop]) -> Option<SidebarStep> {
        let position = self
            .cursor
            .as_ref()
            .and_then(|cursor| stops.iter().position(|stop| &stop.target == cursor));
        let current = position.and_then(|index| stops.get(index));
        match key {
            SidebarKey::Move(movement) => {
                let target = cursor_target(movement, position, stops.len())?;
                self.arrive(stops.get(target)?)
            }
            SidebarKey::Open => {
                let current = current?;
                Some(match current.target {
                    SidebarTarget::Row(_) => SidebarStep::Open(current.target.clone()),
                    _ => SidebarStep::Toggle(current.target.clone()),
                })
            }
            SidebarKey::Expand => match current? {
                stop if stop.expanded == Some(false) => {
                    Some(SidebarStep::Toggle(stop.target.clone()))
                }
                stop if stop.expanded == Some(true) => {
                    let child = stops.get(position? + 1).filter(|next| next.level > stop.level)?;
                    self.arrive(child)
                }
                _ => None,
            },
            SidebarKey::Collapse => {
                let stop = current?;
                if stop.expanded == Some(true) {
                    return Some(SidebarStep::Toggle(stop.target.clone()));
                }
                let parent =
                    stops.get(..position?)?.iter().rev().find(|above| above.level < stop.level)?;
                self.arrive(parent)
            }
        }
    }

    fn arrive(&mut self, stop: &SidebarStop) -> Option<SidebarStep> {
        self.cursor = Some(stop.target.clone());
        Some(SidebarStep::Moved(stop.clone()))
    }
}
