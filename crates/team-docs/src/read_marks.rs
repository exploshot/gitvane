use shared_errors::Result;

use crate::document::{
    ContainerShape, Schema, TeamDocument, TeamDocumentKind, join, parse_position, position_text,
    require_identifier, split,
};

const MARKS: &str = "marks";

pub struct ReadMarks;

impl Schema for ReadMarks {
    const KIND: TeamDocumentKind = TeamDocumentKind::ReadMarks;
    const CONTAINERS: &'static [ContainerShape] =
        &[ContainerShape { name: MARKS, parts: 3, position_last: true, allowed_last: &[] }];
}

pub type ReadMarksDocument = TeamDocument<ReadMarks>;

impl ReadMarksDocument {
    pub fn mark_read(&self, reader: &str, pull_request: &str, position: u64) -> Result<()> {
        require_identifier(reader)?;
        require_identifier(pull_request)?;
        self.put(MARKS, &join(&[reader, pull_request, &position_text(position)]))?;
        self.commit();
        Ok(())
    }

    pub fn read_position(&self, reader: &str, pull_request: &str) -> Result<Option<u64>> {
        let mut furthest = None;
        for key in self.keys(MARKS) {
            let [found_reader, found_pull_request, position] = split::<3>(&key)?;
            if found_reader == reader && found_pull_request == pull_request {
                furthest = Some(parse_position(position)?);
            }
        }
        Ok(furthest)
    }
}
