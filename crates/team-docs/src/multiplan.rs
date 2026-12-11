use shared_errors::Result;

use crate::document::{
    ContainerShape, Schema, TeamDocument, TeamDocumentKind, join, parse_position, position_text,
    require_identifier, require_text, split,
};

const TITLES: &str = "titles";
const MEMBERS: &str = "members";

pub struct Multiplan;

impl Schema for Multiplan {
    const KIND: TeamDocumentKind = TeamDocumentKind::Multiplan;
    const CONTAINERS: &'static [ContainerShape] = &[
        ContainerShape { name: TITLES, parts: 2, position_last: false, allowed_last: &[] },
        ContainerShape { name: MEMBERS, parts: 3, position_last: true, allowed_last: &[] },
    ];
}

pub type MultiplanDocument = TeamDocument<Multiplan>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultiplanMember {
    pub pull_request: String,
    pub rank: u64,
}

impl MultiplanDocument {
    pub fn set_title(&self, plan: &str, title: &str) -> Result<()> {
        require_identifier(plan)?;
        require_text(title)?;
        for key in self.keys(TITLES) {
            let [found_plan, _] = split::<2>(&key)?;
            if found_plan == plan {
                self.remove(TITLES, &key)?;
            }
        }
        self.put(TITLES, &join(&[plan, title]))?;
        self.commit();
        Ok(())
    }

    pub fn title(&self, plan: &str) -> Result<Option<String>> {
        let mut latest = None;
        for key in self.keys(TITLES) {
            let [found_plan, title] = split::<2>(&key)?;
            if found_plan == plan {
                latest = Some(title.to_owned());
            }
        }
        Ok(latest)
    }

    pub fn set_member(&self, plan: &str, pull_request: &str, rank: u64) -> Result<()> {
        require_identifier(plan)?;
        require_identifier(pull_request)?;
        self.drop_member_keys(plan, pull_request)?;
        self.put(MEMBERS, &join(&[plan, pull_request, &position_text(rank)]))?;
        self.commit();
        Ok(())
    }

    pub fn remove_member(&self, plan: &str, pull_request: &str) -> Result<()> {
        self.drop_member_keys(plan, pull_request)?;
        self.commit();
        Ok(())
    }

    pub fn members(&self, plan: &str) -> Result<Vec<MultiplanMember>> {
        let mut members: Vec<MultiplanMember> = Vec::new();
        for key in self.keys(MEMBERS) {
            let [found_plan, pull_request, rank] = split::<3>(&key)?;
            if found_plan != plan {
                continue;
            }
            let member = MultiplanMember {
                pull_request: pull_request.to_owned(),
                rank: parse_position(rank)?,
            };
            match members.iter_mut().find(|held| held.pull_request == member.pull_request) {
                Some(held) => *held = member,
                None => members.push(member),
            }
        }
        members.sort_by(|left, right| {
            left.rank.cmp(&right.rank).then_with(|| left.pull_request.cmp(&right.pull_request))
        });
        Ok(members)
    }

    fn drop_member_keys(&self, plan: &str, pull_request: &str) -> Result<()> {
        for key in self.keys(MEMBERS) {
            let [found_plan, found_pull_request, _] = split::<3>(&key)?;
            if found_plan == plan && found_pull_request == pull_request {
                self.remove(MEMBERS, &key)?;
            }
        }
        Ok(())
    }
}
