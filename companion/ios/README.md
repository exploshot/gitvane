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

`-screen`: `overview approval stale run repositories repository reviews review computers computer scan
confirm compare refused welcome lock`. `-link`: `connected connecting silent unreachable busy failed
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
    pub fn suspend(&self);
    pub fn resume(&self);
    pub fn close(&self);

    pub async fn repositories(&self) -> Result<Vec<CompanionRepository>, CompanionError>;
    pub async fn status(&self, repository: String) -> Result<CompanionStatus, CompanionError>;
    pub async fn worktrees(&self, repository: String) -> Result<Vec<CompanionWorktree>, CompanionError>;
    pub async fn runs(&self, repository: String) -> Result<Vec<CompanionRun>, CompanionError>;
    pub async fn approvals(&self) -> Result<Vec<CompanionApproval>, CompanionError>;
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
#[derive(uniffi::Enum)]
pub enum ConnectionState { Connecting, Connected, Silent, Unreachable, Busy, HostFailed, NotPaired }
#[derive(uniffi::Enum)]
pub enum RunEvent { Run(CompanionRun), Step(CompanionRunStep), LiveOutput { text: String }, Output { text: String } }
#[derive(uniffi::Error)]
pub enum CompanionError {
    Refused { code: String }, NotPaired, NotConnected, Unanswered,
    RequestTooLarge, MalformedReply, InvalidKey, InvalidAddress,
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
  code 2, dial later. `HostFailed`: close code 3, an internal error of the computer, dial later.
  `NotPaired`: close code 1; the library stops dialling. The app never forgets a computer by itself.
- Requests never wait for a connection: without one they give `NotConnected`. Reads that lose their
  connection give `Unanswered`.
- `act` sends once and never again. `NotConnected` only if no byte was sent; `Unanswered` if the answer
  is missing after sending.
- `next_run_event` gives `None` when the host ends the stream and after `end_watch`, also to a caller
  that waits already: Swift does not cancel Rust futures.
- `Refused.code` is the code of the host, unchanged.

The other records and enums are those of `Shared/Boundary/CompanionTypes.swift`, which mirror
`companion.rs` with these differences: ids as hex `String`, `usize` as `u64`, sets as `Vec`,
`CompanionReview.updated_at` as `updated_at_seconds` (it is in seconds, all others in milliseconds),
`CompanionActionRecord` without `device`, `fingerprint` and `name`, and `FlowExecutionState`,
`PrQueryState`, `PrReviewDecision`, `DiffFileStatus` as `ApprovalState` (the three waiting states;
any other is `MalformedReply`), `ReviewState`, `ReviewDecision`, `FileChange`.
`uniffi.toml` needs `generate_codable_conformance = true`: the app stores the last known state.

To link it: add the framework and the generated Swift file, delete `CompanionTypes.swift`, write
`extension CompanionClient: CompanionConnection {}`, and pass
`open: { try CompanionClient(phoneKey: $0, address: $1) }`.

## What `make companion-ios-lib` has to deliver

Later step, on a build server with the iPhone SDK, not on a desk:

- `dist/companion-ios/GitVaneCompanionClient.xcframework`: static libraries for `aarch64-apple-ios` and
  `aarch64-apple-ios-sim`, minimum iOS 18.0, with the C header and `module.modulemap` of UniFFI.
- `dist/companion-ios/companion_client.swift`: the generated bindings, Swift 6 language mode without
  warnings (the project treats them as errors).
- Both from one build, with the commit in `dist/companion-ios/VERSION`.
- A check that the exported names equal the list above, and the licence texts of the linked crates.

## Next: one waiting tool call (NGG-4355)

Not built: the fields are not final, and a computer without it refuses the request. Plan:

- Boundary: `pending_tool_calls()`, action `DecideToolCall { call_id, argument_sha256, approve }`, right
  `decideToolCalls`. Off by default, so a `companion_capability_missing` for the list is normal and shown
  only as a right, not as an error.
- Overview: first section, "Agents ask for permission", before the approvals, counted in the badge.
  Card: tool, repository, run title, time left until the answer is no. A tap opens the call.
- Call: the arguments in full as plain monospaced text, a warning when the computer shortened them, the
  time left, and "Refuse" and "Allow this call once". Both ask for Face ID.
- Run detail: the same card above the output while the run waits.
- The decision carries `call_id` and `argument_sha256` of the card that was on screen. If either is gone
  or changed, or the time is over, the app does not send (`HostModel.shows`).
- The list is read every 2 s while one of these screens is open, the overview otherwise every 10 s.

## Open in the protocol

- No request tells the phone its present rights. The app shows the rights of the pairing answer and what
  later actions showed, with their date. A request `device` with `host` and `capabilities` would fix it.
- The addresses in the pairing code go stale when the computer gets a new one. Without a relay the phone
  then has to be paired again, unless the library finds the computer by itself.
- Nothing wakes the phone: approvals are seen when the app is open.
