use std::collections::{BTreeMap, BTreeSet, HashSet};

use engine_git::SkippedTeamDocumentRef;
use shared_errors::{Error, Result, TeamDocumentRejection};
use shared_types::SpaceRole;
use store::{
    DocumentHolding, GenerationStep, SqlStore, StoredGeneration, StoredSpaceDocument,
    StoredSpaceEntryKind, StoredSpaceEntryState,
};
use team_docs::{
    DeviceId, DocumentIdentity, REVIEW_ROTATION_BYTES, ReviewCarry, SignedUpdate, SpaceId,
    TeamDocumentKind, VerifiedUpdate, carry_review, give_back_review, has_outgrown_review,
    rejected,
};

use crate::multiplan::now_ms;
use crate::space_link::{SHARED_KINDS, review_scopes};
use crate::space_replica::{OpenSpace, document_identity};
use crate::team_document_sync::NamedReplica;

const GENERATION_LOOKAHEAD: u32 = 8;
const NEAR_ROTATION_BYTES: usize = REVIEW_ROTATION_BYTES / 2;

pub(crate) struct Generations(BTreeMap<String, StoredGeneration>);

impl Generations {
    pub(crate) fn load(store: &SqlStore) -> Result<Self> {
        store::team_document_generations(store).map(Self)
    }

    fn chain(&self, name: &str) -> Vec<String> {
        let next = |name: &String| self.0.get(name).map(|held| held.next.clone());
        std::iter::successors(Some(name.to_owned()), next).take(self.0.len() + 1).collect()
    }

    fn predecessor(&self, name: &str) -> Option<(&String, &StoredGeneration)> {
        self.0.iter().find(|(_, held)| held.next == name)
    }

    pub(crate) fn next(&self, name: &str) -> Option<&str> {
        self.0.get(name).map(|held| held.next.as_str())
    }

    pub(crate) fn current<'a>(&'a self, name: &'a str) -> &'a str {
        let chain = std::iter::successors(Some(name), |name| self.next(name));
        chain.take(self.0.len() + 1).fold(name, |_, last| last)
    }

    pub(crate) fn is_retired(&self, name: &str) -> bool {
        self.0.get(name).is_some_and(|held| held.retired)
    }

    pub(crate) fn is_closed(&self, identity: &DocumentIdentity) -> bool {
        let name = identity.name();
        self.is_retired(&name)
            || (identity.review_generation_of().is_some() && self.predecessor(&name).is_none())
    }

    pub(crate) fn accepts_edits(&self, base: &str, name: &str) -> bool {
        !self.is_retired(name) && self.chain(base).iter().any(|held| held == name)
    }

    pub(crate) fn live(&self, store: &SqlStore, name: &str) -> Result<Vec<String>> {
        let mut live = Vec::new();
        for name in self.chain(name) {
            if !self.is_retired(&name) || store::has_team_changes(store, &name)? {
                live.push(name);
            }
        }
        Ok(live)
    }

    pub(crate) fn linked_document(
        &self,
        store: &SqlStore,
        repository: &str,
        name: &str,
        (root, scope): (&str, &str),
    ) -> Result<Option<StoredSpaceDocument>> {
        let Some(link) = store::get_space_link(store, repository)? else {
            return Ok(None);
        };
        let (root, scope) = match self.predecessor(name) {
            Some((_, held)) => {
                if !generation_identity(held)?.belongs_to(SpaceId::from_bytes(link.space)) {
                    return Ok(None);
                }
                (held.root.as_str(), held.scope.as_str())
            }
            None => (root, scope),
        };
        let (name, root, scope) = (name.to_owned(), root.to_owned(), scope.to_owned());
        Ok(Some(StoredSpaceDocument { name, root, scope }))
    }

    fn advance(
        &mut self,
        store: &SqlStore,
        earlier: &str,
        step: &GenerationStep<'_>,
        mover: Option<DeviceId>,
        arrived: &[Vec<u8>],
    ) -> Result<()> {
        let kind = review_kind(earlier)?;
        let held =
            store::advance_generation(store, earlier, step, |generation, earlier, later| {
                carry_review(kind, &ReviewCarry { generation, mover, earlier, later, arrived })
            })?;
        self.0.extend(held.map(|held| (earlier.to_owned(), held)));
        Ok(())
    }

    pub(crate) fn carry_late_edit(
        &mut self,
        store: &SqlStore,
        repository: &str,
        name: &str,
    ) -> Result<()> {
        let step = GenerationStep {
            repository,
            opened: None,
            moved: BTreeSet::new(),
            expected: None,
            now_ms: now_ms()?,
        };
        self.advance(store, name, &step, None, &[])
    }

    pub(crate) fn forget_copy(&self, store: &SqlStore, name: &str) -> Result<()> {
        match self.predecessor(name) {
            Some((earlier, _)) => store::forget_generation_copy(store, earlier),
            None => Ok(()),
        }
    }
}

struct ReviewDocument {
    name: String,
    base: String,
    root: String,
    number: u32,
    space: Option<SpaceId>,
}

impl ReviewDocument {
    fn current(generations: &Generations, base: &str, root: &str, space: Option<SpaceId>) -> Self {
        let name = generations.current(base);
        Self {
            name: name.to_owned(),
            base: base.to_owned(),
            root: root.to_owned(),
            number: generations.predecessor(name).map_or(0, |(_, held)| held.number),
            space,
        }
    }

    fn upcoming(&self) -> Result<Vec<(u32, DocumentIdentity)>> {
        (1..=GENERATION_LOOKAHEAD)
            .filter_map(|step| self.number.checked_add(step))
            .map(|number| {
                let (root, base) = (&self.root, &self.base);
                let next = DocumentIdentity::review_generation(root, base, number, self.space)?;
                Ok((number, next))
            })
            .collect()
    }

    fn follower(
        &self,
        now_ms: i64,
        mut accepts: impl FnMut(&str) -> Result<bool>,
    ) -> Result<Option<StoredGeneration>> {
        for (number, next) in self.upcoming()? {
            let name = next.name();
            if accepts(&name)? {
                return Ok(Some(StoredGeneration {
                    base: self.base.clone(),
                    root: self.root.clone(),
                    scope: next.scope().to_owned(),
                    next: name,
                    number,
                    rotated_at_ms: now_ms,
                    moved: BTreeSet::new(),
                    retired: false,
                    copied: None,
                }));
            }
        }
        Ok(None)
    }
}

fn stored_bytes(store: &SqlStore, name: &str) -> Result<usize> {
    Ok(store::list_team_changes(store, name)?.iter().map(Vec::len).sum())
}

fn has_outgrown(store: &SqlStore, name: &str, size: usize) -> Result<bool> {
    Ok(size >= REVIEW_ROTATION_BYTES
        && has_outgrown_review(size, NamedReplica::stored(store, name)?.document()))
}

fn generation_identity(held: &StoredGeneration) -> Result<DocumentIdentity> {
    DocumentIdentity::new(&held.root, review_kind(&held.base)?, &held.scope)
}

fn review_kind(name: &str) -> Result<TeamDocumentKind> {
    TeamDocumentKind::for_document(name)
        .filter(|kind| kind.rotates_as_review())
        .ok_or_else(|| rejected(TeamDocumentRejection::DocumentMismatch))
}

fn rotates(name: &str) -> bool {
    TeamDocumentKind::for_document(name).is_some_and(TeamDocumentKind::rotates_as_review)
}

struct ReviewDocuments {
    documents: Vec<ReviewDocument>,
    hidden: Option<Error>,
}

fn review_documents(
    store: &SqlStore,
    path: &str,
    generations: &Generations,
) -> Result<ReviewDocuments> {
    let mut hidden = None;
    let mut roots = store::review_roots(store)?;
    let head = crate::jujutsu::with_own_head(std::path::Path::new(path), || {
        engine_git::resolve_head_commit(path)
    })?;
    if let Some(head) = head {
        match engine_git::first_parent_root(path, &head) {
            Ok(root) => {
                roots.insert(root);
            }
            Err(shallow @ Error::Validation { .. }) => hidden = Some(shallow),
            Err(error) => return Err(error),
        }
    }
    let scopes = match review_scopes(store, path) {
        Err(refused @ Error::LocalReviewRefused { .. }) => {
            return Ok(ReviewDocuments { documents: Vec::new(), hidden: Some(refused) });
        }
        scopes => scopes?,
    };
    let mut documents = Vec::new();
    for root in &roots {
        for scope in &scopes {
            for kind in SHARED_KINDS {
                let base = DocumentIdentity::new(root, kind, scope)?.name();
                documents.push(ReviewDocument::current(generations, &base, root, None));
            }
        }
    }
    Ok(ReviewDocuments { documents, hidden })
}

fn review_document(
    store: &SqlStore,
    path: &str,
    generations: &Generations,
    name: &str,
) -> Result<Option<ReviewDocument>> {
    if let Some((_, held)) = generations.predecessor(name) {
        return Ok(Some(ReviewDocument::current(generations, &held.base, &held.root, None)));
    }
    let ReviewDocuments { documents, hidden } = review_documents(store, path, generations)?;
    match (documents.into_iter().find(|document| document.name == name), hidden) {
        (None, Some(hidden)) => Err(hidden),
        (found, _) => Ok(found),
    }
}

pub(crate) fn later_generations(store: &SqlStore, path: &str, name: &str) -> Result<Vec<String>> {
    if !rotates(name) {
        return Ok(Vec::new());
    }
    let generations = Generations::load(store)?;
    match review_document(store, path, &generations, generations.current(name))? {
        Some(document) => {
            Ok(document.upcoming()?.into_iter().map(|(_, next)| next.name()).collect())
        }
        None => Ok(Vec::new()),
    }
}

pub(crate) struct Settlement<'a> {
    pub(crate) store: &'a SqlStore,
    pub(crate) path: &'a str,
    pub(crate) trust_scope: &'a str,
    pub(crate) own: DeviceId,
    pub(crate) trusted: &'a HashSet<DeviceId>,
    pub(crate) generations: Generations,
}

pub(crate) struct Unseen {
    earlier: String,
    opened: StoredGeneration,
}

pub(crate) enum Offered {
    Known,
    Unseen(Unseen),
    Refused,
    Retired,
}

impl<'a> Settlement<'a> {
    fn is_linked(&self) -> Result<bool> {
        Ok(store::get_space_link(self.store, self.trust_scope)?.is_some())
    }

    fn holds(&self, name: &str) -> Result<bool> {
        let holding = store::team_document_holding(self.store, name, self.trust_scope)?;
        Ok(holding == DocumentHolding::Held)
    }

    pub(crate) fn offered(&mut self, name: &str, arrived: bool) -> Result<Offered> {
        if self.generations.is_retired(name) {
            self.generations.carry_late_edit(self.store, self.trust_scope, name)?;
            return Ok(Offered::Retired);
        }
        if !rotates(name) || self.generations.predecessor(name).is_some() || self.holds(name)? {
            return Ok(Offered::Known);
        }
        let ReviewDocuments { documents, hidden } =
            review_documents(self.store, self.path, &self.generations)?;
        for document in documents {
            if let Some(opened) = document.follower(now_ms()?, |next| Ok(next == name))? {
                return Ok(if self.is_linked()? {
                    Offered::Refused
                } else {
                    Offered::Unseen(Unseen { earlier: document.name, opened })
                });
            }
        }
        match hidden {
            Some(hidden) if arrived => Err(hidden),
            _ => Ok(Offered::Known),
        }
    }

    pub(crate) fn adopt(&mut self, update: &VerifiedUpdate, unseen: Unseen) -> Result<()> {
        if !self.holds(&unseen.earlier)? || !self.has_records(update)? {
            return Err(rejected(TeamDocumentRejection::DocumentMismatch));
        }
        let step = self.step(Some(unseen.opened), BTreeSet::new(), None)?;
        let arrived = [update.payload().to_vec()];
        self.generations.advance(self.store, &unseen.earlier, &step, None, &arrived)
    }

    fn has_records(&self, update: &VerifiedUpdate) -> Result<bool> {
        let replica = NamedReplica::empty(update.document())?;
        replica.apply(update, self.own)?;
        Ok(replica.document().record_count() > 0)
    }

    fn step<'b>(
        &self,
        opened: Option<StoredGeneration>,
        moved: BTreeSet<String>,
        expected: Option<&'b BTreeSet<String>>,
    ) -> Result<GenerationStep<'b>>
    where
        'a: 'b,
    {
        let repository = self.trust_scope;
        Ok(GenerationStep { repository, opened, moved, expected, now_ms: now_ms()? })
    }

    pub(crate) fn settle(
        &mut self,
        name: &str,
        merged: &[VerifiedUpdate],
        skipped: &mut Vec<SkippedTeamDocumentRef>,
    ) -> Result<()> {
        if !rotates(name) || self.is_linked()? {
            return Ok(());
        }
        let (reason, cause) = match self.settle_review(name, merged, skipped) {
            Err(Error::TeamDocument { reason }) => (reason, None),
            Err(hidden @ (Error::Validation { .. } | Error::LocalReviewRefused { .. })) => {
                (TeamDocumentRejection::UnknownDocument, Some(hidden.to_string()))
            }
            settled => return settled,
        };
        let ref_name = name.to_owned();
        skipped.push(SkippedTeamDocumentRef { ref_name, peer: None, reason, cause });
        Ok(())
    }

    fn settle_review(
        &mut self,
        name: &str,
        merged: &[VerifiedUpdate],
        skipped: &mut Vec<SkippedTeamDocumentRef>,
    ) -> Result<()> {
        let others = self.trusted.iter().filter(|device| **device != self.own);
        let expected: BTreeSet<String> = others.map(DeviceId::to_hex).collect();
        if let Some((earlier, held)) = self.generations.predecessor(name) {
            let earlier = earlier.clone();
            let mut moved = BTreeSet::new();
            for update in merged {
                let signer = update.signer().to_hex();
                if !held.moved.contains(&signer) && self.has_records(update)? {
                    moved.insert(signer);
                }
            }
            let step = self.step(None, moved, Some(&expected))?;
            self.generations.advance(self.store, &earlier, &step, None, &[])?;
        }
        if self.generations.next(name).is_some() {
            let step = self.step(None, BTreeSet::new(), Some(&expected))?;
            return self.generations.advance(self.store, name, &step, None, &[]);
        }
        let size = stored_bytes(self.store, name)?;
        if size < NEAR_ROTATION_BYTES {
            return Ok(());
        }
        let Some(review) = review_document(self.store, self.path, &self.generations, name)? else {
            return Ok(());
        };
        let mut arrived = Vec::new();
        let mut opened = review.follower(now_ms()?, |next| {
            arrived = self.published(next, skipped)?;
            Ok(!arrived.is_empty())
        })?;
        let mut counted = None;
        if opened.is_none()
            && self.trusted.contains(&self.own)
            && has_outgrown(self.store, name, size)?
        {
            opened = review.follower(now_ms()?, |_| Ok(true))?;
            counted = Some(&expected);
        }
        if opened.is_none() {
            return Ok(());
        }
        let step = self.step(opened, BTreeSet::new(), counted)?;
        self.generations.advance(self.store, name, &step, None, &arrived)
    }

    fn published(
        &self,
        name: &str,
        skipped: &mut Vec<SkippedTeamDocumentRef>,
    ) -> Result<Vec<Vec<u8>>> {
        let mut arrived = Vec::new();
        let reads = engine_git::read_team_document_updates(self.path, name)?;
        skipped.extend(reads.skipped);
        for read in reads.updates {
            let opened = SignedUpdate::open(&read.bytes, name, self.trust_scope, self.trusted)
                .and_then(|update| Ok(self.has_records(&update)?.then_some(update)));
            match opened {
                Ok(update) => arrived.extend(update.map(|update| update.payload().to_vec())),
                Err(Error::TeamDocument { reason }) => skipped.push(SkippedTeamDocumentRef {
                    ref_name: read.ref_name,
                    peer: Some(read.peer),
                    reason,
                    cause: None,
                }),
                Err(error) => return Err(error),
            }
        }
        Ok(arrived)
    }
}

#[derive(Default)]
pub(crate) struct HandedOver {
    pub(crate) held: Vec<String>,
    pub(crate) opened: bool,
}

#[derive(Default)]
struct SpaceEvidence {
    opened_by_admins: BTreeSet<String>,
    ever_by_admins: BTreeSet<String>,
    movers: BTreeMap<String, BTreeSet<String>>,
}

impl OpenSpace {
    fn review_evidence(&self) -> Result<SpaceEvidence> {
        let mut evidence = SpaceEvidence::default();
        for (_, row) in self.rows()? {
            let (StoredSpaceEntryState::Merged | StoredSpaceEntryState::NotLinked, Some(name)) =
                (&row.state, row.document)
            else {
                continue;
            };
            let author = DeviceId::from_bytes(row.author);
            if self.keys.was_admin(author) {
                evidence.ever_by_admins.insert(name.clone());
            }
            if self.keys.role_of(author).is_some_and(SpaceRole::is_admin) {
                evidence.opened_by_admins.insert(name.clone());
            }
            if row.kind == StoredSpaceEntryKind::Difference
                && row.state == StoredSpaceEntryState::Merged
            {
                evidence.movers.entry(name).or_default().insert(author.to_hex());
            }
        }
        Ok(evidence)
    }

    pub(crate) fn hand_over_reviews(&self, now_ms: i64) -> Result<HandedOver> {
        let mut bases = BTreeSet::new();
        for document in store::list_space_documents(&self.store, self.space.as_bytes())? {
            let Some(identity) = document_identity(&document)? else { continue };
            if identity.kind().rotates_as_review() {
                let base = match identity.review_generation_of() {
                    Some((_, base)) => base.to_owned(),
                    None => document.name,
                };
                bases.insert((document.root, base));
            }
        }
        let evidence = self.review_evidence()?;
        let mut generations = Generations::load(&self.store)?;
        let mut outcome = HandedOver::default();
        for (repository, link) in store::list_space_links(&self.store)? {
            if link.space != *self.space.as_bytes() {
                continue;
            }
            for (root, base) in bases.iter().filter(|(root, _)| *root == link.root) {
                let review = (root.as_str(), base.as_str());
                match self.hand_over_review(
                    &repository,
                    review,
                    &evidence,
                    &mut generations,
                    now_ms,
                ) {
                    Err(Error::TeamDocument { .. }) => outcome.held.push(base.clone()),
                    opened => outcome.opened |= opened?,
                }
            }
        }
        Ok(outcome)
    }

    fn hand_over_review(
        &self,
        repository: &str,
        (root, base): (&str, &str),
        evidence: &SpaceEvidence,
        generations: &mut Generations,
        now_ms: i64,
    ) -> Result<bool> {
        let store: &SqlStore = &self.store;
        let holding = |name: &str| store::team_document_holding(store, name, repository);
        let holds = |name: &str| Ok::<_, Error>(holding(name)? == DocumentHolding::Held);
        let is_free = |name: &str| Ok::<_, Error>(holding(name)? != DocumentHolding::Elsewhere);
        let step = |opened, moved, expected| GenerationStep {
            repository,
            opened,
            moved,
            expected,
            now_ms,
        };
        let kept = |held: &StoredGeneration| -> Result<bool> {
            let admitted = self.is_admin() || evidence.ever_by_admins.contains(&held.next);
            Ok(admitted && generation_identity(held)?.belongs_to(self.space))
        };
        let own = self.identity.device_id();
        let mut expected: BTreeSet<String> = self.members().into_keys().collect();
        expected.remove(&own.to_hex());
        for name in generations.chain(base) {
            let Some(held) = generations.0.get(&name) else {
                continue;
            };
            if holds(&held.next)? {
                let moved = evidence.movers.get(&held.next).into_iter().flatten().cloned();
                let step = step(None, moved.collect(), kept(held)?.then_some(&expected));
                generations.advance(store, &name, &step, Some(own), &[])?;
            }
        }
        while let Some((earlier, held)) = generations.predecessor(generations.current(base)) {
            if kept(held)? || !holds(&held.next)? {
                break;
            }
            let earlier = earlier.clone();
            let kind = review_kind(&earlier)?;
            store::withdraw_generation(store, &earlier, |earlier, withdrawn| {
                give_back_review(kind, earlier, withdrawn, store::fresh_team_document_peer()?)
            })?;
            generations.0.remove(&earlier);
        }
        let mut handed_over = false;
        loop {
            let current = ReviewDocument::current(generations, base, root, Some(self.space));
            let mut opened = current.follower(now_ms, |next| {
                let admitted = evidence.opened_by_admins.contains(next)
                    || (self.is_admin() && evidence.ever_by_admins.contains(next));
                Ok(admitted && is_free(&current.name)? && is_free(next)?)
            })?;
            if opened.is_none()
                && self.is_admin()
                && holds(&current.name)?
                && has_outgrown(store, &current.name, stored_bytes(store, &current.name)?)?
            {
                opened = current.follower(now_ms, |_| Ok(true))?;
            }
            if opened.is_none() {
                break;
            }
            let step = step(opened, BTreeSet::new(), None);
            generations.advance(store, &current.name, &step, Some(own), &[])?;
            handed_over = true;
        }
        for name in generations.live(store, base)?.iter().filter(|name| *name != base) {
            if !holds(name)? {
                continue;
            }
            let linked = generations.linked_document(store, repository, name, (root, base))?;
            if let Some(document) = linked {
                store::register_linked_document(store, repository, &document)?;
            }
        }
        Ok(handed_over)
    }

    pub(crate) fn retired_reviews(&self) -> Result<Vec<(String, Vec<DocumentIdentity>)>> {
        let generations = Generations::load(&self.store)?;
        let mut retired: BTreeMap<String, Vec<DocumentIdentity>> = BTreeMap::new();
        for document in store::list_space_documents(&self.store, self.space.as_bytes())? {
            if generations.is_retired(&document.name) {
                let current = generations.current(&document.name).to_owned();
                retired.entry(current).or_default().extend(document_identity(&document)?);
            }
        }
        Ok(retired.into_iter().collect())
    }
}
