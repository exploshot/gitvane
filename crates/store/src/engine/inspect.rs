use std::collections::BTreeSet;

use redb::ReadableTable;
use serde::Serialize;
use shared_errors::Error;

use super::{
    keyspace::{DurabilityClass, KeyspacePrefix, split_record},
    registry::{REGISTERED_INDEXES, registered_keyspaces},
    snapshot::Snapshot,
    table::ENGINE_SUBJECT,
};
use crate::error::{store_err, store_failure};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordSample {
    pub key_hex: String,
    pub version: u64,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyspaceReport {
    pub name: &'static str,
    pub prefix_hex: String,
    pub value_format: u8,
    pub durability: DurabilityClass,
    pub records: usize,
    pub samples: Vec<RecordSample>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineInspection {
    pub commit_counter: u64,
    pub unregistered_records: usize,
    pub keyspaces: Vec<KeyspaceReport>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum VerifyFinding {
    UnregisteredKey { key_hex: String },
    UndecodableValue { keyspace: &'static str, key_hex: String, detail: String },
    VersionAheadOfCounter { keyspace: &'static str, key_hex: String, version: u64, counter: u64 },
    DanglingIndexEntry { index: &'static str, key_hex: String },
    MissingIndexEntry { index: &'static str, key_hex: String },
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect::<Vec<_>>().concat()
}

pub(super) fn inspect(
    snapshot: &Snapshot,
    only: Option<&str>,
    sample_limit: usize,
) -> Result<EngineInspection, Error> {
    let mut pairs: Vec<_> = registered_keyspaces()
        .into_iter()
        .map(|descriptor| {
            let report = KeyspaceReport {
                name: descriptor.prefix.name,
                prefix_hex: hex(descriptor.prefix.bytes),
                value_format: descriptor.value_format,
                durability: descriptor.durability,
                records: 0,
                samples: Vec::new(),
            };
            (descriptor, report)
        })
        .collect();
    if let Some(name) = only.filter(|name| !pairs.iter().any(|(_, report)| report.name == *name)) {
        return Err(store_failure("inspect", ENGINE_SUBJECT, &format!("unknown keyspace {name}")));
    }
    let mut unregistered_records = 0;
    for entry in snapshot.records()?.iter().map_err(store_err("iter", ENGINE_SUBJECT))? {
        let (key, stored) = entry.map_err(store_err("iter", ENGINE_SUBJECT))?;
        let key = key.value();
        let stored = stored.value();
        match pairs.iter_mut().find(|(descriptor, _)| key.starts_with(descriptor.prefix.bytes)) {
            Some((descriptor, report)) => {
                report.records += 1;
                if only.is_none_or(|name| name == report.name)
                    && report.samples.len() < sample_limit
                {
                    report.samples.push(RecordSample {
                        key_hex: hex(key),
                        version: split_record(stored, report.name)?.0.get(),
                        value: descriptor.render(stored)?,
                    });
                }
            }
            None => unregistered_records += 1,
        }
    }
    Ok(EngineInspection {
        commit_counter: snapshot.commit_counter()?.get(),
        unregistered_records,
        keyspaces: pairs
            .into_iter()
            .map(|(_, report)| report)
            .filter(|report| only.is_none_or(|name| name == report.name))
            .collect(),
    })
}

pub(super) fn verify(snapshot: &Snapshot) -> Result<Vec<VerifyFinding>, Error> {
    let counter = snapshot.commit_counter()?.get();
    let descriptors = registered_keyspaces();
    let table = snapshot.records()?;
    let mut findings = Vec::new();
    for entry in table.iter().map_err(store_err("iter", ENGINE_SUBJECT))? {
        let (key, stored) = entry.map_err(store_err("iter", ENGINE_SUBJECT))?;
        let key = key.value();
        let stored = stored.value();
        let Some(descriptor) = descriptors.iter().find(|d| key.starts_with(d.prefix.bytes)) else {
            findings.push(VerifyFinding::UnregisteredKey { key_hex: hex(key) });
            continue;
        };
        let keyspace = descriptor.prefix.name;
        let version = descriptor
            .render(stored)
            .and_then(|_| split_record(stored, keyspace))
            .map(|(version, _)| version.get());
        match version {
            Ok(version) if version > counter => {
                findings.push(VerifyFinding::VersionAheadOfCounter {
                    keyspace,
                    key_hex: hex(key),
                    version,
                    counter,
                })
            }
            Ok(_) => {}
            Err(error) => findings.push(VerifyFinding::UndecodableValue {
                keyspace,
                key_hex: hex(key),
                detail: error.to_string(),
            }),
        }
    }
    for spec in REGISTERED_INDEXES {
        let sources = key_suffixes(&table, spec.source)?;
        let indexed = key_suffixes(&table, spec.index)?;
        findings.extend(indexed.difference(&sources).map(|key| {
            VerifyFinding::DanglingIndexEntry { index: spec.index.name, key_hex: hex(key) }
        }));
        findings.extend(sources.difference(&indexed).map(|key| VerifyFinding::MissingIndexEntry {
            index: spec.index.name,
            key_hex: hex(key),
        }));
    }
    Ok(findings)
}

fn key_suffixes(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    prefix: KeyspacePrefix,
) -> Result<BTreeSet<Vec<u8>>, Error> {
    let mut suffixes = BTreeSet::new();
    for entry in table.range(prefix.bytes..).map_err(store_err("range", prefix.name))? {
        let (key, _) = entry.map_err(store_err("range", prefix.name))?;
        match key.value().strip_prefix(prefix.bytes) {
            Some(suffix) => suffixes.insert(suffix.to_vec()),
            None => break,
        };
    }
    Ok(suffixes)
}
