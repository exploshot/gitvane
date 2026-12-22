use std::collections::{BTreeMap, BTreeSet};

use serde::{
    Deserializer, Serialize, Serializer,
    de::{DeserializeOwned, IntoDeserializer, Visitor, value::Error},
    ser::{Impossible, SerializeSeq, SerializeStruct},
};
use shared_types::*;

#[test]
fn ignored_hook_warning_has_a_typed_push_wire_shape() {
    let warning = PushWarning::IgnoredHook { path: "/repo/hooks/pre-push".into() };
    let value = serde_json::to_value(&warning).unwrap();
    assert_eq!(value, serde_json::json!({ "ignoredHook": { "path": "/repo/hooks/pre-push" } }));
    assert_eq!(serde_json::from_value::<PushWarning>(value).unwrap(), warning);
}

#[test]
fn stale_tracking_ref_warning_has_a_typed_push_wire_shape() {
    let warning = PushWarning::TrackingRefStale;
    let value = serde_json::to_value(&warning).unwrap();
    assert_eq!(value, serde_json::json!("trackingRefStale"));
    assert_eq!(serde_json::from_value::<PushWarning>(value).unwrap(), warning);
}

#[test]
fn tag_annotation_accepts_only_the_message_and_rejects_client_signatures() {
    let message = serde_json::json!({ "message": "Release 1.0" });
    assert!(serde_json::from_value::<TagAnnotation>(message.clone()).is_ok());
    let mut legacy = message.clone();
    legacy["tagger"] = serde_json::to_value(signature()).unwrap();
    assert!(serde_json::from_value::<TagAnnotation>(legacy).is_err());
    let client_fields = ["tagger", "timestamp", "offsetMinutes", "name", "email"];
    let results: Vec<_> = client_fields
        .into_iter()
        .map(|field| {
            let mut request = message.clone();
            request[field] = serde_json::json!("client supplied");
            (field, serde_json::from_value::<TagAnnotation>(request))
        })
        .collect();
    assert_eq!(results.len(), 5);
    for (field, result) in results {
        assert!(result.is_err(), "{field}");
    }
}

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

    fn serialize_u64(self, value: u64) -> Result<WireValue, Error> {
        self.serialize_i64(i64::try_from(value).map_err(serde::ser::Error::custom)?)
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
    check!(DiffBlob, DiffBlob { oid: Some("a".repeat(40)), bytes: 8 }, ["bytes", "oid"]);
    check!(
        ImageBlobRead,
        ImageBlobRead::Ready { mime_type: "image/png".into(), bytes: vec![1, 2], size: 2 },
        ["bytes", "kind", "mimeType", "size"]
    );
    check!(ImageBlobRead, ImageBlobRead::TooLarge { size: 9 }, ["kind", "size"]);
    check!(ImageBlobRead, ImageBlobRead::Unsupported { size: 9 }, ["kind", "size"]);
    check!(ImageBlobRead, ImageBlobRead::Unavailable, ["kind"]);
    check!(HistorySearchMode, HistorySearchMode::Occurrences, []);
    check!(
        HistorySearchRequest,
        HistorySearchRequest {
            mode: HistorySearchMode::ChangedLines,
            pattern: "needle".into(),
            path: Some("code.txt".into())
        },
        ["mode", "path", "pattern"]
    );
    check!(
        HistorySearchHit,
        HistorySearchHit { sha: "a".repeat(40), summary: "add needle".into() },
        ["sha", "summary"]
    );
    check!(
        HistorySearchOutcome,
        HistorySearchOutcome {
            hits: vec![HistorySearchHit { sha: "a".repeat(40), summary: "add needle".into() }],
            examined: 1,
            truncated: false
        },
        ["examined", "hits", "truncated"]
    );
    check!(
        ContextTargetState,
        ContextTargetState {
            rewrite_reachable: true,
            interactive_rebase_range: false,
            replay_blocked: false,
            has_parent: true,
            has_older_neighbor: false,
            branch_merged: Some(true),
            branch_merge_target: Some("HEAD".into()),
            branch_checked_out: Some(false),
        },
        [
            "branchCheckedOut",
            "branchMergeTarget",
            "branchMerged",
            "hasOlderNeighbor",
            "hasParent",
            "interactiveRebaseRange",
            "replayBlocked",
            "rewriteReachable"
        ]
    );
    check!(
        FileHistoryEntry,
        FileHistoryEntry {
            sha: "a".repeat(40),
            path: "new.txt".into(),
            previous_path: Some("old.txt".into()),
            parent_sha: Some("b".repeat(40)),
            summary: "rename".into(),
            author: "Ada".into(),
            timestamp: 1,
            offset_minutes: 60,
        },
        [
            "author",
            "offsetMinutes",
            "parentSha",
            "path",
            "previousPath",
            "sha",
            "summary",
            "timestamp"
        ]
    );
    let blame_line = FileBlameLine {
        number: 1,
        content: "line".into(),
        sha: "a".repeat(40),
        original_path: "old.txt".into(),
        original_line: 2,
        author: "Ada".into(),
        author_email: "ada@example.test".into(),
        timestamp: 1,
        offset_minutes: 60,
        summary: "rename".into(),
        parent_sha: Some("b".repeat(40)),
        parent_path: Some("old.txt".into()),
    };
    check!(
        FileBlameLine,
        blame_line.clone(),
        [
            "author",
            "authorEmail",
            "content",
            "number",
            "offsetMinutes",
            "originalLine",
            "originalPath",
            "parentPath",
            "parentSha",
            "sha",
            "summary",
            "timestamp"
        ]
    );
    check!(
        FileBlame,
        FileBlame { revision: "a".repeat(40), path: "new.txt".into(), lines: vec![blame_line] },
        ["lines", "path", "revision"]
    );
    check!(MergeState, MergeState { source_ref: None }, ["sourceRef"]);
    check!(RebaseAvailability, RebaseAvailability::Available, ["kind"]);
    check!(
        RebaseAvailability,
        RebaseAvailability::BlockedByMergeCommit { merge_oid: "a".repeat(40) },
        ["kind", "mergeOid"]
    );
    check!(
        CommitRequest,
        CommitRequest {
            message: "subject\n\nbody".into(),
            author: signature(),
            author_date: None,
            committer_date: None,
            no_verify: false,
        },
        ["author", "authorDate", "committerDate", "message", "noVerify"]
    );
    check!(
        CommitOutcome,
        CommitOutcome {
            commit_oid: "oid".into(),
            stdout: Some("hook output".into()),
            stderr: Some("hook warning".into())
        },
        ["commitOid", "stderr", "stdout"]
    );
    check!(
        CommitOutcome,
        CommitOutcome { commit_oid: "oid".into(), stdout: None, stderr: None },
        ["commitOid"]
    );
    check!(
        CherryPickOutcome,
        CherryPickOutcome {
            commit: CommitOutcome { commit_oid: "oid".into(), stdout: None, stderr: None },
            conflict: Some("a.txt".into())
        },
        ["commit", "conflict"]
    );
    let cleanup_recovery = MergeCleanupRecoveryOutcome {
        path: "/tmp/attention".into(),
        status: StagedPathStatus::RequiresAttention,
        error_code: Some("merge_cleanup_recovery".into()),
        detail: Some("cleanup journal has an unsupported version".into()),
        recovery_command: vec![
            "gv".into(),
            "--repo".into(),
            "/tmp/repository".into(),
            "worktree".into(),
            "prune".into(),
        ],
    };
    check!(
        MergeCleanupRecoveryOutcome,
        cleanup_recovery.clone(),
        ["detail", "errorCode", "path", "recoveryCommand", "status"]
    );
    check!(
        MergeCleanupRecoveryOutcome,
        MergeCleanupRecoveryOutcome {
            path: "/tmp/recovered".into(),
            status: StagedPathStatus::Completed,
            error_code: None,
            detail: None,
            recovery_command: vec![],
        },
        ["detail", "errorCode", "path", "recoveryCommand", "status"]
    );
    check!(
        MergeCleanup,
        MergeCleanup {
            branch_deleted: true,
            worktree_removed: Some("/tmp/worktree".into()),
            skipped_reason: None,
            cleanup_recovery: Vec::new(),
        },
        ["branchDeleted", "skippedReason", "worktreeRemoved"]
    );
    check!(
        MergeCleanup,
        MergeCleanup {
            cleanup_recovery: vec![cleanup_recovery.clone()],
            ..MergeCleanup::default()
        },
        ["branchDeleted", "cleanupRecovery", "skippedReason", "worktreeRemoved"]
    );
    check!(
        PushRefspecRequest,
        PushRefspecRequest {
            remote_name: "origin".into(),
            source_branch: "topic".into(),
            destination_branch: "main".into(),
            expected_remote_oid: Some("a".repeat(40)),
            no_verify: false,
        },
        ["destinationBranch", "expectedRemoteOid", "noVerify", "remoteName", "sourceBranch"]
    );
    for status in [
        MergeStatus::Merged,
        MergeStatus::Conflicted,
        MergeStatus::Paused,
        MergeStatus::UpToDate,
        MergeStatus::Aborted,
    ] {
        check!(MergeStatus, status, []);
        check!(
            MergeOutcome,
            MergeOutcome {
                status,
                head_oid: "b".repeat(40),
                structurally_resolved_paths: Vec::new(),
                cleanup: shared_types::MergeCleanup::default(),
                discard_backup: None
            },
            ["cleanup", "headOid", "status", "structurallyResolvedPaths"]
        );
    }
    assert_eq!(
        MergeStatus::UpToDate.serialize(WireSerializer).unwrap(),
        WireValue::String("up_to_date".into())
    );
    let graph_edge = GraphLayoutEdge { parent_sha: "b".repeat(40), parent_lane: 1, parent_row: 1 };
    check!(GraphLayoutEdge, graph_edge.clone(), ["parentLane", "parentRow", "parentSha"]);
    let graph_row =
        GraphLayoutRow { sha: "a".repeat(40), row: 0, lane: 0, edges: vec![graph_edge] };
    check!(GraphLayoutRow, graph_row.clone(), ["edges", "lane", "row", "sha"]);
    check!(
        CommitGraph,
        CommitGraph {
            nodes: std::sync::Arc::new(vec![CommitNode {
                sha: graph_row.sha.clone(),
                parents: vec!["b".repeat(40)],
                author: signature(),
                committer: signature(),
                summary: "merge".into(),
                body: None,
            }]),
            layout: vec![graph_row],
        },
        ["layout", "nodes"]
    );
    check!(
        GraphSeedFilter,
        GraphSeedFilter { hidden_refs: vec!["refs/heads/topic".into()], solo_ref: None },
        ["hiddenRefs", "soloRef"]
    );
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
        DeleteRemoteBranchRequest,
        DeleteRemoteBranchRequest {
            remote_name: "origin".into(),
            branch_name: "topic".into(),
            expected_remote_oid: Some("a".repeat(40))
        },
        ["branchName", "expectedRemoteOid", "remoteName"]
    );
    check!(
        DeleteRemoteBranchOutcome,
        DeleteRemoteBranchOutcome {
            remote_name: "origin".into(),
            branch_name: "topic".into(),
            deleted_remote_oid: "a".repeat(40),
            warnings: vec![]
        },
        ["branchName", "deletedRemoteOid", "remoteName", "warnings"]
    );
    check!(
        PushOutcome,
        PushOutcome {
            remote_name: "origin".into(),
            branch_name: "main".into(),
            local_oid: "a".repeat(40),
            advertised_remote_oid: Some("b".repeat(40)),
            remote_oid: "a".repeat(40),
            warnings: vec![]
        },
        ["advertisedRemoteOid", "branchName", "localOid", "remoteName", "remoteOid", "warnings"]
    );
    checked.insert("PushWarning");
    let patch = WorktreeViewPatch {
        worktree_path: "/repo".into(),
        changes: BTreeMap::from([("search".into(), serde_json::json!("topic"))]),
    };
    let patch_json = serde_json::to_value(&patch).unwrap();
    assert_eq!(
        patch_json,
        serde_json::json!({
            "changes": { "search": "topic" }, "worktreePath": "/repo"
        })
    );
    let decoded: WorktreeViewPatch = serde_json::from_value(patch_json.clone()).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), patch_json);
    checked.insert("WorktreeViewPatch");
    check!(
        PushOutcome,
        PushOutcome {
            remote_name: "origin".into(),
            branch_name: "main".into(),
            local_oid: "a".repeat(40),
            advertised_remote_oid: None,
            remote_oid: "a".repeat(40),
            warnings: vec![]
        },
        ["advertisedRemoteOid", "branchName", "localOid", "remoteName", "remoteOid", "warnings"]
    );
    check!(
        BranchCreateRequest,
        BranchCreateRequest { branch_name: "topic".into(), start_point: "HEAD".into() },
        ["branchName", "startPoint"]
    );
    check!(
        BranchDeleteRequest,
        BranchDeleteRequest { branch_name: "topic".into(), force: false, expected_tip_oid: None },
        ["branchName", "expectedTipOid", "force"]
    );
    check!(
        DiffFileSummary,
        DiffFileSummary {
            old_path: None,
            new_path: Some("vendor/source.rs".into()),
            status: DiffFileStatus::Added,
            similarity: None,
            identity: Some("content-id".into()),
        },
        ["identity", "newPath", "oldPath", "status"]
    );
    check!(
        DiffFileStats,
        DiffFileStats::Ready {
            path: "source.rs".into(),
            additions: 12,
            deletions: 3,
            binary: false,
            old_bytes: 100,
            new_bytes: 120,
        },
        ["additions", "binary", "deletions", "kind", "newBytes", "oldBytes", "path"]
    );
    check!(
        DiffFileStats,
        DiffFileStats::Unavailable { path: "missing.rs".into(), reason: "File was removed".into() },
        ["kind", "path", "reason"]
    );
    check!(
        DiffFileStats,
        DiffFileStats::Truncated { shown: 2000, total: 2001 },
        ["kind", "shown", "total"]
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
    check!(
        DiffContext,
        DiffContext {
            id: "ctx-4".into(),
            target: DiffTarget::TreeToWorkdir { sha: "a1b2c3d4e5f6".into() },
            old_path_bytes: Some(b"src/old_name.rs".to_vec()),
            new_path_bytes: Some(b"src/old_name.rs".to_vec()),
            old_line_count: 5,
            new_line_count: 6,
        },
        ["id", "newLineCount", "newPathBytes", "oldLineCount", "oldPathBytes", "target"]
    );
    for mode in [ResetMode::Soft, ResetMode::Mixed, ResetMode::Hard] {
        check!(ResetMode, mode, []);
        check!(
            ResetRequest,
            ResetRequest {
                branch_name: "topic".into(),
                target_oid: "a".repeat(40),
                target_expression: None,
                mode,
                expected_oid: None,
            },
            ["branchName", "mode", "targetExpression", "targetOid"]
        );
    }
    check!(
        BranchRenameRequest,
        BranchRenameRequest { current_name: "old-topic".into(), new_name: "new-topic".into() },
        ["currentName", "newName"]
    );
    check!(
        BranchUpstreamRequest,
        BranchUpstreamRequest {
            branch_name: "topic".into(),
            upstream_ref: "refs/remotes/origin/topic".into()
        },
        ["branchName", "upstreamRef"]
    );
    check!(
        BranchFastForwardRequest,
        BranchFastForwardRequest {
            branch_name: "topic".into(),
            target: Some("main".into()),
            expected_tip_oid: Some("a".repeat(40)),
        },
        ["branchName", "expectedTipOid", "target"]
    );
    check!(
        BranchFastForwardOutcome,
        BranchFastForwardOutcome {
            branch_name: "topic".into(),
            previous_oid: "a".repeat(40),
            target_oid: "b".repeat(40),
            up_to_date: false,
            unreadable_worktrees: vec!["/work/gone".into()],
        },
        ["branchName", "previousOid", "targetOid", "unreadableWorktrees", "upToDate"]
    );
    for direction in [CommitMoveDirection::Older, CommitMoveDirection::Newer] {
        check!(CommitMoveDirection, direction, []);
    }
    check!(
        HistoryEdit,
        HistoryEdit::Reword { commit_oid: "a".repeat(40), message: "fix: typo".into() },
        ["commitOid", "kind", "message"]
    );
    check!(HistoryEdit, HistoryEdit::Drop { commit_oid: "b".repeat(40) }, ["commitOid", "kind"]);
    check!(
        HistoryEdit,
        HistoryEdit::Move { commit_oid: "c".repeat(40), direction: CommitMoveDirection::Newer },
        ["commitOid", "direction", "kind"]
    );
    check!(
        RevertRequest,
        RevertRequest { commit_oid: "d".repeat(40), mainline_parent_index: Some(1) },
        ["commitOid", "mainlineParentIndex"]
    );
    check!(
        PatchApplyRequest,
        PatchApplyRequest { patch_text: "diff --git a/x b/x\n".into() },
        ["patchText"]
    );
    check!(
        PatchApplyOutcome,
        PatchApplyOutcome {
            applied_paths: vec!["src/lib.rs".into()],
            conflicted_paths: vec![],
            skipped_paths: vec![]
        },
        ["appliedPaths", "conflictedPaths", "skippedPaths"]
    );
    check!(TagAnnotation, TagAnnotation { message: "Release 1.0".into() }, ["message"]);
    check!(
        TagCreateRequest,
        TagCreateRequest {
            tag_name: "v1.0.0".into(),
            target_oid: "e".repeat(40),
            annotation: Some(TagAnnotation { message: "Release 1.0".into() }),
            sign: true
        },
        ["annotation", "sign", "tagName", "targetOid"]
    );
    check!(
        TagCreateRequest,
        TagCreateRequest {
            tag_name: "v1.0.0".into(),
            target_oid: "e".repeat(40),
            annotation: None,
            sign: false
        },
        ["annotation", "sign", "tagName", "targetOid"]
    );
    check!(
        TagCreateOutcome,
        TagCreateOutcome {
            tag_name: "v1.0.0".into(),
            tag_oid: "f".repeat(40),
            target_oid: "e".repeat(40),
            annotated: true
        },
        ["annotated", "tagName", "tagOid", "targetOid"]
    );
    check!(
        WorktreeLockRequest,
        WorktreeLockRequest {
            worktree_path: "/tmp/worktree".into(),
            locked: true,
            reason: Some("in use by CI".into())
        },
        ["locked", "reason", "worktreePath"]
    );
    check!(
        WorktreeLockRequest,
        WorktreeLockRequest { worktree_path: "/tmp/worktree".into(), locked: false, reason: None },
        ["locked", "reason", "worktreePath"]
    );
    check!(
        RefSetRequest,
        RefSetRequest {
            ref_name: "refs/heads/topic".into(),
            new_oid: "e".repeat(40),
            expected_old_oid: Some("f".repeat(40)),
            allow_protected: true
        },
        ["allowProtected", "expectedOldOid", "newOid", "refName"]
    );
    check!(
        RefDeleteRequest,
        RefDeleteRequest {
            ref_name: "refs/heads/topic".into(),
            expected_old_oid: None,
            allow_protected: false
        },
        ["allowProtected", "expectedOldOid", "refName"]
    );
    check!(
        RefWriteOutcome,
        RefWriteOutcome {
            warnings: Vec::new(),
            ref_name: "refs/heads/topic".into(),
            old_oid: None,
            new_oid: Some("e".repeat(40))
        },
        ["newOid", "oldOid", "refName", "warnings"]
    );
    check!(
        WorktreeRemoveWithBranchRequest,
        WorktreeRemoveWithBranchRequest {
            worktree_path: "/tmp/worktree".into(),
            branch_name: "topic".into()
        },
        ["branchName", "worktreePath"]
    );
    check!(
        DestructiveOperation,
        DestructiveOperation::ResetHard { branch_name: "topic".into(), target_oid: "a".repeat(40) },
        ["branchName", "kind", "targetOid"]
    );
    check!(
        DestructiveOperation,
        DestructiveOperation::DropCommit { commit_oid: "b".repeat(40) },
        ["commitOid", "kind"]
    );
    check!(
        DestructiveOperation,
        DestructiveOperation::RevertCommit { commit_oid: "c".repeat(40), mainline_parent_index: 1 },
        ["commitOid", "kind", "mainlineParentIndex"]
    );
    check!(
        DestructiveOperation,
        DestructiveOperation::RemoveWorktreeWithBranch {
            worktree_path: "/tmp/worktree".into(),
            branch_name: "topic".into()
        },
        ["branchName", "kind", "worktreePath"]
    );
    check!(
        ConsequenceBlocker,
        ConsequenceBlocker::BranchCheckedOutElsewhere { worktree_path: "/tmp/worktree".into() },
        ["kind", "worktreePath"]
    );
    check!(ConsequenceBlocker, ConsequenceBlocker::WorktreeIsCurrent, ["kind"]);
    check!(ConsequenceBlocker, ConsequenceBlocker::WorktreeLocked, ["kind"]);
    check!(
        ConsequenceBlocker,
        ConsequenceBlocker::BranchUnmerged {
            branch_name: "topic".into(),
            checked_ref: "HEAD".into(),
        },
        ["branchName", "checkedRef", "kind"]
    );
    check!(ConsequenceBlocker, ConsequenceBlocker::DirtyWorktree, ["kind"]);
    check!(
        ConsequenceBlocker,
        ConsequenceBlocker::CommitOutsideRewritableRange { commit_oid: "d".repeat(40) },
        ["commitOid", "kind"]
    );
    check!(
        ConsequenceBlocker,
        ConsequenceBlocker::MergeCommitUnsupported { commit_oid: "e".repeat(40) },
        ["commitOid", "kind"]
    );
    check!(
        OperationConsequence,
        OperationConsequence {
            operation: DestructiveOperation::DropCommit { commit_oid: "b".repeat(40) },
            discarded_commits: vec![CommitNode {
                sha: "b".repeat(40),
                parents: vec!["a".repeat(40)],
                author: signature(),
                committer: signature(),
                summary: "wip".into(),
                body: None
            }],
            deleted_refs: vec!["refs/heads/topic".into()],
            discarded_paths: vec!["src/lib.rs".into()],
            changed_paths: vec![],
            removed_worktree_paths: vec![],
            truncated: false,
            blockers: vec![ConsequenceBlocker::DirtyWorktree]
        },
        [
            "blockers",
            "changedPaths",
            "deletedRefs",
            "discardedCommits",
            "discardedPaths",
            "operation",
            "removedWorktreePaths",
            "truncated"
        ]
    );
    check!(
        WorktreeStateRead,
        WorktreeStateRead {
            path: "/tmp/worktree".into(),
            state: None,
            error: Some("worktree is missing".into()),
            unavailable_reason: Some(WorktreeUnavailableReason::Missing),
        },
        ["error", "path", "state", "unavailableReason"]
    );
    check!(WorktreeUnavailableReason, WorktreeUnavailableReason::PermissionDenied, []);
    check!(
        WorktreePruneResult,
        WorktreePruneResult {
            cleanup_recovery: Vec::new(),
            pruned_registrations: vec![],
            recovered_staged_paths: vec!["/tmp/recovered".into()],
            unrecovered_staged_paths: vec!["/tmp/attention".into()],
            staged_path_outcomes: vec![StagedPathOutcome {
                path: "/tmp/recovered".into(),
                status: StagedPathStatus::Completed,
                reason: None,
            }],
        },
        [
            "prunedRegistrations",
            "recoveredStagedPaths",
            "stagedPathOutcomes",
            "unrecoveredStagedPaths"
        ]
    );
    check!(
        WorktreePruneResult,
        WorktreePruneResult {
            cleanup_recovery: vec![cleanup_recovery],
            pruned_registrations: vec![],
            recovered_staged_paths: vec![],
            unrecovered_staged_paths: vec![],
            staged_path_outcomes: vec![],
        },
        [
            "cleanupRecovery",
            "prunedRegistrations",
            "recoveredStagedPaths",
            "stagedPathOutcomes",
            "unrecoveredStagedPaths"
        ]
    );
    check!(
        StagedPathOutcome,
        StagedPathOutcome {
            path: "/tmp/attention".into(),
            status: StagedPathStatus::RequiresAttention,
            reason: Some(StagedPathReason::StagedTreeDepth),
        },
        ["path", "reason", "status"]
    );
    check!(StagedPathReason, StagedPathReason::StagedTreeDepth, []);
    check!(StagedPathStatus, StagedPathStatus::Completed, []);
    check!(
        ConflictEditorHunk,
        ConflictEditorHunk { start_line: 0, end_line: 1 },
        ["endLine", "startLine"]
    );
    check!(
        ConflictEditor,
        ConflictEditor {
            content: vec![],
            hunks: vec![],
            ours_provenance: vec![],
            theirs_provenance: vec![],
        },
        ["content", "hunks", "oursProvenance", "theirsProvenance"]
    );
    check!(ConflictOutsideLine, ConflictOutsideLine::Common, []);
    check!(
        GraphPageRef,
        GraphPageRef {
            full_name: "refs/heads/main".into(),
            target_sha: "abc".into(),
            is_head: true
        },
        ["fullName", "isHead", "targetSha"]
    );
    check!(
        HistoryScrollAnchor,
        HistoryScrollAnchor { sha: "abc".into(), offset: 4 },
        ["offset", "sha"]
    );
    assert_eq!(
        WorktreeUnavailableReason::PermissionDenied.serialize(WireSerializer).unwrap(),
        WireValue::String("permissionDenied".into())
    );
    assert_eq!(
        WorktreeUnavailableReason::Missing.serialize(WireSerializer).unwrap(),
        WireValue::String("missing".into())
    );
    assert_eq!(
        WorktreeUnavailableReason::InvalidRepository.serialize(WireSerializer).unwrap(),
        WireValue::String("invalidRepository".into())
    );
    check!(
        BranchRemoteContainment,
        BranchRemoteContainment {
            name: "topic".into(),
            target_sha: "abc".into(),
            upstream: None,
            ahead: 1,
            behind: 2,
            contained_in_remotes: vec!["origin".into()]
        },
        ["ahead", "behind", "containedInRemotes", "name", "targetSha", "upstream"]
    );
    for encoding in [
        DiffEncoding::Utf8,
        DiffEncoding::Utf8Bom,
        DiffEncoding::Utf16Le,
        DiffEncoding::Utf16Be,
        DiffEncoding::Unknown,
    ] {
        check!(DiffEncoding, encoding, []);
    }
    check!(
        ProjectFileWrite,
        ProjectFileWrite { path: "a.txt".into(), content: "x".into(), preimage: None },
        ["content", "path", "preimage"]
    );
    check!(
        BundleHead,
        BundleHead { ref_name: "refs/heads/main".into(), oid: "abc".into() },
        ["oid", "refName"]
    );
    check!(
        BundleReport,
        BundleReport {
            file: "a.bundle".into(),
            heads: vec![BundleHead { ref_name: "refs/heads/main".into(), oid: "abc".into() }]
        },
        ["file", "heads"]
    );
    check!(
        BundleCreateRequest,
        BundleCreateRequest { file: "a.bundle".into(), revisions: vec!["HEAD".into()], all: false },
        ["all", "file", "revisions"]
    );
    check!(
        BundleFetchRequest,
        BundleFetchRequest { file: "a.bundle".into(), refspecs: vec!["+a:b".into()] },
        ["file", "refspecs"]
    );
    check!(
        SuggestionApplyRequest,
        SuggestionApplyRequest {
            path: "a.txt".into(),
            line_start: 1,
            line_end: 2,
            expected_head: "abc".into(),
            expected_lines: vec!["a".into()],
            replacement: vec!["b".into()]
        },
        ["expectedHead", "expectedLines", "lineEnd", "lineStart", "path", "replacement"]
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
        "GraphRefsPageRequest",
        "GraphRefsPage",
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
        HistorySearchRequest,
        HistorySearchRequest {
            mode: HistorySearchMode::Occurrences,
            pattern: "needle".into(),
            path: None
        }
    );
    check_input!(
        FetchRequest,
        FetchRequest {
            remote_name: "origin".into(),
            refspecs: vec![],
            prune: false,
            download_tags: false
        }
    );
    check_input!(
        CommitRequest,
        CommitRequest {
            message: "subject".into(),
            author: signature(),
            author_date: None,
            committer_date: None,
            no_verify: false,
        }
    );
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
        DeleteRemoteBranchRequest,
        DeleteRemoteBranchRequest {
            remote_name: "origin".into(),
            branch_name: "topic".into(),
            expected_remote_oid: Some("a".repeat(40))
        }
    );
    check_input!(
        PushRequest,
        PushRequest { remote_name: "origin".into(), branch_name: "main".into(), force: false }
    );
    check_input!(
        PushRefspecRequest,
        PushRefspecRequest {
            remote_name: "origin".into(),
            source_branch: "topic".into(),
            destination_branch: "main".into(),
            expected_remote_oid: None,
            no_verify: false,
        }
    );
    check_input!(
        BranchCreateRequest,
        BranchCreateRequest { branch_name: "topic".into(), start_point: "HEAD".into() }
    );
    check_input!(
        BranchDeleteRequest,
        BranchDeleteRequest { branch_name: "topic".into(), force: false, expected_tip_oid: None }
    );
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
    check_input!(
        ResetRequest,
        ResetRequest {
            branch_name: "topic".into(),
            target_oid: "a".repeat(40),
            target_expression: None,
            mode: ResetMode::Hard,
            expected_oid: None,
        }
    );
    check_input!(
        BranchRenameRequest,
        BranchRenameRequest { current_name: "old-topic".into(), new_name: "new-topic".into() }
    );
    check_input!(
        BranchUpstreamRequest,
        BranchUpstreamRequest {
            branch_name: "topic".into(),
            upstream_ref: "refs/remotes/origin/topic".into()
        }
    );
    check_input!(
        BranchFastForwardRequest,
        BranchFastForwardRequest {
            branch_name: "topic".into(),
            target: Some("main".into()),
            expected_tip_oid: Some("a".repeat(40)),
        }
    );
    check_input!(
        RevertRequest,
        RevertRequest { commit_oid: "d".repeat(40), mainline_parent_index: Some(1) }
    );
    check_input!(
        PatchApplyRequest,
        PatchApplyRequest { patch_text: "diff --git a/x b/x\n".into() }
    );
    check_input!(
        TagCreateRequest,
        TagCreateRequest {
            tag_name: "v1.0.0".into(),
            target_oid: "e".repeat(40),
            annotation: None,
            sign: false
        }
    );
    check_input!(
        WorktreeLockRequest,
        WorktreeLockRequest { worktree_path: "/tmp/worktree".into(), locked: true, reason: None }
    );
    check_input!(
        RefSetRequest,
        RefSetRequest {
            ref_name: "refs/heads/topic".into(),
            new_oid: "e".repeat(40),
            expected_old_oid: None,
            allow_protected: false
        }
    );
    check_input!(
        RefDeleteRequest,
        RefDeleteRequest {
            ref_name: "refs/heads/topic".into(),
            expected_old_oid: None,
            allow_protected: false
        }
    );
    check_input!(
        WorktreeRemoveWithBranchRequest,
        WorktreeRemoveWithBranchRequest {
            worktree_path: "/tmp/worktree".into(),
            branch_name: "topic".into()
        }
    );
    check_input!(
        BundleCreateRequest,
        BundleCreateRequest { file: "a.bundle".into(), revisions: vec![], all: false }
    );
    check_input!(
        BundleFetchRequest,
        BundleFetchRequest { file: "a.bundle".into(), refspecs: vec![] }
    );
    check_input!(
        SuggestionApplyRequest,
        SuggestionApplyRequest {
            path: "a.txt".into(),
            line_start: 1,
            line_end: 1,
            expected_head: "abc".into(),
            expected_lines: vec![],
            replacement: vec![]
        }
    );
    let declared_inputs: BTreeSet<_> =
        new_dtos.iter().copied().filter(|name| name.ends_with("Request")).collect();
    assert!(!declared_inputs.is_empty());
    assert!(inputs_checked.len() >= declared_inputs.len());
    assert_eq!(inputs_checked, declared_inputs);
}

#[test]
fn push_refspec_request_without_no_verify_defaults_to_false() {
    let request: PushRefspecRequest = serde_json::from_str(
        r#"{"remoteName":"origin","sourceBranch":"topic","destinationBranch":"main","expectedRemoteOid":null}"#,
    )
    .unwrap();
    assert!(!request.no_verify);
}
