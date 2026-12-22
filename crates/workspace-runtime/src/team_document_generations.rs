use std::collections::{BTreeMap, BTreeSet, HashSet};

use git_engine::SkippedTeamDocumentRef;
use shared_errors::{Error, Result, TeamDocumentRejection};
use shared_types::SpaceRole;
use store::{
    DocumentHolding, GenerationStep, SqlStore, StoredGeneration, StoredSpaceDocument,
    StoredSpaceEntryKind, StoredSpaceEntryState,
};
use team_docs::{
    DeviceId, DocumentIdentity, REVIEW_ROTATION_BYTES, ReplicaDocument, ReviewCarry, SignedUpdate,
    SpaceId, TeamDocumentKind, VerifiedUpdate, carry_review, give_back_review, has_outgrown_review,
    rejected,
};

use crate::multiplan::now_ms;
use crate::space_link::{SHARED_KINDS, review_scopes};
use crate::space_replica::{OpenSpace, document_identity};
use crate::team_document_sync::NamedReplica;

const GENERATION_LOOKAHEAD: u32 = 8;

type Generations = BTreeMap<String, StoredGeneration>;

struct ReviewDocument {
    name: String,
    base: String,
    root: String,
    number: u32,
    space: Option<SpaceId>,
}

impl ReviewDocument {
    fn current(generations: &Generations, base: &str, root: &str, space: Option<SpaceId>) -> Self {
        let last = chain(generations, base).pop().and_then(|name| predecessor(generations, &name));
        Self {
            name: last.map_or(base, |(_, held)| held.next.as_str()).to_owned(),
            base: base.to_owned(),
            root: root.to_owned(),
            number: last.map_or(0, |(_, held)| held.number),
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
                }));
            }
        }
        Ok(None)
    }
}

struct ReviewDocuments {
    documents: Vec<ReviewDocument>,
    hidden: Option<Error>,
}

impl ReviewDocuments {
    fn named(self, name: &str) -> Result<Option<ReviewDocument>> {
        match (self.documents.into_iter().find(|document| document.name == name), self.hidden) {
            (None, Some(hidden)) => Err(hidden),
            (found, _) => Ok(found),
        }
    }
}

fn stored_bytes(store: &SqlStore, name: &str) -> Result<usize> {
    Ok(store::list_team_changes(store, name)?.iter().map(Vec::len).sum())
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

fn chain(generations: &Generations, name: &str) -> Vec<String> {
    let next = |name: &String| generations.get(name).map(|held| held.next.clone());
    std::iter::successors(Some(name.to_owned()), next).take(generations.len() + 1).collect()
}

fn predecessor<'a>(
    generations: &'a Generations,
    name: &str,
) -> Option<(&'a String, &'a StoredGeneration)> {
    generations.iter().find(|(_, held)| held.next == name)
}

pub(crate) fn current_generation(store: &SqlStore, name: &str) -> Result<String> {
    let mut names = chain(&store::team_document_generations(store)?, name);
    names.pop().ok_or_else(|| rejected(TeamDocumentRejection::UnknownDocument))
}

pub(crate) fn next_generation(store: &SqlStore, name: &str) -> Result<Option<String>> {
    Ok(store::team_document_generations(store)?.remove(name).map(|held| held.next))
}

fn is_deleted(store: &SqlStore, generations: &Generations, name: &str) -> Result<bool> {
    Ok(generations.get(name).is_some_and(|held| held.retired)
        && !store::has_team_changes(store, name)?)
}

pub(crate) fn is_retired(store: &SqlStore, name: &str) -> Result<bool> {
    Ok(store::team_document_generations(store)?.get(name).is_some_and(|held| held.retired))
}

pub(crate) fn accepts_edits(store: &SqlStore, base: &str, name: &str) -> Result<bool> {
    let generations = store::team_document_generations(store)?;
    let retired = generations.get(name).is_some_and(|held| held.retired);
    Ok(!retired && chain(&generations, base).iter().any(|held| held == name))
}

pub(crate) fn live_generations(store: &SqlStore, name: &str) -> Result<Vec<String>> {
    let generations = store::team_document_generations(store)?;
    let mut live = Vec::new();
    for name in chain(&generations, name) {
        if !is_deleted(store, &generations, &name)? {
            live.push(name);
        }
    }
    Ok(live)
}

pub(crate) fn linked_document(
    store: &SqlStore,
    repository: &str,
    name: &str,
    root: &str,
    scope: &str,
) -> Result<Option<StoredSpaceDocument>> {
    let Some(link) = store::get_space_link(store, repository)? else {
        return Ok(None);
    };
    let generations = store::team_document_generations(store)?;
    let (root, scope) = match predecessor(&generations, name) {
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
    store: &SqlStore,
    earlier: &str,
    step: &GenerationStep<'_>,
    mover: Option<DeviceId>,
    arrived: &[Vec<u8>],
) -> Result<()> {
    let kind = review_kind(earlier)?;
    store::advance_generation(store, earlier, step, |generation, earlier, later| {
        carry_review(kind, &ReviewCarry { generation, mover, earlier, later, arrived })
    })?;
    Ok(())
}

pub(crate) fn carry_late_edit(store: &SqlStore, repository: &str, name: &str) -> Result<()> {
    let step = GenerationStep {
        repository,
        opened: None,
        moved: BTreeSet::new(),
        expected: None,
        now_ms: now_ms()?,
    };
    advance(store, name, &step, None, &[])
}

fn review_documents(
    store: &SqlStore,
    path: &str,
    generations: &Generations,
) -> Result<ReviewDocuments> {
    let mut hidden = None;
    let mut roots = store::review_roots(store)?;
    if let Some(head) = git_engine::resolve_head_commit(path)? {
        match git_engine::first_parent_root(path, &head) {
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

pub(crate) fn later_generations(store: &SqlStore, path: &str, name: &str) -> Result<Vec<String>> {
    if !rotates(name) {
        return Ok(Vec::new());
    }
    let generations = store::team_document_generations(store)?;
    let current = current_generation(store, name)?;
    match review_documents(store, path, &generations)?.named(&current)? {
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
}

struct Unseen {
    follower: Option<(String, StoredGeneration)>,
    hidden: Option<Error>,
}

pub(crate) enum Offered {
    Known,
    Unseen,
    Refused,
    Retired,
}

impl Settlement<'_> {
    fn is_linked(&self) -> Result<bool> {
        Ok(store::get_space_link(self.store, self.trust_scope)?.is_some())
    }

    fn unseen_follower(&self, name: &str) -> Result<Unseen> {
        let generations = store::team_document_generations(self.store)?;
        if !rotates(name) || predecessor(&generations, name).is_some() {
            return Ok(Unseen { follower: None, hidden: None });
        }
        let ReviewDocuments { documents, hidden } =
            review_documents(self.store, self.path, &generations)?;
        for document in documents {
            if let Some(opened) = document.follower(now_ms()?, |next| Ok(next == name))? {
                return Ok(Unseen { follower: Some((document.name, opened)), hidden: None });
            }
        }
        Ok(Unseen { follower: None, hidden })
    }

    fn holds(&self, name: &str) -> Result<bool> {
        let holding = store::team_document_holding(self.store, name, self.trust_scope)?;
        Ok(holding == DocumentHolding::Held)
    }

    pub(crate) fn offered(&self, name: &str, arrived: bool) -> Result<Offered> {
        let generations = store::team_document_generations(self.store)?;
        if generations.get(name).is_some_and(|held| held.retired) {
            if !is_deleted(self.store, &generations, name)? {
                carry_late_edit(self.store, self.trust_scope, name)?;
            }
            return Ok(Offered::Retired);
        }
        match self.unseen_follower(name)? {
            Unseen { follower: Some(_), .. } if self.is_linked()? => Ok(Offered::Refused),
            Unseen { follower: Some(_), .. } => Ok(Offered::Unseen),
            Unseen { hidden: Some(hidden), .. } if arrived && !self.holds(name)? => Err(hidden),
            Unseen { .. } => Ok(Offered::Known),
        }
    }

    pub(crate) fn adopt(&self, update: &VerifiedUpdate) -> Result<()> {
        let refused = || rejected(TeamDocumentRejection::DocumentMismatch);
        let (earlier, opened) =
            self.unseen_follower(update.document())?.follower.ok_or_else(refused)?;
        if !self.holds(&earlier)? || !self.has_records(update)? {
            return Err(refused());
        }
        let step = self.step(Some(opened), BTreeSet::new(), None)?;
        advance(self.store, &earlier, &step, Some(self.own), &[update.payload().to_vec()])
    }

    fn has_records(&self, update: &VerifiedUpdate) -> Result<bool> {
        let replica = NamedReplica::empty(update.document())?;
        replica.apply(update, self.own)?;
        Ok(replica.document().record_count() > 0)
    }

    fn step<'b>(
        &'b self,
        opened: Option<StoredGeneration>,
        moved: BTreeSet<String>,
        expected: Option<&'b BTreeSet<String>>,
    ) -> Result<GenerationStep<'b>> {
        let repository = self.trust_scope;
        Ok(GenerationStep { repository, opened, moved, expected, now_ms: now_ms()? })
    }

    pub(crate) fn settle(
        &self,
        name: &str,
        document: &dyn ReplicaDocument,
        merged: &[VerifiedUpdate],
        skipped: &mut Vec<SkippedTeamDocumentRef>,
    ) -> Result<()> {
        if !rotates(name) || self.is_linked()? {
            return Ok(());
        }
        let (reason, cause) = match self.settle_review(name, document, merged, skipped) {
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
        &self,
        name: &str,
        document: &dyn ReplicaDocument,
        merged: &[VerifiedUpdate],
        skipped: &mut Vec<SkippedTeamDocumentRef>,
    ) -> Result<()> {
        let mover = Some(self.own);
        let others = self.trusted.iter().filter(|device| **device != self.own);
        let expected: BTreeSet<String> = others.map(DeviceId::to_hex).collect();
        let generations = store::team_document_generations(self.store)?;
        if let Some((earlier, _)) = predecessor(&generations, name) {
            let mut moved = BTreeSet::new();
            for update in merged {
                if self.has_records(update)? {
                    moved.insert(update.signer().to_hex());
                }
            }
            let step = self.step(None, moved, Some(&expected))?;
            advance(self.store, earlier, &step, mover, &[])?;
        }
        if generations.contains_key(name) {
            let step = self.step(None, BTreeSet::new(), Some(&expected))?;
            return advance(self.store, name, &step, mover, &[]);
        }
        let documents = review_documents(self.store, self.path, &generations)?;
        let Some(review) = documents.named(name)? else {
            return Ok(());
        };
        let mut arrived = Vec::new();
        let follower = review.follower(now_ms()?, |next| {
            arrived = self.published(next, skipped)?;
            Ok(!arrived.is_empty())
        })?;
        if follower.is_some() {
            let step = self.step(follower, BTreeSet::new(), None)?;
            return advance(self.store, name, &step, mover, &arrived);
        }
        if !self.trusted.contains(&self.own)
            || !has_outgrown_review(stored_bytes(self.store, name)?, document)
        {
            return Ok(());
        }
        let opened = review.follower(now_ms()?, |_| Ok(true))?;
        let step = self.step(opened, BTreeSet::new(), Some(&expected))?;
        advance(self.store, name, &step, mover, &[])
    }

    fn published(
        &self,
        name: &str,
        skipped: &mut Vec<SkippedTeamDocumentRef>,
    ) -> Result<Vec<Vec<u8>>> {
        let mut arrived = Vec::new();
        let reads = git_engine::read_team_document_updates(self.path, name)?;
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
struct SpaceEvidence {
    opened_by_admins: BTreeSet<String>,
    ever_by_admins: BTreeSet<String>,
    movers: BTreeMap<String, BTreeSet<String>>,
}

impl OpenSpace {
    fn review_evidence(&self) -> Result<SpaceEvidence> {
        let mut evidence = SpaceEvidence::default();
        for (_, row) in self.rows()? {
            let (StoredSpaceEntryState::Merged, Some(name)) = (&row.state, row.document) else {
                continue;
            };
            let author = DeviceId::from_bytes(row.author);
            if self.keys.was_admin(author) {
                evidence.ever_by_admins.insert(name.clone());
            }
            if self.keys.role_of(author).is_some_and(SpaceRole::is_admin) {
                evidence.opened_by_admins.insert(name.clone());
            }
            if row.kind == StoredSpaceEntryKind::Difference {
                evidence.movers.entry(name).or_default().insert(author.to_hex());
            }
        }
        Ok(evidence)
    }

    pub(crate) fn hand_over_reviews(&mut self, now_ms: i64) -> Result<Vec<String>> {
        let mut bases = BTreeSet::new();
        for document in store::list_space_documents(&self.store, self.space.as_bytes())? {
            let identity = document_identity(&document)?;
            if identity.kind().rotates_as_review() {
                let base = match identity.review_generation_of() {
                    Some((_, base)) => base.to_owned(),
                    None => document.name,
                };
                bases.insert((document.root, base));
            }
        }
        let evidence = self.review_evidence()?;
        let mut checked = std::mem::take(&mut self.checked_reviews);
        let mut held = Vec::new();
        for (repository, link) in store::list_space_links(&self.store)? {
            if link.space != *self.space.as_bytes() {
                continue;
            }
            for (root, base) in bases.iter().filter(|(root, _)| *root == link.root) {
                let handed_over = self.hand_over_review(
                    &repository,
                    (root, base),
                    &evidence,
                    &mut checked,
                    now_ms,
                );
                match handed_over {
                    Err(Error::TeamDocument { .. }) => held.push(base.clone()),
                    handed_over => handed_over?,
                }
            }
        }
        self.checked_reviews = checked;
        Ok(held)
    }

    fn hand_over_review(
        &self,
        repository: &str,
        (root, base): (&str, &str),
        evidence: &SpaceEvidence,
        checked: &mut BTreeMap<String, usize>,
        now_ms: i64,
    ) -> Result<()> {
        let holds = |name: &str| -> Result<bool> {
            let holding = store::team_document_holding(&self.store, name, repository)?;
            Ok(holding == DocumentHolding::Held)
        };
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
        let mut generations = store::team_document_generations(&self.store)?;
        for name in chain(&generations, base) {
            let Some(held) = generations.get(&name) else {
                continue;
            };
            if holds(&held.next)? {
                let moved = evidence.movers.get(&held.next).into_iter().flatten().cloned();
                let step = step(None, moved.collect(), kept(held)?.then_some(&expected));
                advance(&self.store, &name, &step, Some(own), &[])?;
            }
        }
        loop {
            let current = ReviewDocument::current(&generations, base, root, Some(self.space));
            let Some((earlier, held)) = predecessor(&generations, &current.name) else {
                break;
            };
            if kept(held)? || !holds(&held.next)? {
                break;
            }
            let kind = review_kind(earlier)?;
            store::withdraw_generation(&self.store, earlier, |earlier, withdrawn| {
                give_back_review(kind, earlier, withdrawn, store::fresh_team_document_peer()?)
            })?;
            generations = store::team_document_generations(&self.store)?;
        }
        while let Some((name, opened)) =
            self.follower_in_space(root, base, evidence, checked, now_ms, &holds)?
        {
            let step = step(Some(opened), BTreeSet::new(), None);
            advance(&self.store, &name, &step, Some(own), &[])?;
        }
        for name in live_generations(&self.store, base)?.iter().filter(|name| *name != base) {
            if !holds(name)? {
                continue;
            }
            if let Some(document) = linked_document(&self.store, repository, name, root, base)? {
                store::register_linked_document(&self.store, repository, &document)?;
            }
        }
        Ok(())
    }

    fn follower_in_space(
        &self,
        root: &str,
        base: &str,
        evidence: &SpaceEvidence,
        checked: &mut BTreeMap<String, usize>,
        now_ms: i64,
        holds: &dyn Fn(&str) -> Result<bool>,
    ) -> Result<Option<(String, StoredGeneration)>> {
        let generations = store::team_document_generations(&self.store)?;
        let current = ReviewDocument::current(&generations, base, root, Some(self.space));
        let mut opened = current.follower(now_ms, |next| {
            Ok(evidence.opened_by_admins.contains(next) && holds(next)?)
        })?;
        if opened.is_none()
            && self.is_admin()
            && holds(&current.name)?
            && self.has_outgrown(&current.name, checked)?
        {
            opened = current.follower(now_ms, |_| Ok(true))?;
        }
        Ok(opened.map(|opened| (current.name, opened)))
    }

    fn has_outgrown(&self, name: &str, checked: &mut BTreeMap<String, usize>) -> Result<bool> {
        let size = stored_bytes(&self.store, name)?;
        if size < REVIEW_ROTATION_BYTES || checked.get(name) == Some(&size) {
            return Ok(false);
        }
        let outgrown =
            has_outgrown_review(size, NamedReplica::stored(&self.store, name)?.document());
        if !outgrown {
            checked.insert(name.to_owned(), size);
        }
        Ok(outgrown)
    }

    pub(crate) fn superseded_reviews(&self) -> Result<BTreeSet<String>> {
        let generations = store::team_document_generations(&self.store)?;
        let mut superseded = BTreeSet::new();
        for document in store::list_space_documents(&self.store, self.space.as_bytes())? {
            let retired = generations.get(&document.name).is_some_and(|held| held.retired);
            let unseen = document_identity(&document)?.review_generation_of().is_some()
                && predecessor(&generations, &document.name).is_none();
            if retired || unseen {
                superseded.insert(document.name);
            }
        }
        Ok(superseded)
    }

    pub(crate) fn retired_reviews(&self) -> Result<Vec<(String, Vec<DocumentIdentity>)>> {
        let generations = store::team_document_generations(&self.store)?;
        let mut retired: BTreeMap<String, Vec<DocumentIdentity>> = BTreeMap::new();
        for document in store::list_space_documents(&self.store, self.space.as_bytes())? {
            if !generations.get(&document.name).is_some_and(|held| held.retired) {
                continue;
            }
            if let Some(current) = chain(&generations, &document.name).pop() {
                retired.entry(current).or_default().push(document_identity(&document)?);
            }
        }
        Ok(retired.into_iter().collect())
    }
}
