use redb::ReadableTable;
use shared_errors::Error;

use super::{
    keyspace::{RecordVersion, split_record},
    table::EngineTable,
};
use crate::error::store_err;

pub(super) enum ReadExtent {
    Record,
    Prefix(Vec<u8>),
    Through(Vec<u8>),
}

pub(super) struct RangeRead {
    pub(super) keyspace: &'static str,
    pub(super) start: Vec<u8>,
    pub(super) extent: ReadExtent,
    pub(super) records: usize,
}

impl RangeRead {
    fn covers(&self, physical_key: &[u8]) -> bool {
        match &self.extent {
            ReadExtent::Record => physical_key == self.start,
            ReadExtent::Prefix(prefix) => physical_key.starts_with(prefix),
            ReadExtent::Through(last) => physical_key <= last.as_slice(),
        }
    }

    fn unchanged_since(
        &self,
        table: &EngineTable<'_>,
        baseline: RecordVersion,
    ) -> Result<bool, Error> {
        let mut records = 0;
        for entry in
            table.range(self.start.as_slice()..).map_err(store_err("range", self.keyspace))?
        {
            let (key, stored) = entry.map_err(store_err("range", self.keyspace))?;
            if !self.covers(key.value()) {
                break;
            }
            if split_record(stored.value(), self.keyspace)?.0 > baseline {
                return Ok(false);
            }
            records += 1;
        }
        Ok(records == self.records)
    }
}

#[derive(Default)]
pub(super) struct ReadSet {
    pub(super) baseline: RecordVersion,
    pub(super) reads: Vec<RangeRead>,
}

impl ReadSet {
    pub(super) fn check(
        &self,
        table: &EngineTable<'_>,
        latest: RecordVersion,
    ) -> Result<Result<(), Error>, Error> {
        if latest == self.baseline {
            return Ok(Ok(()));
        }
        for read in &self.reads {
            if !read.unchanged_since(table, self.baseline)? {
                return Ok(Err(Error::StoreWriteConflict {
                    keyspace: read.keyspace,
                    expected: self.baseline.get(),
                    found: latest.get(),
                }));
            }
        }
        Ok(Ok(()))
    }
}
