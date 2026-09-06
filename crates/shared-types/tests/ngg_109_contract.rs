use std::collections::{BTreeMap, BTreeSet};

use serde::{
    de::{value::Error, DeserializeOwned, IntoDeserializer, Visitor},
    ser::{Impossible, SerializeSeq, SerializeStruct},
    Deserializer, Serialize, Serializer,
};
use shared_types::*;

#[derive(Debug, PartialEq)]
enum WireValue {
    String(String),
    Bool(bool),
    Integer(i64),
    None,
    Sequence(Vec<WireValue>),
    Object(BTreeMap<String, WireValue>),
}

struct WireSerializer;
struct WireSequence(Vec<WireValue>);
struct WireStruct(BTreeMap<String, WireValue>);

macro_rules! unsupported_scalar {
    ($($method:ident($ty:ty)),* $(,)?) => {
        $(fn $method(self, _value: $ty) -> Result<Self::Ok, Self::Error> {
            Err(serde::ser::Error::custom(stringify!($method)))
        })*
    };
}

impl Serializer for WireSerializer {
    type Ok = WireValue;
    type Error = Error;
    type SerializeSeq = WireSequence;
    type SerializeTuple = Impossible<WireValue, Error>;
    type SerializeTupleStruct = Impossible<WireValue, Error>;
    type SerializeTupleVariant = Impossible<WireValue, Error>;
    type SerializeMap = Impossible<WireValue, Error>;
    type SerializeStruct = WireStruct;
    type SerializeStructVariant = Impossible<WireValue, Error>;

    unsupported_scalar!(
        serialize_i8(i8),
        serialize_i16(i16),
        serialize_u16(u16),
        serialize_u64(u64),
        serialize_f32(f32),
        serialize_f64(f64),
        serialize_char(char),
        serialize_bytes(&[u8])
    );

    fn serialize_bool(self, value: bool) -> Result<WireValue, Error> {
        Ok(WireValue::Bool(value))
    }

    fn serialize_i32(self, value: i32) -> Result<WireValue, Error> {
        self.serialize_i64(i64::from(value))
    }

    fn serialize_i64(self, value: i64) -> Result<WireValue, Error> {
        Ok(WireValue::Integer(value))
    }

    fn serialize_u8(self, value: u8) -> Result<WireValue, Error> {
        self.serialize_i64(i64::from(value))
    }

    fn serialize_u32(self, value: u32) -> Result<WireValue, Error> {
        self.serialize_i64(i64::from(value))
    }

    fn serialize_str(self, value: &str) -> Result<WireValue, Error> {
        Ok(WireValue::String(value.to_owned()))
    }

    fn serialize_none(self) -> Result<WireValue, Error> {
        Ok(WireValue::None)
    }

    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<WireValue, Error> {
        value.serialize(self)
    }

    fn serialize_unit(self) -> Result<WireValue, Error> {
        Err(serde::ser::Error::custom("unexpected unit"))
    }

    fn serialize_unit_struct(self, _name: &'static str) -> Result<WireValue, Error> {
        self.serialize_unit()
    }

    fn serialize_unit_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
    ) -> Result<WireValue, Error> {
        self.serialize_str(variant)
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        _value: &T,
    ) -> Result<WireValue, Error> {
        self.serialize_unit()
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        _index: u32,
        _variant: &'static str,
        _value: &T,
    ) -> Result<WireValue, Error> {
        self.serialize_unit()
    }

    fn serialize_seq(self, _len: Option<usize>) -> Result<WireSequence, Error> {
        Ok(WireSequence(Vec::new()))
    }

    fn serialize_tuple(self, _len: usize) -> Result<Self::SerializeTuple, Error> {
        Err(serde::ser::Error::custom("unexpected tuple"))
    }

    fn serialize_tuple_struct(
        self,
        _name: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeTupleStruct, Error> {
        Err(serde::ser::Error::custom("unexpected tuple struct"))
    }

    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        _index: u32,
        _variant: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeTupleVariant, Error> {
        Err(serde::ser::Error::custom("unexpected tuple variant"))
    }

    fn serialize_map(self, _len: Option<usize>) -> Result<Self::SerializeMap, Error> {
        Err(serde::ser::Error::custom("unexpected map"))
    }

    fn serialize_struct(self, _name: &'static str, _len: usize) -> Result<WireStruct, Error> {
        Ok(WireStruct(BTreeMap::new()))
    }

    fn serialize_struct_variant(
        self,
        _name: &'static str,
        _index: u32,
        _variant: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeStructVariant, Error> {
        Err(serde::ser::Error::custom("unexpected struct variant"))
    }
}

impl SerializeSeq for WireSequence {
    type Ok = WireValue;
    type Error = Error;

    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
        self.0.push(value.serialize(WireSerializer)?);
        Ok(())
    }

    fn end(self) -> Result<WireValue, Error> {
        Ok(WireValue::Sequence(self.0))
    }
}

impl SerializeStruct for WireStruct {
    type Ok = WireValue;
    type Error = Error;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Error> {
        assert!(self.0.insert(key.to_owned(), value.serialize(WireSerializer)?).is_none());
        Ok(())
    }

    fn end(self) -> Result<WireValue, Error> {
        Ok(WireValue::Object(self.0))
    }
}

impl<'de> IntoDeserializer<'de, Error> for WireValue {
    type Deserializer = Self;

    fn into_deserializer(self) -> Self {
        self
    }
}

impl<'de> Deserializer<'de> for WireValue {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self {
            Self::String(value) => visitor.visit_string(value),
            Self::Bool(value) => visitor.visit_bool(value),
            Self::Integer(value) => visitor.visit_i64(value),
            Self::None => visitor.visit_none(),
            Self::Sequence(values) => {
                visitor.visit_seq(serde::de::value::SeqDeserializer::new(values.into_iter()))
            }
            Self::Object(values) => {
                visitor.visit_map(serde::de::value::MapDeserializer::new(values.into_iter()))
            }
        }
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self {
            Self::None => visitor.visit_none(),
            value => visitor.visit_some(value),
        }
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        match self {
            Self::String(value) => visitor.visit_enum(value.into_deserializer()),
            _ => Err(serde::de::Error::custom("expected enum string")),
        }
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 u8 u16 u32 u64 f32 f64 char str string bytes
        byte_buf unit unit_struct newtype_struct seq tuple tuple_struct map struct
        identifier ignored_any
    }
}

fn round_trip<T: Serialize + DeserializeOwned>(value: T, fields: &[&str]) {
    let wire = value.serialize(WireSerializer).unwrap();
    if let WireValue::Object(ref object) = wire {
        assert!(!object.is_empty());
        assert_eq!(object.keys().map(String::as_str).collect::<Vec<_>>(), fields);
    } else {
        assert!(fields.is_empty());
    }
    let decoded = T::deserialize(value.serialize(WireSerializer).unwrap()).unwrap();
    assert_eq!(decoded.serialize(WireSerializer).unwrap(), wire);
}

fn rejects_unknown_field<T: Serialize + DeserializeOwned>(value: T) {
    let WireValue::Object(mut fields) = value.serialize(WireSerializer).unwrap() else {
        panic!("expected input object");
    };
    assert!(!fields.is_empty());
    fields.insert("unexpectedField".to_owned(), WireValue::Bool(true));
    assert!(T::deserialize(WireValue::Object(fields)).is_err());
}

fn signature() -> Signature {
    Signature {
        name: "Author".into(),
        email: "author@example.test".into(),
        timestamp: 1,
        offset_minutes: 60,
    }
}

#[test]
fn every_ngg_109_dto_round_trips_with_camel_case_fields() {
    let mut checked = BTreeSet::new();
    macro_rules! check {
        ($ty:ident, $value:expr, [$($field:literal),*]) => {{
            round_trip::<$ty>($value, &[$($field),*]);
            checked.insert(stringify!($ty));
        }};
    }
    check!(
        CommitRequest,
        CommitRequest { message: "subject\n\nbody".into(), author: signature() },
        ["author", "message"]
    );
    check!(CommitOutcome, CommitOutcome { commit_oid: "oid".into() }, ["commitOid"]);
    let version = WorkingFileVersion {
        scope: "a".repeat(40),
        identity: "b".repeat(40),
        blob_oid: "c".repeat(40),
        mode: 0o644,
    };
    check!(WorkingFileVersion, version.clone(), ["blobOid", "identity", "mode", "scope"]);
    for reason in [
        WorkingFileUnavailable::Missing,
        WorkingFileUnavailable::NotRegularFile,
        WorkingFileUnavailable::Binary,
        WorkingFileUnavailable::NotUtf8,
        WorkingFileUnavailable::TooLarge,
        WorkingFileUnavailable::UnsupportedPlatform,
    ] {
        check!(WorkingFileUnavailable, reason, []);
        check!(
            WorkingFileRead,
            WorkingFileRead::Unavailable { path: "source.rs".into(), reason },
            ["kind", "path", "reason"]
        );
    }
    check!(
        WorkingFileRead,
        WorkingFileRead::Editable {
            path: "source.rs".into(),
            content: "first\r\nlast".into(),
            version: version.clone()
        },
        ["content", "kind", "path", "version"]
    );
    check!(
        WorkingFileSaveRequest,
        WorkingFileSaveRequest {
            path: "source.rs".into(),
            content: "".into(),
            version: version.clone()
        },
        ["content", "path", "version"]
    );
    check!(
        WorkingFileSave,
        WorkingFileSave { path: "source.rs".into(), version: version.clone() },
        ["path", "version"]
    );

    check!(CheckoutRequest, CheckoutRequest { target: "main".into() }, ["target"]);
    check!(CheckoutRefusalReason, CheckoutRefusalReason::DirtyWorktree, []);
    check!(
        CheckoutOutcome,
        CheckoutOutcome {
            head_oid: Some("oid".into()),
            branch_name: Some("main".into()),
            refusal_reason: None
        },
        ["branchName", "headOid", "refusalReason"]
    );
    check!(
        CheckoutOutcome,
        CheckoutOutcome {
            head_oid: None,
            branch_name: None,
            refusal_reason: Some(CheckoutRefusalReason::DirtyWorktree)
        },
        ["branchName", "headOid", "refusalReason"]
    );
    check!(
        RemoteEntry,
        RemoteEntry { name: "origin".into(), sanitized_url: "https://example.test/repo".into() },
        ["name", "sanitizedUrl"]
    );
    check!(
        RefUpdate,
        RefUpdate {
            ref_name: "refs/heads/main".into(),
            old_oid: "a".repeat(40),
            new_oid: "b".repeat(40)
        },
        ["newOid", "oldOid", "refName"]
    );
    check!(
        FetchRequest,
        FetchRequest {
            remote_name: "origin".into(),
            refspecs: vec![],
            prune: false,
            download_tags: false
        },
        ["downloadTags", "prune", "refspecs", "remoteName"]
    );
    check!(
        FetchOutcome,
        FetchOutcome {
            remote_name: "origin".into(),
            updates: vec![RefUpdate {
                ref_name: "refs/remotes/origin/main".into(),
                old_oid: "a".repeat(40),
                new_oid: "b".repeat(40)
            }]
        },
        ["remoteName", "updates"]
    );
    check!(
        PushRequest,
        PushRequest { remote_name: "origin".into(), branch_name: "main".into(), force: false },
        ["branchName", "force", "remoteName"]
    );
    check!(
        PushOutcome,
        PushOutcome {
            remote_name: "origin".into(),
            branch_name: "main".into(),
            local_oid: "a".repeat(40),
            advertised_remote_oid: Some("b".repeat(40))
        },
        ["advertisedRemoteOid", "branchName", "localOid", "remoteName"]
    );
    check!(
        PushOutcome,
        PushOutcome {
            remote_name: "origin".into(),
            branch_name: "main".into(),
            local_oid: "a".repeat(40),
            advertised_remote_oid: None
        },
        ["advertisedRemoteOid", "branchName", "localOid", "remoteName"]
    );
    check!(
        BranchCreateRequest,
        BranchCreateRequest { branch_name: "topic".into(), start_point: "HEAD".into() },
        ["branchName", "startPoint"]
    );
    check!(
        BranchDeleteRequest,
        BranchDeleteRequest { branch_name: "topic".into() },
        ["branchName"]
    );
    check!(
        DiffFileSummary,
        DiffFileSummary {
            old_path: None,
            new_path: Some("vendor/source.rs".into()),
            status: DiffFileStatus::Added,
        },
        ["newPath", "oldPath", "status"]
    );
    check!(
        DiffFileStats,
        DiffFileStats::Ready {
            path: "source.rs".into(),
            additions: 12,
            deletions: 3,
            binary: false
        },
        ["additions", "binary", "deletions", "kind", "path"]
    );
    check!(
        DiffFileStats,
        DiffFileStats::Unavailable { path: "missing.rs".into(), reason: "File was removed".into() },
        ["kind", "path", "reason"]
    );
    check!(
        DiffContext,
        DiffContext {
            id: "ctx-1".into(),
            target: DiffTarget::TreeToTree {
                old_sha: "a1b2c3d4e5f6".into(),
                new_sha: "f6e5d4c3b2a1".into(),
            },
            old_path_bytes: Some(b"src/old_name.rs".to_vec()),
            new_path_bytes: Some(b"src/new_name.rs".to_vec()),
            old_line_count: 42,
            new_line_count: 57,
        },
        ["id", "newLineCount", "newPathBytes", "oldLineCount", "oldPathBytes", "target"]
    );
    check!(
        DiffContextRequest,
        DiffContextRequest {
            context: DiffContext {
                id: "ctx-2".into(),
                target: DiffTarget::WorkdirToIndex,
                old_path_bytes: Some(b"src/lib.rs".to_vec()),
                new_path_bytes: Some(b"src/lib.rs".to_vec()),
                old_line_count: 10,
                new_line_count: 12,
            },
            old_start: 3,
            new_start: 5,
            count: 8,
        },
        ["context", "count", "newStart", "oldStart"]
    );

    assert_eq!(
        CheckoutRefusalReason::DirtyWorktree.serialize(WireSerializer).unwrap(),
        WireValue::String("dirtyWorktree".into())
    );
    check!(
        CommitIdentity,
        CommitIdentity { name: "Author".into(), email: "author@example.com".into() },
        ["email", "name"]
    );
    let baseline: BTreeSet<_> = [
        "Signature",
        "CommitNode",
        "RefKind",
        "BranchRef",
        "WorkingTreeStatus",
        "StatusEntry",
        "RepositoryStatus",
        "DiffFileStatus",
        "DiffLineOrigin",
        "DiffLine",
        "HunkSelection",
        "DiffHunk",
        "DiffFile",
        "DiffTarget",
        "RebaseAction",
        "RebaseStep",
        "RebasePlan",
        "RebaseExecution",
        "RebasePause",
        "ConflictBlob",
        "ConflictHunk",
        "MergeConflict",
        "ConflictResolutionChoice",
        "ConflictResolution",
        "Worktree",
        "WorktreeState",
    ]
    .into_iter()
    .collect();
    let source =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/lib.rs")).unwrap();
    let declarations: BTreeSet<_> = source
        .lines()
        .filter_map(|line| {
            line.strip_prefix("pub struct ")
                .or_else(|| line.strip_prefix("pub enum "))
                .map(|declaration| declaration.split_whitespace().next().unwrap())
        })
        .collect();
    let phase_two: BTreeSet<_> = [
        "JobId",
        "JobCancellationPoint",
        "JobCancellationReason",
        "JobPhase",
        "JobProgress",
        "JobCancelRequest",
        "GraphCursor",
        "GraphPageRequest",
        "GraphTruncation",
        "GraphPage",
        "HunkLineSelection",
        "WorktreeInspectionComparison",
        "WorktreeInspectionState",
        "GraphRevealTarget",
        "RepositorySurfaceTab",
        "RepositoryPaneLayout",
        "WorktreeViewState",
        "RebaseRecovery",
        "RebaseRecoveryPhase",
    ]
    .into_iter()
    .collect();
    let covered_elsewhere: BTreeSet<_> = baseline.union(&phase_two).copied().collect();
    assert_eq!(covered_elsewhere.len(), baseline.len() + phase_two.len());
    assert!(declarations.len() > covered_elsewhere.len());
    assert!(covered_elsewhere.is_subset(&declarations));
    let new_dtos: BTreeSet<_> = declarations.difference(&covered_elsewhere).copied().collect();
    assert!(!new_dtos.is_empty());
    let dtos_checked = checked.len();
    assert!(dtos_checked >= new_dtos.len());
    assert_eq!(checked, new_dtos);

    let mut inputs_checked = BTreeSet::new();
    macro_rules! check_input {
        ($ty:ident, $value:expr) => {{
            rejects_unknown_field::<$ty>($value);
            inputs_checked.insert(stringify!($ty));
        }};
    }
    check_input!(
        FetchRequest,
        FetchRequest {
            remote_name: "origin".into(),
            refspecs: vec![],
            prune: false,
            download_tags: false
        }
    );
    check_input!(CommitRequest, CommitRequest { message: "subject".into(), author: signature() });
    check_input!(CheckoutRequest, CheckoutRequest { target: "main".into() });
    check_input!(
        WorkingFileSaveRequest,
        WorkingFileSaveRequest {
            path: "source.rs".into(),
            content: "new bytes".into(),
            version: version.clone()
        }
    );
    rejects_unknown_field(version);

    check_input!(
        PushRequest,
        PushRequest { remote_name: "origin".into(), branch_name: "main".into(), force: false }
    );
    check_input!(
        BranchCreateRequest,
        BranchCreateRequest { branch_name: "topic".into(), start_point: "HEAD".into() }
    );
    check_input!(BranchDeleteRequest, BranchDeleteRequest { branch_name: "topic".into() });
    check_input!(
        DiffContextRequest,
        DiffContextRequest {
            context: DiffContext {
                id: "ctx-3".into(),
                target: DiffTarget::IndexToHead,
                old_path_bytes: Some(b"src/main.rs".to_vec()),
                new_path_bytes: Some(b"src/main.rs".to_vec()),
                old_line_count: 20,
                new_line_count: 25,
            },
            old_start: 1,
            new_start: 2,
            count: 4,
        }
    );
    let declared_inputs: BTreeSet<_> =
        new_dtos.iter().copied().filter(|name| name.ends_with("Request")).collect();
    assert!(!declared_inputs.is_empty());
    assert!(inputs_checked.len() >= declared_inputs.len());
    assert_eq!(inputs_checked, declared_inputs);
}
