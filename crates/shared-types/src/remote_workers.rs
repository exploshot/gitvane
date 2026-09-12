use crate::remote_leases::{is_valid_text, RemoteLeaseId, LEASE_ID_LENGTH, MAX_LABEL_BYTES};
use crate::remote_protocol::{
    JsonRpcVersion, RemoteGrantId, RemoteIncarnationId, RemoteSessionId, RequestId, RpcMethod,
    RpcOperation, RpcRequest, RpcSuccess, MAX_IDENTIFIER_BYTES, REMOTE_PROTOCOL_VERSION,
};
use serde::de::{IgnoredAny, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use shared_errors::{Error, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

pub const MAX_WORKER_PROFILES: usize = 32;
pub const MAX_WORKER_PROFILE_ID_BYTES: usize = 64;
pub const MAX_WORKER_TASK_INPUT_BYTES: usize = 256 * 1024;
pub const MAX_WORKER_OUTPUT_CHUNK_BYTES: usize = 16 * 1024;
pub const MAX_WORKER_SIGNAL: u8 = 64;
pub const MAX_ACTIVE_WORKER_OUTPUTS_PER_SESSION: usize = 4;
// serde_json escapes control characters as `\uXXXX`; chunk text is lossless
// output, so budget six bytes per byte; see NGG-243.
pub const WORKER_OUTPUT_JSON_ESCAPE_FACTOR: usize = 6;
const WORKER_OUTPUT_FRAME_IDENTIFIER_COUNT: usize = 3;
const WORKER_OUTPUT_FRAME_JSON_SCAFFOLD_BYTES: usize = 512;
pub const MAX_WORKER_OUTPUT_FRAME_BYTES: usize = MAX_WORKER_OUTPUT_CHUNK_BYTES
    * WORKER_OUTPUT_JSON_ESCAPE_FACTOR
    + WORKER_OUTPUT_FRAME_IDENTIFIER_COUNT * MAX_IDENTIFIER_BYTES
    + LEASE_ID_LENGTH
    + WORKER_OUTPUT_FRAME_JSON_SCAFFOLD_BYTES;

pub const INVALID_WORKER_CONTROL: &str = "invalid remote worker control data";
pub const INVALID_WORKER_OUTPUT: &str = "invalid remote worker output frame";
pub const WORKER_OUTPUT_FOREIGN_SESSION: &str = "worker output belongs to another remote session";
pub const WORKER_OUTPUT_OUT_OF_ORDER: &str = "worker output sequence is stale or discontinuous";
pub const WORKER_OUTPUT_UNREGISTERED_LEASE: &str =
    "worker output names a lease without a live launch acknowledgement";
pub const WORKER_OUTPUT_FOREIGN_GRANT: &str =
    "worker output claims a grant its lease was not launched under";
pub const WORKER_LAUNCH_NOT_ACKNOWLEDGED: &str =
    "worker output registration requires a matching launch acknowledgement";
pub const WORKER_LEASE_ALREADY_REGISTERED: &str = "worker lease is already registered for output";
pub const WORKER_OUTPUT_CAPACITY: &str = "worker output stream capacity exhausted";

// RequestId is never zero on the wire, so zero marks a registered lease
// that has not yet produced a frame; see NGG-243.
const REGISTERED_SEQUENCE: u64 = 0;
const MIN_WORKER_SIGNAL: u8 = 1;
const PROFILE_ID_SEPARATOR: u8 = b'-';
const INPUT_WHITESPACE_CONTROLS: [char; 3] = ['\t', '\n', '\r'];
const MAX_COUNTER_DIGITS: usize = 20;

fn refusal(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct WorkerProfileId(String);
impl WorkerProfileId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl TryFrom<String> for WorkerProfileId {
    type Error = Error;
    fn try_from(value: String) -> Result<Self> {
        if !(1..=MAX_WORKER_PROFILE_ID_BYTES).contains(&value.len())
            || value.starts_with(char::from(PROFILE_ID_SEPARATOR))
            || !value.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == PROFILE_ID_SEPARATOR
            })
        {
            return Err(refusal(INVALID_WORKER_CONTROL));
        }
        Ok(Self(value))
    }
}
impl From<WorkerProfileId> for String {
    fn from(value: WorkerProfileId) -> Self {
        value.0
    }
}

macro_rules! worker_label {
    ($name:ident) => {
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);
        impl $name {
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }
        impl TryFrom<String> for $name {
            type Error = Error;
            fn try_from(value: String) -> Result<Self> {
                if !is_valid_text(&value, MAX_LABEL_BYTES) {
                    return Err(refusal(INVALID_WORKER_CONTROL));
                }
                Ok(Self(value))
            }
        }
        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.0
            }
        }
    };
}

worker_label!(WorkerTaskId);
worker_label!(WorkerProfileLabel);

// Delivered only on the child's stdin; never argv, env or a path. Only
// escape-cheap controls are allowed so a full input fits MAX_REQUEST_BYTES.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct WorkerTaskInput(String);
impl WorkerTaskInput {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl TryFrom<String> for WorkerTaskInput {
    type Error = Error;
    fn try_from(value: String) -> Result<Self> {
        if value.trim().is_empty()
            || value.len() > MAX_WORKER_TASK_INPUT_BYTES
            || value.chars().any(|c| c.is_control() && !INPUT_WHITESPACE_CONTROLS.contains(&c))
        {
            return Err(refusal(INVALID_WORKER_CONTROL));
        }
        Ok(Self(value))
    }
}
impl Serialize for WorkerTaskInput {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerProfile {
    pub profile_id: WorkerProfileId,
    pub label: WorkerProfileLabel,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerProfileList(Vec<WorkerProfile>);
impl WorkerProfileList {
    pub fn profiles(&self) -> &[WorkerProfile] {
        &self.0
    }
}
impl TryFrom<Vec<WorkerProfile>> for WorkerProfileList {
    type Error = Error;
    fn try_from(profiles: Vec<WorkerProfile>) -> Result<Self> {
        if profiles.len() > MAX_WORKER_PROFILES || !has_unique_ids(&profiles) {
            return Err(refusal(INVALID_WORKER_CONTROL));
        }
        Ok(Self(profiles))
    }
}
fn has_unique_ids(profiles: &[WorkerProfile]) -> bool {
    let mut ids = BTreeSet::new();
    profiles.iter().all(|profile| ids.insert(&profile.profile_id))
}
impl From<WorkerProfileList> for Vec<WorkerProfile> {
    fn from(value: WorkerProfileList) -> Self {
        value.0
    }
}
impl Serialize for WorkerProfileList {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}
struct BoundedProfiles;
impl<'de> Visitor<'de> for BoundedProfiles {
    type Value = Vec<WorkerProfile>;
    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "at most {MAX_WORKER_PROFILES} worker profiles")
    }
    fn visit_seq<A: SeqAccess<'de>>(
        self,
        mut sequence: A,
    ) -> std::result::Result<Self::Value, A::Error> {
        let mut profiles = Vec::new();
        while profiles.len() < MAX_WORKER_PROFILES {
            match sequence.next_element()? {
                Some(profile) => profiles.push(profile),
                None => return Ok(profiles),
            }
        }
        if sequence.next_element::<IgnoredAny>()?.is_some() {
            return Err(serde::de::Error::custom(INVALID_WORKER_CONTROL));
        }
        Ok(profiles)
    }
}
impl<'de> Deserialize<'de> for WorkerProfileList {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let profiles = deserializer.deserialize_seq(BoundedProfiles)?;
        Self::try_from(profiles).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum WorkerControlOperation {
    ListProfiles {},
    Launch {
        #[serde(rename = "profileId")]
        profile_id: WorkerProfileId,
        #[serde(rename = "taskId")]
        task_id: WorkerTaskId,
        input: WorkerTaskInput,
    },
}
impl RpcOperation for WorkerControlOperation {
    fn method(&self) -> RpcMethod {
        RpcMethod::RepositoryWorkerControl
    }
    fn worker_control(&self) -> Option<&WorkerControlOperation> {
        Some(self)
    }
    fn worker_control_result<'a>(
        &self,
        result: &'a dyn std::any::Any,
    ) -> Option<&'a WorkerControlResult> {
        result.downcast_ref()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum WorkerControlResult {
    ProfilesListed {
        profiles: WorkerProfileList,
    },
    Launched {
        #[serde(rename = "profileId")]
        profile_id: WorkerProfileId,
        #[serde(rename = "taskId")]
        task_id: WorkerTaskId,
        #[serde(rename = "leaseId")]
        lease_id: RemoteLeaseId,
    },
}
impl WorkerControlResult {
    pub fn matches(&self, operation: &WorkerControlOperation) -> bool {
        match (self, operation) {
            (Self::ProfilesListed { .. }, WorkerControlOperation::ListProfiles {}) => true,
            (
                Self::Launched { profile_id, task_id, .. },
                WorkerControlOperation::Launch {
                    profile_id: requested_profile,
                    task_id: requested_task,
                    ..
                },
            ) => profile_id == requested_profile && task_id == requested_task,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkerStream {
    Stdout,
    Stderr,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct WorkerOutputText(String);
impl WorkerOutputText {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl TryFrom<String> for WorkerOutputText {
    type Error = Error;
    fn try_from(value: String) -> Result<Self> {
        if value.is_empty() || value.len() > MAX_WORKER_OUTPUT_CHUNK_BYTES {
            return Err(refusal(INVALID_WORKER_OUTPUT));
        }
        Ok(Self(value))
    }
}
impl Serialize for WorkerOutputText {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct WorkerDroppedBytes(u64);
impl WorkerDroppedBytes {
    pub fn new(value: u64) -> Result<Self> {
        if value == 0 {
            return Err(refusal(INVALID_WORKER_OUTPUT));
        }
        Ok(Self(value))
    }
    pub fn value(self) -> u64 {
        self.0
    }
}
impl TryFrom<String> for WorkerDroppedBytes {
    type Error = Error;
    fn try_from(value: String) -> Result<Self> {
        if value.is_empty()
            || value.len() > MAX_COUNTER_DIGITS
            || value.starts_with('0')
            || !value.bytes().all(|byte| byte.is_ascii_digit())
        {
            return Err(refusal(INVALID_WORKER_OUTPUT));
        }
        Self::new(value.parse().map_err(|_| refusal(INVALID_WORKER_OUTPUT))?)
    }
}
impl From<WorkerDroppedBytes> for String {
    fn from(value: WorkerDroppedBytes) -> Self {
        value.0.to_string()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u8", into = "u8")]
pub struct WorkerSignal(u8);
impl WorkerSignal {
    pub fn value(self) -> u8 {
        self.0
    }
}
impl TryFrom<u8> for WorkerSignal {
    type Error = Error;
    fn try_from(value: u8) -> Result<Self> {
        if !(MIN_WORKER_SIGNAL..=MAX_WORKER_SIGNAL).contains(&value) {
            return Err(refusal(INVALID_WORKER_OUTPUT));
        }
        Ok(Self(value))
    }
}
impl From<WorkerSignal> for u8 {
    fn from(value: WorkerSignal) -> Self {
        value.0
    }
}

// Finished is emitted only after the child's process group has drained and
// its lease entry is gone, so a re-list is immediately current; see NGG-243.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum WorkerOutcome {
    Exited { code: u8 },
    Signaled { signal: WorkerSignal },
    Fenced {},
    LaunchFailed {},
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum WorkerOutputUpdate {
    Chunk {
        stream: WorkerStream,
        text: WorkerOutputText,
    },
    Truncated {
        #[serde(rename = "droppedBytes")]
        dropped_bytes: WorkerDroppedBytes,
    },
    Finished {
        outcome: WorkerOutcome,
    },
}
impl WorkerOutputUpdate {
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Finished { .. })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WorkerOutputMethod {
    #[serde(rename = "worker.output")]
    WorkerOutput,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", try_from = "WorkerOutputFrameWire")]
pub struct WorkerOutputFrame {
    jsonrpc: JsonRpcVersion,
    protocol_version: u16,
    method: WorkerOutputMethod,
    session_id: RemoteSessionId,
    incarnation: RemoteIncarnationId,
    grant_id: RemoteGrantId,
    lease_id: RemoteLeaseId,
    sequence: RequestId,
    update: WorkerOutputUpdate,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WorkerOutputFrameWire {
    jsonrpc: JsonRpcVersion,
    protocol_version: u16,
    method: WorkerOutputMethod,
    session_id: RemoteSessionId,
    incarnation: RemoteIncarnationId,
    grant_id: RemoteGrantId,
    lease_id: RemoteLeaseId,
    sequence: RequestId,
    update: WorkerOutputUpdate,
}
impl TryFrom<WorkerOutputFrameWire> for WorkerOutputFrame {
    type Error = Error;
    fn try_from(value: WorkerOutputFrameWire) -> Result<Self> {
        if value.protocol_version != REMOTE_PROTOCOL_VERSION {
            return Err(refusal(INVALID_WORKER_OUTPUT));
        }
        Ok(Self {
            jsonrpc: value.jsonrpc,
            protocol_version: value.protocol_version,
            method: value.method,
            session_id: value.session_id,
            incarnation: value.incarnation,
            grant_id: value.grant_id,
            lease_id: value.lease_id,
            sequence: value.sequence,
            update: value.update,
        })
    }
}
impl WorkerOutputFrame {
    pub fn new(
        session_id: RemoteSessionId,
        incarnation: RemoteIncarnationId,
        grant_id: RemoteGrantId,
        lease_id: RemoteLeaseId,
        sequence: RequestId,
        update: WorkerOutputUpdate,
    ) -> Self {
        Self {
            jsonrpc: JsonRpcVersion::V2,
            protocol_version: REMOTE_PROTOCOL_VERSION,
            method: WorkerOutputMethod::WorkerOutput,
            session_id,
            incarnation,
            grant_id,
            lease_id,
            sequence,
            update,
        }
    }
    pub fn session_id(&self) -> &RemoteSessionId {
        &self.session_id
    }
    pub fn incarnation(&self) -> &RemoteIncarnationId {
        &self.incarnation
    }
    pub fn grant_id(&self) -> &RemoteGrantId {
        &self.grant_id
    }
    pub fn lease_id(&self) -> &RemoteLeaseId {
        &self.lease_id
    }
    pub fn sequence(&self) -> RequestId {
        self.sequence
    }
    pub fn update(&self) -> &WorkerOutputUpdate {
        &self.update
    }
    pub fn encode(&self) -> Result<Vec<u8>> {
        let bytes = serde_json::to_vec(self).map_err(|_| refusal(INVALID_WORKER_OUTPUT))?;
        if bytes.len() > MAX_WORKER_OUTPUT_FRAME_BYTES {
            return Err(refusal(INVALID_WORKER_OUTPUT));
        }
        Ok(bytes)
    }
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > MAX_WORKER_OUTPUT_FRAME_BYTES {
            return Err(refusal(INVALID_WORKER_OUTPUT));
        }
        serde_json::from_slice(bytes).map_err(|_| refusal(INVALID_WORKER_OUTPUT))
    }
}

#[derive(Debug)]
struct RegisteredOutput {
    grant_id: RemoteGrantId,
    last_sequence: u64,
}

// The daemon replies Launched before the lease's first frame; the drive loop
// registers that reply before reading the next message; see NGG-243.
#[derive(Debug)]
pub struct WorkerOutputOrder {
    session_id: RemoteSessionId,
    incarnation: RemoteIncarnationId,
    registered: BTreeMap<RemoteLeaseId, RegisteredOutput>,
}
impl WorkerOutputOrder {
    pub fn new(session_id: RemoteSessionId, incarnation: RemoteIncarnationId) -> Self {
        Self { session_id, incarnation, registered: BTreeMap::new() }
    }

    pub fn register(
        &mut self,
        request: &RpcRequest<WorkerControlOperation>,
        acknowledgement: &RpcSuccess<WorkerControlResult>,
    ) -> Result<RemoteLeaseId> {
        if request.session_id != self.session_id || request.incarnation != self.incarnation {
            return Err(refusal(WORKER_OUTPUT_FOREIGN_SESSION));
        }
        let lease_id = match &acknowledgement.result {
            WorkerControlResult::Launched { lease_id, .. }
                if request.method == RpcMethod::RepositoryWorkerControl
                    && acknowledgement.session_id == request.session_id
                    && acknowledgement.incarnation == request.incarnation
                    && acknowledgement.id == request.id
                    && acknowledgement.grant_id == request.grant_id
                    && acknowledgement.result.matches(&request.params) =>
            {
                lease_id
            }
            _ => return Err(refusal(WORKER_LAUNCH_NOT_ACKNOWLEDGED)),
        };
        if self.registered.contains_key(lease_id) {
            return Err(refusal(WORKER_LEASE_ALREADY_REGISTERED));
        }
        if self.registered.len() >= MAX_ACTIVE_WORKER_OUTPUTS_PER_SESSION {
            return Err(refusal(WORKER_OUTPUT_CAPACITY));
        }
        let registration = RegisteredOutput {
            grant_id: request.grant_id.clone(),
            last_sequence: REGISTERED_SEQUENCE,
        };
        self.registered.insert(lease_id.clone(), registration);
        Ok(lease_id.clone())
    }

    pub fn accept(&mut self, frame: &WorkerOutputFrame) -> Result<()> {
        if frame.session_id() != &self.session_id || frame.incarnation() != &self.incarnation {
            return Err(refusal(WORKER_OUTPUT_FOREIGN_SESSION));
        }
        let lease = frame.lease_id();
        let registration = self
            .registered
            .get_mut(lease)
            .ok_or_else(|| refusal(WORKER_OUTPUT_UNREGISTERED_LEASE))?;
        if frame.grant_id() != &registration.grant_id {
            return Err(refusal(WORKER_OUTPUT_FOREIGN_GRANT));
        }
        let sequence = frame.sequence().value();
        if registration.last_sequence.checked_add(1) != Some(sequence) {
            return Err(refusal(WORKER_OUTPUT_OUT_OF_ORDER));
        }
        registration.last_sequence = sequence;
        if frame.update().is_terminal() {
            self.registered.remove(lease);
        }
        Ok(())
    }

    pub fn active_len(&self) -> usize {
        self.registered.len()
    }
}
