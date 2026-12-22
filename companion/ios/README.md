# GitVane for iPhone

SwiftUI app of the Remote Companion (NGG-315, NGG-317). iOS 18 or newer, Swift 6, no packages.
Protocol: `crates/shared-types/src/companion.rs`, host: `crates/gitvane-core/src/companion.rs`.

| Target | Content |
|---|---|
| `GitVaneCompanion` | The app (`App/`, `Shared/`). Bundle id `de.gitvane.companion` is a proposal. |
| `CompanionPreviewHost` | Debug only. The same views on made-up data (`PreviewHost/`). Never shipped. |
| `CompanionTests` | Unit tests, hosted by the preview host. |

```bash
xcodebuild -project GitVaneCompanion.xcodeproj -scheme CompanionPreviewHost \
  -destination 'platform=iOS Simulator,name=iPhone 17' -derivedDataPath .build -jobs 4 test
xcrun simctl launch <udid> de.gitvane.companion.previewhost -screen run -link silent
```

`-screen`: `overview toolcall approval stale run repositories repository reviews review computers computer scan
confirm compare refused welcome unread lock`. `-link`: `connected connecting silent unreachable busy failed
revoked missing`. `-world quiet` shows an empty overview.
`-decide YES` approves the first flow; `-refusal <code>` makes the computer refuse it.

All texts are in `Shared/Texts/Localizable.xcstrings`. A missing key fails the build.

## State

The Rust library is not linked yet. `App/GitVaneCompanionApp.swift` passes `open: nil`, so the app says
that it is not connected and pairing is off.

## What `crates/companion-client` has to export

`Shared/Boundary/CompanionConnection.swift` is the boundary. One object is one computer. With UniFFI
proc macros (records and enums as `uniffi::Record` / `uniffi::Enum`, async on the tokio runtime):

```rust
#[derive(uniffi::Object)]
pub struct CompanionClient { /* .. */ }

#[uniffi::export(async_runtime = "tokio")]
impl CompanionClient {
    #[uniffi::constructor]
    pub fn new(phone_key: Vec<u8>, address: ComputerAddress) -> Result<Arc<Self>, CompanionError>;

    pub async fn pair(&self, secret: String, phone_name: String) -> Result<(), CompanionError>;
    pub async fn pairing_answer(&self) -> Result<PairedComputer, CompanionError>;

    pub fn start(&self);
    pub async fn next_state(&self) -> Option<ConnectionState>;
    pub async fn next_address(&self) -> Option<CompanionDeviceInfo>;
    pub fn suspend(&self);
    pub fn resume(&self);
    pub fn close(&self);

    pub async fn repositories(&self) -> Result<Vec<CompanionRepository>, CompanionError>;
    pub async fn status(&self, repository: String) -> Result<CompanionStatus, CompanionError>;
    pub async fn worktrees(&self, repository: String) -> Result<Vec<CompanionWorktree>, CompanionError>;
    pub async fn runs(&self, repository: String) -> Result<Vec<CompanionRun>, CompanionError>;
    pub async fn approvals(&self) -> Result<Vec<CompanionApproval>, CompanionError>;
    pub async fn pending_tool_calls(&self) -> Result<Vec<CompanionToolCall>, CompanionError>;
    pub async fn reviews(&self, repository: String) -> Result<Vec<CompanionReview>, CompanionError>;
    pub async fn review_summary(&self, repository: String, number: u64) -> Result<CompanionReviewSummary, CompanionError>;
    pub async fn actions(&self) -> Result<Vec<CompanionActionRecord>, CompanionError>;
    pub async fn act(&self, sequence: u64, action: CompanionAction) -> Result<(), CompanionError>;

    pub async fn watch_run(&self, run_id: String) -> Result<u64, CompanionError>;
    pub async fn next_run_event(&self, watch: u64) -> Result<Option<RunEvent>, CompanionError>;
    pub fn end_watch(&self, watch: u64);
}

#[derive(uniffi::Record)]
pub struct ComputerAddress { pub node: String, pub relay: Option<String>, pub addresses: Vec<String> }
#[derive(uniffi::Record)]
pub struct PairedComputer { pub host: String, pub capabilities: Vec<CompanionCapability> }
#[derive(uniffi::Record)]
pub struct CompanionDeviceInfo {
    pub host: String, pub capabilities: Vec<CompanionCapability>,
    pub relay: Option<String>, pub addresses: Vec<String>,
}
#[derive(uniffi::Enum)]
pub enum ConnectionState { Connecting, Connected, Silent, Unreachable, Busy, HostFailed, NotPaired }
#[derive(uniffi::Enum)]
pub enum RunEvent { Run(CompanionRun), Step(CompanionRunStep), LiveOutput { text: String }, Output { text: String } }
#[derive(uniffi::Error)]
pub enum CompanionError {
    Refused { code: String }, NotPaired, NotConnected, Unanswered,
    RequestTooLarge, MalformedReply, InvalidKey, InvalidAddress, WrongComputer,
}
```

Rules the Swift side relies on:

- `phone_key` is the 32-byte ed25519 seed. The app makes it, and keeps it in the keychain. The library
  never stores or logs it, nor the pairing secret. The remote id must equal `address.node`.
- `pair` dials and returns on `waiting`; `pairing_answer` returns on `paired`. `close` ends both. The
  same object is used afterwards: `start` keeps the open connection.
- `start` connects and reconnects until `close`. Before it nothing is dialled except by `pair`. `start`,
  `suspend`, `resume`, `close` and `end_watch` return at once and may be called twice.
- `next_state` first gives the present state, then each change, and `None` after `close`. `Silent`: a
  live connection stopped answering the keep-alive (5 s). `Unreachable`: dialling failed. `Busy`: close
  code 2, dial later. `HostFailed`: close code 3 or a refused connect check, an error of the
  computer, dial later. `NotPaired`: close code 1; the library stops dialling. The app never forgets a computer by itself.
- Requests never wait for a connection: without one they give `NotConnected`. Reads that lose their
  connection give `Unanswered`. A node id mismatch on dial, including during `pair`, gives
  `WrongComputer`, not `Unanswered`: the address answered as a different computer.
- `act` sends once and never again. `NotConnected` only if no byte was sent; `Unanswered` if the answer
  is missing after sending.
- `next_run_event` gives `None` when the host ends the stream and after `end_watch`, also to a caller
  that waits already: Swift does not cancel Rust futures.
- A connect is admitted by a plain, always-supported request; `Connected` is reported then. `Device`
  follows on the same connection. An older computer refuses it with `companion_malformed_request` and
  the session stays, without an address. Any other failure of `Device` ends the session with its own
  state. `next_address` behaves like `next_state`: it blocks until the first answer to `Device`, then
  gives the newest `CompanionDeviceInfo` when a later connect brings a change, and `None` after
  `close`. The library dials the newest address on its next reconnect; the app stores it with the
  computer, so the next start of the app dials it too. A missing relay or an empty address list
  keeps the stored one. The node id never changes: the remote id must stay equal to `address.node`,
  so losing every address still needs a new pairing code.
- `Refused.code` is the code of the host, unchanged.
- `pending_tool_calls` gives `argument_sha256`, `arguments` and `hidden_characters` unchanged: the app sends
  the hash back as it came. `CompanionToolCall.tool` is the wire name (`commit_proposal`).

The other records and enums are those of `Shared/Boundary/CompanionTypes.swift`, which mirror
`companion.rs` with these differences: ids as hex `String`, `usize` as `u64`, sets as `Vec`,
`CompanionReview.updated_at` as `updated_at_seconds` (it is in seconds, all others in milliseconds),
`CompanionActionRecord` without `device`, `fingerprint` and `name`, and `FlowExecutionState`,
`PrQueryState`, `PrReviewDecision`, `DiffFileStatus` as `ApprovalState` (the three waiting states;
any other is `MalformedReply`), `ReviewState`, `ReviewDecision`, `FileChange`. `CompanionDeviceInfo` is
new on both sides: it mirrors `shared_types::companion::CompanionDeviceInfo`, the reply to a `Device`
request any paired phone may send, revealing only that phone's own capabilities.
`uniffi.toml` needs `generate_codable_conformance = true`: the app stores the last known state.

To link it: add the framework and the generated Swift file, delete `CompanionTypes.swift`, write
`extension CompanionClient: CompanionConnection {}`, and pass
`open: { try CompanionClient(phoneKey: $0, address: $1) }`.

## What `make companion-ios-lib` delivers

`make companion-ios-lib COMPANION_IOS_PACKAGE=<crate>`, on a Mac with Xcode. Cargo and UniFFI run on the
build engine, only `xcodebuild -create-xcframework` runs on the Mac. In `dist/companion-ios`:

- `GitVaneCompanionClient.xcframework`: static libraries for `aarch64-apple-ios` and
  `aarch64-apple-ios-sim`, minimum iOS 18.0, with the C header and `module.modulemap` of UniFFI.
- `companion_client.swift`: the generated bindings, under this name for every crate name.
- `VERSION`: the commit, with `-dirty` when the tree had changes. `THIRD_PARTY_NOTICES.txt`: the licences.

The crate needs `uniffi`, a feature `bindgen = ["uniffi/cli"]` and a binary `uniffi-bindgen-swift` with
`required-features = ["bindgen"]` that calls `uniffi::uniffi_bindgen_swift()`. `crate-type` is not needed.
That the exported names fit is checked by the compiler, at `extension CompanionClient: CompanionConnection {}`.

No Apple SDK leaves the Mac: the Xcode licence allows its SDKs on Apple computers only. A static library
is not linked, and the C code of `ring` compiles with the open Darwin headers that Zig ships.

State: no run has finished yet. Seen on the engine: `ring`, `blake3` and `netwatch` compile for the iPhone.
Not seen: the simulator target, the bindings, the framework, and a Swift build against them.

## One waiting tool call (NGG-4355)

- The list is read with the overview every 10 s, and every 5 s while a run or a call is open. It is never
  stored on the phone. `companion_capability_missing` for the list is normal: the right is off by default.
- `HostModel.shows` compares `call_id` and `argument_sha256` with the list before and after Face ID.
- Invisible characters in the arguments are shown as `\uXXXX`. What the phone cuts is added to the number
  of hidden characters, which also stands in the question before "Allow once".

## Open in the protocol

- Nothing wakes the phone: approvals are seen when the app is open.
