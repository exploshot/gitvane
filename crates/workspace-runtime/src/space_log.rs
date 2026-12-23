use shared_types::QuotaClaim;
use store::SpaceHash;
use team_docs::SpaceId;

use crate::gitvane_account::RelayFuture;

pub struct Replacement {
    pub entry: Vec<u8>,
    pub seqs: Vec<u64>,
    pub relies_on: Vec<u64>,
}

pub trait SpaceLog: Send {
    fn checks_relied_entries(&self) -> bool;
    fn owns(&mut self, space: SpaceId) -> RelayFuture<'_, bool>;
    fn entries_after(
        &mut self,
        space: SpaceId,
        after: u64,
    ) -> RelayFuture<'_, Vec<(u64, SpaceHash)>>;
    fn get(&mut self, space: SpaceId, hash: SpaceHash) -> RelayFuture<'_, Vec<u8>>;
    fn put<'a>(
        &'a mut self,
        space: SpaceId,
        bytes: &'a [u8],
        claim: QuotaClaim,
    ) -> RelayFuture<'a, SpaceHash>;
    fn append(
        &mut self,
        space: SpaceId,
        hash: SpaceHash,
        claim: QuotaClaim,
    ) -> RelayFuture<'_, u64>;
    fn replace<'a>(
        &'a mut self,
        space: SpaceId,
        replacement: &'a Replacement,
        claim: QuotaClaim,
    ) -> RelayFuture<'a, u64>;
}
