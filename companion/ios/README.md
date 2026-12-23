# GitVane for iPhone

SwiftUI app for the Remote Companion. iOS 18 or newer, Swift 6, no packages.
Protocol: `crates/shared-types/src/companion.rs`, host: `crates/gitvane-core/src/companion.rs`.

| Target | Content |
|---|---|
| `GitVaneCompanion` | The app (`App/`, `Shared/`). Bundle id: `de.gitvane.companion`. |
| `CompanionPreviewHost` | Debug only. The same views on made-up data (`PreviewHost/`). Never shipped. |
| `CompanionTests` | Unit tests, hosted by the preview host. |

Run from `companion/ios/`, with an installed simulator matching the destination:

```sh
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

## Rust client boundary

`crates/companion-client` implements the protocol client.
`crates/companion-client-ffi/src/lib.rs` exports it through UniFFI as
`CompanionClient`, with pairing, connection state and address streams,
repository reads, runs, approvals, pending tool calls, reviews, actions and run
watching. Its constructor accepts a 32-byte phone key and `ComputerAddress`.
`crates/companion-client-ffi/uniffi.toml` enables Codable conformance.

`Shared/Boundary/CompanionConnection.swift` defines the interface the views use.
The app still uses the hand-written types in
`Shared/Boundary/CompanionTypes.swift`. Linking needs the framework and generated
Swift file in the Xcode project, replacement of those hand-written types, a
`CompanionConnection` conformance and an `open` closure that creates the client.
The Rust exports exist; the Swift integration is unfinished.

## What `make companion-ios-lib` delivers

From the repository root, run `make companion-ios-lib` on a Mac with Xcode.
`COMPANION_IOS_PACKAGE` defaults to `companion-client-ffi`. Cargo and UniFFI run on the
build engine, only `xcodebuild -create-xcframework` runs on the Mac. In `dist/companion-ios`:

- `GitVaneCompanionClient.xcframework`: static libraries for `aarch64-apple-ios` and
  `aarch64-apple-ios-sim`, minimum iOS 18.0, with the C header and `module.modulemap` of UniFFI.
- `companion_client.swift`: the generated bindings, under this name for every crate name.
- `VERSION`: the commit, with `-dirty` when the tree had changes. `THIRD_PARTY_NOTICES.txt`: the licences.

The FFI crate supplies the `bindgen` feature and `uniffi-bindgen-swift` binary
used by the build. Swift compatibility still needs to be checked when linking.

The engine compiles the static libraries with the Darwin headers shipped by Zig;
it does not receive an Apple SDK for this target. Building the framework and
linking the app still need to be verified on a Mac.

## One waiting tool call

- The list is read with the overview every 10 s, and every 5 s while a run or a call is open. It is never
  stored on the phone. `companion_capability_missing` for the list is normal: the right is off by default.
- `HostModel.shows` compares `call_id` and `argument_sha256` with the list before and after Face ID.
- Invisible characters in the arguments are shown as `\uXXXX`. What the phone cuts is added to the number
  of hidden characters, which also stands in the question before "Allow once".

## Open in the protocol

- Nothing wakes the phone: approvals are seen when the app is open.
