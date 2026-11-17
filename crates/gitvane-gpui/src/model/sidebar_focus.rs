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
    pub section: usize,
    pub rows_above: usize,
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

pub fn sidebar_stops(
    sections: &[RefSection],
    states: &SectionStates,
    collapsed_folders: &HashSet<String>,
) -> Vec<SidebarStop> {
    let mut stops = Vec::new();
    for (section, entry) in sections.iter().enumerate() {
        let expanded = entry.expanded(states);
        stops.push(SidebarStop {
            target: SidebarTarget::Section(entry.kind),
            section,
            rows_above: 0,
            level: 0,
            expanded: Some(expanded),
        });
        if !expanded {
            continue;
        }
        let mut rows_above = 1;
        for group in &entry.groups {
            rows_above += usize::from(group.heading.is_some());
            for item in group_entries(entry.kind, group, collapsed_folders) {
                let (target, level, expanded) = match item {
                    RefEntry::Folder(folder) => {
                        (SidebarTarget::Folder(folder.key), folder.depth + 1, Some(folder.expanded))
                    }
                    RefEntry::Leaf { row, depth } => (SidebarTarget::Row(row.id), depth + 1, None),
                };
                stops.push(SidebarStop { target, section, rows_above, level, expanded });
                rows_above += 1;
            }
        }
    }
    stops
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
