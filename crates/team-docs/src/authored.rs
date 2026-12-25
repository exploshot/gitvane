use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use serde::de::DeserializeOwned;
use shared_errors::{Result, TeamDocumentRejection};

use crate::document::{
    ContainerShape, Records, Schema, TeamDocument, join, parse_position, position_text, split,
};
use crate::identity::from_hex;
use crate::signed_update::{RECORD_DOMAIN, sign_payload, verify_payload};
use crate::{DeviceId, DeviceKey, encode_hex, rejected};

pub(crate) const AUTHORED_PARTS: usize = 4;
pub(crate) const MAX_AUTHORED_RECORDS: usize = 4096;

pub(crate) trait Record: Serialize + DeserializeOwned {
    const CONTAINER: &'static str;

    fn verify(&self) -> Result<()>;

    fn subject(&self) -> String;
}

pub(crate) fn require(holds: bool, reason: TeamDocumentRejection) -> Result<()> {
    if holds { Ok(()) } else { Err(rejected(reason)) }
}

pub(crate) fn require_bounded(text: &str, limit: usize) -> Result<()> {
    require(text.len() <= limit, TeamDocumentRejection::TooLarge)?;
    require(
        !text.is_empty() && !text.chars().any(char::is_control),
        TeamDocumentRejection::MalformedRecord,
    )
}

pub(crate) struct Stated<T> {
    pub(crate) author: String,
    pub(crate) revision: u64,
    pub(crate) record: T,
}

pub(crate) struct Change {
    container: &'static str,
    removed: Vec<String>,
    added: Vec<String>,
}

impl Change {
    pub(crate) fn replacing(container: &'static str, removed: Vec<String>, added: String) -> Self {
        Self { container, removed, added: vec![added] }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.removed.is_empty() && self.added.is_empty()
    }
}

pub(crate) fn parse<T: Record>(key: &str) -> Result<Stated<T>> {
    let [author, revision, _, text] = split::<AUTHORED_PARTS>(key)?;
    let record: T =
        serde_json::from_str(text).map_err(|_| rejected(TeamDocumentRejection::MalformedRecord))?;
    record.verify()?;
    Ok(Stated { author: author.to_owned(), revision: parse_position(revision)?, record })
}

fn signed_text(container: &str, revision: &str, text: &str) -> Vec<u8> {
    join(&[container, revision, text]).into_bytes()
}

fn verify_signature(document: &str, container: &str, key: &str) -> Result<()> {
    let [author, revision, signature, text] = split::<AUTHORED_PARTS>(key)?;
    let signature =
        from_hex(signature).ok_or_else(|| rejected(TeamDocumentRejection::SignatureInvalid))?;
    let device = DeviceId::from_hex(author)?;
    let signed = signed_text(container, revision, text);
    verify_payload(RECORD_DOMAIN, device, document, &signed, &signature)
}

pub(crate) fn verify_records<T: Record>(records: &Records) -> Result<()> {
    let keys = records.keys(T::CONTAINER);
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for key in keys {
        let [author, revision, ..] = split::<AUTHORED_PARTS>(key)?;
        let stated = parse::<T>(key)?;
        if DeviceId::from_hex(author)?.to_hex() != author {
            return Err(rejected(TeamDocumentRejection::invalid_identifier(author)));
        }
        require(
            position_text(stated.revision) == revision && stated.revision <= records.operations(),
            TeamDocumentRejection::MalformedRecord,
        )?;
        let count = counts.entry(stated.author).or_insert(0);
        *count += 1;
        require(*count <= MAX_AUTHORED_RECORDS, TeamDocumentRejection::TooLarge)?;
    }
    let document = records.document()?;
    keys.iter().try_for_each(|key| verify_signature(document, T::CONTAINER, key))
}

pub(crate) const fn authored(name: &'static str) -> ContainerShape {
    ContainerShape { name, parts: AUTHORED_PARTS, position_last: false, allowed_last: &[] }
}

impl<S: Schema> TeamDocument<S> {
    pub(crate) fn write(&self, key: &DeviceKey, changes: &[Change]) -> Result<()> {
        let author = key.device_id().to_hex();
        let revision = position_text(self.next_revision()?);
        let document = self.name()?;
        for Change { container, removed, added } in changes {
            for text in added {
                let signed = signed_text(container, &revision, text);
                let signature = encode_hex(&sign_payload(RECORD_DOMAIN, key, document, &signed));
                self.put(container, &join(&[&author, &revision, &signature, text]))?;
            }
            removed.iter().try_for_each(|key| self.remove(container, key))?;
        }
        self.commit();
        Ok(())
    }

    fn next_revision(&self) -> Result<u64> {
        let mut newest = 0;
        for shape in S::CONTAINERS {
            for key in self.keys(shape.name) {
                let [_, revision, ..] = split::<AUTHORED_PARTS>(&key)?;
                newest = newest.max(parse_position(revision)?);
            }
        }
        newest.checked_add(1).ok_or_else(|| rejected(TeamDocumentRejection::MalformedRecord))
    }

    pub(crate) fn records<T: Record>(&self) -> Result<Vec<Stated<T>>> {
        let mut records: Vec<Stated<T>> =
            self.keys(T::CONTAINER).iter().map(|key| parse(key)).collect::<Result<_>>()?;
        records.sort_by(|left, right| {
            (left.revision, &left.author).cmp(&(right.revision, &right.author))
        });
        Ok(records)
    }

    pub(crate) fn changes<T: Record>(
        &self,
        author: &str,
        stated: &[T],
        keeps_missing: bool,
    ) -> Result<Change> {
        require(stated.len() <= MAX_AUTHORED_RECORDS, TeamDocumentRejection::TooLarge)?;
        let own = join(&[author, ""]);
        let mut held: BTreeMap<String, String> = BTreeMap::new();
        let mut removed = Vec::new();
        for key in self.keys(T::CONTAINER).into_iter().filter(|key| key.starts_with(&own)) {
            let [.., text] = split::<AUTHORED_PARTS>(&key)?;
            removed.extend(held.insert(text.to_owned(), key));
        }
        let subjects: BTreeSet<String> = stated.iter().map(Record::subject).collect();
        let stated = stated
            .iter()
            .map(|record| {
                record.verify()?;
                serde_json::to_string(record).map_err(|_| rejected(TeamDocumentRejection::Encode))
            })
            .collect::<Result<BTreeSet<String>>>()?;
        let added = stated.iter().filter(|text| !held.contains_key(*text)).cloned().collect();
        for (_, key) in held.into_iter().filter(|(text, _)| !stated.contains(text)) {
            if !keeps_missing || subjects.contains(&parse::<T>(&key)?.record.subject()) {
                removed.push(key);
            }
        }
        Ok(Change { container: T::CONTAINER, removed, added })
    }
}
