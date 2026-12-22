use std::collections::{BTreeMap, BTreeSet, HashSet};

use git_engine::SkippedTeamDocumentRef;
use shared_errors::{Error, Result, TeamDocumentRejection};
use store::{
    DocumentHolding, GenerationStep, SqlStore, StoredGeneration, StoredSpaceDocument,
    StoredSpaceEntryKind, StoredSpaceEntryState,
};
use team_docs::{
    DeviceId, DocumentIdentity, REVIEW_HISTORY_SHARE, REVIEW_ROTATION_BYTES, ReviewCarry,
    SignedUpdate, TeamDocumentKind, VerifiedUpdate, carry_review, rejected,
};

use crate::multiplan::now_ms;
use crate::space_link::{SHARED_KINDS, review_scopes};
use crate::space_programmes::RetiredGeneration;
use crate::space_replica::{OpenSpace, document_identity};
use crate::team_document_sync::NamedReplica;

const GENERATION_LOOKAHEAD: u32 = 8;

type Generations = BTreeMap<String, StoredGeneration>;

struct ReviewDocument {
    name: String,
    base: String,
    root: String,
    number: u32,
}

impl ReviewDocument {
    fn current(generations: &Generations, base: &str, root: &str) -> Self {
        let last = chain(generations, base).pop().and_then(|name| predecessor(generations, &name));
        Self {
            name: last.map_or(base, |(_, held)| held.next.as_str()).to_owned(),
            base: base.to_owned(),
            root: root.to_owned(),
            number: last.map_or(0, |(_, held)| held.number),
        }
    }

    fn followers(&self, now_ms: i64) -> Result<Vec<StoredGeneration>> {
        (1..=GENERATION_LOOKAHEAD)
            .filter_map(|step| self.number.checked_add(step))
            .map(|number| {
                let next = DocumentIdentity::review_generation(&self.root, &self.base, number)?;
                Ok(StoredGeneration {
                    base: self.base.clone(),
                    root: self.root.clone(),
                    next: next.name(),
                    number,
                    rotated_at_ms: now_ms,
                    moved: BTreeSet::new(),
                    retired: false,
                })
            })
            .collect()
    }

    fn due_follower(&self, store: &SqlStore, now_ms: i64) -> Result<Option<StoredGeneration>> {
        let stored = store::list_team_changes(store, &self.name)?;
        let size: usize = stored.iter().map(Vec::len).sum();
        if size < REVIEW_ROTATION_BYTES {
            return Ok(None);
        }
        let carry = ReviewCarry { earlier: &stored, later: &[], arrived: &[] };
        let copied =
            carry_review(review_kind(&self.name)?, &carry, store::fresh_team_document_peer()?)?;
        if copied.is_none_or(|copied| copied.len() >= size / REVIEW_HISTORY_SHARE) {
            return Ok(None);
        }
        Ok(self.followers(now_ms)?.into_iter().next())
    }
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
        && store::list_team_changes(store, name)?.is_empty())
}

pub(crate) fn is_retired(store: &SqlStore, name: &str) -> Result<bool> {
    Ok(store::team_document_generations(store)?.get(name).is_some_and(|held| held.retired))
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
    name: &str,
    root: &str,
    scope: &str,
) -> Result<StoredSpaceDocument> {
    let generations = store::team_document_generations(store)?;
    let (root, scope) = match predecessor(&generations, name) {
        Some((_, held)) => {
            let next = DocumentIdentity::review_generation(&held.root, &held.base, held.number)?;
            (held.root.clone(), next.scope().to_owned())
        }
        None => (root.to_owned(), scope.to_owned()),
    };
    Ok(StoredSpaceDocument { name: name.to_owned(), root, scope })
}

fn advance(
    store: &SqlStore,
    earlier: &str,
    step: &GenerationStep<'_>,
    arrived: &[Vec<u8>],
) -> Result<()> {
    let kind = review_kind(earlier)?;
    store::advance_generation(store, earlier, step, |earlier, later| {
        let carry = ReviewCarry { earlier, later, arrived };
        carry_review(kind, &carry, store::fresh_team_document_peer()?)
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
    advance(store, name, &step, &[])
}

fn review_documents(
    store: &SqlStore,
    path: &str,
    generations: &Generations,
) -> Result<Vec<ReviewDocument>> {
    let mut roots = store::review_roots(store)?;
    if let Some(head) = git_engine::resolve_head_commit(path)? {
        match git_engine::first_parent_root(path, &head) {
            Ok(root) => {
                roots.insert(root);
            }
            Err(Error::Validation { .. }) => {}
            Err(error) => return Err(error),
        }
    }
    let scopes = match review_scopes(store, path) {
        Err(Error::LocalReviewRefused { .. }) => return Ok(Vec::new()),
        scopes => scopes?,
    };
    let mut documents = Vec::new();
    for root in &roots {
        for scope in &scopes {
            for kind in SHARED_KINDS {
                let base = DocumentIdentity::new(root, kind, scope)?.name();
                documents.push(ReviewDocument::current(generations, &base, root));
            }
        }
    }
    Ok(documents)
}

pub struct LaterGenerations {
    pub names: Vec<String>,
    pub likely: bool,
}

pub(crate) fn later_generations(
    store: &SqlStore,
    path: &str,
    name: &str,
) -> Result<LaterGenerations> {
    let mut later = LaterGenerations { names: Vec::new(), likely: false };
    if !rotates(name) {
        return Ok(later);
    }
    let generations = store::team_document_generations(store)?;
    let current = current_generation(store, name)?;
    let documents = review_documents(store, path, &generations)?;
    if let Some(document) = documents.into_iter().find(|document| document.name == current) {
        let followers = document.followers(now_ms()?)?;
        later.names = followers.into_iter().map(|follower| follower.next).collect();
        let stored = store::list_team_changes(store, &current)?;
        let size: usize = stored.iter().map(Vec::len).sum();
        later.likely = size >= REVIEW_ROTATION_BYTES / REVIEW_HISTORY_SHARE;
    }
    Ok(later)
}

pub(crate) struct Settlement<'a> {
    pub(crate) store: &'a SqlStore,
    pub(crate) path: &'a str,
    pub(crate) trust_scope: &'a str,
    pub(crate) own: DeviceId,
    pub(crate) trusted: &'a HashSet<DeviceId>,
}

pub(crate) enum Offered {
    Known,
    Unseen,
    Refused,
}

impl Settlement<'_> {
    fn is_linked(&self) -> Result<bool> {
        Ok(store::get_space_link(self.store, self.trust_scope)?.is_some())
    }

    fn unseen_follower(&self, name: &str) -> Result<Option<(String, StoredGeneration)>> {
        let generations = store::team_document_generations(self.store)?;
        if !rotates(name) || predecessor(&generations, name).is_some() {
            return Ok(None);
        }
        for document in review_documents(self.store, self.path, &generations)? {
            let opened =
                document.followers(now_ms()?)?.into_iter().find(|opened| opened.next == name);
            if let Some(opened) = opened {
                return Ok(Some((document.name, opened)));
            }
        }
        Ok(None)
    }

    pub(crate) fn offered(&self, name: &str) -> Result<Offered> {
        let generations = store::team_document_generations(self.store)?;
        if generations.get(name).is_some_and(|held| held.retired) {
            if !is_deleted(self.store, &generations, name)? {
                carry_late_edit(self.store, self.trust_scope, name)?;
            }
            return Ok(Offered::Refused);
        }
        match self.unseen_follower(name)? {
            Some(_) if self.is_linked()? => Ok(Offered::Refused),
            Some(_) => Ok(Offered::Unseen),
            None => Ok(Offered::Known),
        }
    }

    pub(crate) fn adopt(&self, update: &VerifiedUpdate) -> Result<()> {
        let refused = || rejected(TeamDocumentRejection::DocumentMismatch);
        let (earlier, opened) = self.unseen_follower(update.document())?.ok_or_else(refused)?;
        let holding = store::team_document_holding(self.store, &earlier, self.trust_scope)?;
        if holding != DocumentHolding::Held || !self.has_records(update)? {
            return Err(refused());
        }
        let step = self.step(Some(opened), BTreeSet::new(), None)?;
        advance(self.store, &earlier, &step, &[update.payload().to_vec()])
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
        merged: &[VerifiedUpdate],
        skipped: &mut Vec<SkippedTeamDocumentRef>,
    ) -> Result<()> {
        if !rotates(name) || self.is_linked()? {
            return Ok(());
        }
        match self.settle_review(name, merged) {
            Err(Error::TeamDocument { reason }) => {
                let ref_name = name.to_owned();
                skipped.push(SkippedTeamDocumentRef { ref_name, peer: None, reason, cause: None });
                Ok(())
            }
            settled => settled,
        }
    }

    fn settle_review(&self, name: &str, merged: &[VerifiedUpdate]) -> Result<()> {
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
            advance(self.store, earlier, &self.step(None, moved, Some(&expected))?, &[])?;
        }
        if generations.contains_key(name) {
            let step = self.step(None, BTreeSet::new(), Some(&expected))?;
            return advance(self.store, name, &step, &[]);
        }
        let documents = review_documents(self.store, self.path, &generations)?;
        let Some(document) = documents.into_iter().find(|document| document.name == name) else {
            return Ok(());
        };
        for opened in document.followers(now_ms()?)? {
            let arrived = self.published(&opened.next)?;
            if !arrived.is_empty() {
                let step = self.step(Some(opened), BTreeSet::new(), None)?;
                return advance(self.store, name, &step, &arrived);
            }
        }
        match document.due_follower(self.store, now_ms()?)? {
            Some(opened) if self.trusted.contains(&self.own) => {
                let step = self.step(Some(opened), BTreeSet::new(), Some(&expected))?;
                advance(self.store, name, &step, &[])
            }
            _ => Ok(()),
        }
    }

    fn published(&self, name: &str) -> Result<Vec<Vec<u8>>> {
        let mut arrived = Vec::new();
        for read in git_engine::read_team_document_updates(self.path, name)?.updates {
            let opened = SignedUpdate::open(&read.bytes, name, self.trust_scope, self.trusted)
                .and_then(|update| Ok(self.has_records(&update)?.then_some(update)));
            match opened {
                Ok(update) => arrived.extend(update.map(|update| update.payload().to_vec())),
                Err(Error::TeamDocument { .. }) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(arrived)
    }
}

#[derive(Default)]
struct SpaceEvidence {
    from_admins: BTreeSet<String>,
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
                evidence.from_admins.insert(name.clone());
            }
            if row.kind == StoredSpaceEntryKind::Difference {
                evidence.movers.entry(name).or_default().insert(author.to_hex());
            }
        }
        Ok(evidence)
    }

    pub(crate) fn hand_over_reviews(&self, now_ms: i64) -> Result<Vec<String>> {
        let mut bases = BTreeSet::new();
        for document in store::list_space_documents(&self.store, self.space.as_bytes())? {
            let identity = document_identity(&document)?;
            if identity.kind().rotates_as_review() {
                let base = match identity.review_generation_of() {
                    Some((base, _)) => base.to_owned(),
                    None => document.name,
                };
                bases.insert((document.root, base));
            }
        }
        let evidence = self.review_evidence()?;
        let mut held = Vec::new();
        for (repository, link) in store::list_space_links(&self.store)? {
            if link.space != *self.space.as_bytes() {
                continue;
            }
            for (root, base) in bases.iter().filter(|(root, _)| *root == link.root) {
                match self.hand_over_review(&repository, root, base, &evidence, now_ms) {
                    Err(Error::TeamDocument { .. }) => held.push(base.clone()),
                    handed_over => handed_over?,
                }
            }
        }
        Ok(held)
    }

    fn hand_over_review(
        &self,
        repository: &str,
        root: &str,
        base: &str,
        evidence: &SpaceEvidence,
        now_ms: i64,
    ) -> Result<()> {
        let holds = |name: &str| -> Result<bool> {
            let holding = store::team_document_holding(&self.store, name, repository)?;
            Ok(holding == DocumentHolding::Held)
        };
        let mut generations = store::team_document_generations(&self.store)?;
        while !self.is_admin() {
            let current = ReviewDocument::current(&generations, base, root);
            let Some((earlier, held)) = predecessor(&generations, &current.name) else {
                break;
            };
            if !holds(&held.next)? || evidence.from_admins.contains(&held.next) {
                break;
            }
            let kind = review_kind(earlier)?;
            store::withdraw_generation(&self.store, earlier, |earlier, later| {
                let carry = ReviewCarry { earlier, later, arrived: &[] };
                carry_review(kind, &carry, store::fresh_team_document_peer()?)
            })?;
            generations = store::team_document_generations(&self.store)?;
        }
        let own = self.identity.device_id().to_hex();
        let expected: BTreeSet<String> =
            self.members().into_keys().filter(|device| *device != own).collect();
        for name in chain(&generations, base) {
            let Some(held) = generations.get(&name) else {
                continue;
            };
            if holds(&held.next)? {
                let moved = evidence.movers.get(&held.next).into_iter().flatten().cloned();
                let step = GenerationStep {
                    repository,
                    opened: None,
                    moved: moved.collect(),
                    expected: Some(&expected),
                    now_ms,
                };
                advance(&self.store, &name, &step, &[])?;
            }
        }
        while let Some((name, opened)) =
            self.follower_in_space(root, base, evidence, now_ms, &holds)?
        {
            let step = GenerationStep {
                repository,
                opened: Some(opened),
                moved: BTreeSet::new(),
                expected: None,
                now_ms,
            };
            advance(&self.store, &name, &step, &[])?;
        }
        for name in live_generations(&self.store, base)?.iter().filter(|name| *name != base) {
            if holds(name)? {
                let document = linked_document(&self.store, name, root, base)?;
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
        now_ms: i64,
        holds: &dyn Fn(&str) -> Result<bool>,
    ) -> Result<Option<(String, StoredGeneration)>> {
        let generations = store::team_document_generations(&self.store)?;
        let current = ReviewDocument::current(&generations, base, root);
        for opened in current.followers(now_ms)? {
            if evidence.from_admins.contains(&opened.next) && holds(&opened.next)? {
                return Ok(Some((current.name, opened)));
            }
        }
        if !self.is_admin() || !holds(&current.name)? {
            return Ok(None);
        }
        let due = current.due_follower(&self.store, now_ms)?;
        Ok(due.map(|opened| (current.name, opened)))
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

    pub(crate) fn retired_reviews(&self) -> Result<Vec<(String, Vec<RetiredGeneration>)>> {
        let generations = store::team_document_generations(&self.store)?;
        let mut retired: BTreeMap<String, Vec<RetiredGeneration>> = BTreeMap::new();
        for (name, _) in generations.iter().filter(|(_, held)| held.retired) {
            if let Some(current) = chain(&generations, name).pop() {
                let earlier = RetiredGeneration { name: name.clone(), links_later: false };
                retired.entry(current).or_default().push(earlier);
            }
        }
        Ok(retired.into_iter().collect())
    }
}
