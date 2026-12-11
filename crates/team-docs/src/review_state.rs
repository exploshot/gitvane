use std::collections::BTreeMap;

use shared_errors::{Result, TeamDocumentRejection};

use crate::document::{
    ContainerShape, Schema, TeamDocument, TeamDocumentKind, join, require_identifier, split,
};
use crate::rejected;

const VERDICTS: &str = "verdicts";
const VIEWED: &str = "viewed";
const APPROVE: &str = "approve";
const COMMENT: &str = "comment";
const REQUEST_CHANGES: &str = "request_changes";
const VERDICT_NAMES: [&str; 3] = [APPROVE, COMMENT, REQUEST_CHANGES];

pub struct ReviewState;

impl Schema for ReviewState {
    const KIND: TeamDocumentKind = TeamDocumentKind::ReviewState;
    const CONTAINERS: &'static [ContainerShape] = &[
        ContainerShape {
            name: VERDICTS,
            parts: 3,
            position_last: false,
            allowed_last: &VERDICT_NAMES,
        },
        ContainerShape { name: VIEWED, parts: 3, position_last: false, allowed_last: &[] },
    ];
}

pub type ReviewStateDocument = TeamDocument<ReviewState>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ReviewVerdict {
    Approve,
    Comment,
    RequestChanges,
}

impl serde::Serialize for ReviewVerdict {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl ReviewVerdict {
    const ALL: [Self; 3] = [Self::Approve, Self::Comment, Self::RequestChanges];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Approve => APPROVE,
            Self::Comment => COMMENT,
            Self::RequestChanges => REQUEST_CHANGES,
        }
    }

    pub fn parse(text: &str) -> Result<Self> {
        Self::ALL
            .into_iter()
            .find(|verdict| verdict.as_str() == text)
            .ok_or_else(|| rejected(TeamDocumentRejection::MalformedRecord))
    }
}

impl ReviewStateDocument {
    pub fn set_verdict(&self, reviewer: &str, head: &str, verdict: ReviewVerdict) -> Result<()> {
        require_identifier(reviewer)?;
        require_identifier(head)?;
        for other in ReviewVerdict::ALL {
            self.remove(VERDICTS, &join(&[reviewer, head, other.as_str()]))?;
        }
        self.put(VERDICTS, &join(&[reviewer, head, verdict.as_str()]))?;
        self.commit();
        Ok(())
    }

    pub fn verdict(&self, reviewer: &str, head: &str) -> Result<Option<ReviewVerdict>> {
        self.keys(VERDICTS)
            .iter()
            .map(|key| split::<3>(key))
            .collect::<Result<Vec<_>>>()?
            .into_iter()
            .filter(|[found_reviewer, found_head, _]| {
                *found_reviewer == reviewer && *found_head == head
            })
            .map(|[_, _, verdict]| ReviewVerdict::parse(verdict))
            .collect::<Result<Vec<_>>>()
            .map(|verdicts| verdicts.into_iter().max())
    }

    pub fn verdicts(&self, head: &str) -> Result<Vec<(String, ReviewVerdict)>> {
        let mut latest: BTreeMap<String, ReviewVerdict> = BTreeMap::new();
        for [reviewer, found_head, verdict] in
            self.keys(VERDICTS).iter().map(|key| split::<3>(key)).collect::<Result<Vec<_>>>()?
        {
            if found_head != head {
                continue;
            }
            let parsed = ReviewVerdict::parse(verdict)?;
            let entry = latest.entry(reviewer.to_owned()).or_insert(parsed);
            *entry = (*entry).max(parsed);
        }
        Ok(latest.into_iter().collect())
    }

    pub fn set_viewed(&self, reviewer: &str, head: &str, file: &str, viewed: bool) -> Result<()> {
        require_identifier(reviewer)?;
        require_identifier(head)?;
        require_identifier(file)?;
        let key = join(&[reviewer, head, file]);
        if viewed {
            self.put(VIEWED, &key)?;
        } else {
            self.remove(VIEWED, &key)?;
        }
        self.commit();
        Ok(())
    }

    pub fn viewed_files(&self, reviewer: &str, head: &str) -> Result<Vec<String>> {
        Ok(self
            .keys(VIEWED)
            .iter()
            .map(|key| split::<3>(key))
            .collect::<Result<Vec<_>>>()?
            .into_iter()
            .filter(|[found_reviewer, found_head, _]| {
                *found_reviewer == reviewer && *found_head == head
            })
            .map(|[_, _, file]| file.to_owned())
            .collect())
    }
}
