# GitVane for iPhone

SwiftUI app for the Remote Companion. iOS 18 or newer, Swift 6, no packages.
Protocol: `crates/shared-types/src/companion.rs`, host: `crates/gitvane-core/src/companion.rs`.

| Target | Content |
|---|---|
| `GitVaneCompanion` | The app (`App/`, `Shared/`). Bundle id: `dev.gitvane.companion`. |
| `CompanionPreviewHost` | Debug only. The same views on made-up data (`PreviewHost/`). Never shipped. |
| `CompanionTests` | Unit tests, hosted by the preview host. |

Run from `companion/ios/`, with an installed simulator matching the destination:

```sh
xcodebuild -project GitVaneCompanion.xcodeproj -scheme CompanionPreviewHost \
  -destination 'platform=iOS Simulator,name=iPhone 17' -derivedDataPath .build -jobs 4 test
xcrun simctl launch <udid> dev.gitvane.companion.previewhost -screen run -link silent
```

`-screen`: `overview toolcall approval stale run repositories repository reviews review diff computers computer scan
confirm compare refused welcome unread lock checks failing log`. `-link`: `connected connecting silent unreachable busy failed
revoked`. `-world quiet` shows an empty overview.
`-settled YES` skips the 10 s of "Connecting" after a loss; `-fileRefusal <code>` refuses the diff;
`-diffWraps NO` scrolls long lines sideways.
`-decide YES` approves the first flow; `-refusal <code>` makes the computer refuse it.

All texts are in `Shared/Texts/Localizable.xcstrings`, the permission sentences in
`InfoPlist.xcstrings` beside it, both in English and German. A missing key fails the build; a missing
German text fails `tools/ci/structural_guards.py`.

## State

The app talks to the computer through the Rust client. Every build needs the library first: run
`make companion-ios-lib` in the repository root. Without it the build fails and names that command.
This also holds for the preview host and the tests, because the types of the boundary come from the
generated Swift file.

## Rust client boundary

`crates/companion-client` implements the protocol client. `crates/companion-client-ffi/src/lib.rs`
exports it through UniFFI as `CompanionClient`; `crates/companion-client-ffi/uniffi.toml` enables
Codable conformance. The project compiles the generated `dist/companion-ios/companion_client.swift`
and links the static library of the matching slice from the xcframework next to it. Neither is
committed. `Shared/Boundary/CompanionConnection.swift` is the interface the views use; `CompanionClient`
conforms to it, and the preview host and the tests use `FixtureConnection` instead.

## What `make companion-ios-lib` delivers

From the repository root, run `make companion-ios-lib` on a Mac with Xcode.
`COMPANION_IOS_PACKAGE` defaults to `companion-client-ffi`. Cargo and UniFFI run on the
build engine, only `xcodebuild -create-xcframework` runs on the Mac. In `dist/companion-ios`:

- `GitVaneCompanionClient.xcframework`: static libraries for `aarch64-apple-ios` and
  `aarch64-apple-ios-sim`, minimum iOS 18.0, with the C header and `module.modulemap` of UniFFI.
- `companion_client.swift`: the generated bindings, under this name for every crate name.
- `VERSION`: the commit, with `-dirty` when the tree had changes. `THIRD_PARTY_NOTICES.txt`: the licences.

The FFI crate supplies the `bindgen` feature and `uniffi-bindgen-swift` binary used by the build.
The engine compiles the static libraries with the Darwin headers shipped by Zig; it does not receive
an Apple SDK for this target.

## One waiting tool call

- The list is read with the overview every 10 s, and every 5 s while a run or a call is open. It is never
  stored on the phone. `companion_capability_missing` for the list is normal: the right is off by default.
- `HostModel.shows` compares `call_id` and `argument_sha256` with the list before and after Face ID.
- Invisible characters in the arguments are shown as `\uXXXX`. What the phone cuts is added to the number
  of hidden characters, which also stands in the question before "Allow once".

## Open in the protocol

- Nothing wakes the phone: approvals are seen when the app is open.
