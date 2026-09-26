# Desktop bundles

Targets (NGG-38): macOS `aarch64-apple-darwin` and `x86_64-apple-darwin` (`.app`, `.dmg`),
Linux `x86_64-unknown-linux-gnu` and `aarch64-unknown-linux-gnu` (AppImage, `.deb`).
No Windows.

## Local

Run `make tauri-bundle TAURI_BUNDLE_TARGET=<target>` on a clean tree and a configured
Dagger engine; macOS targets also need `MACOS_SDK=<MacOSX.sdk path>`. The build takes
the gate lock. Output is `dist/tauri-bundles/<target>/` with `source-revision.txt`; a
failed export preserves the previous output.

- Linux (`Ci.tauriLinuxBundle`): builds the `.deb` and AppImage natively for the target,
  writes `SHA256SUMS`, installs the `.deb` in clean `debian:bookworm` and launches both
  under `xvfb-run` through `tools/ci/desktop_smoke.py`.
- macOS (`Ci.tauriMacosBundle`): cross-builds the executable and assembles an unsigned
  `.app` with `tools/ci/macos_app_bundle.py`. Signing, the launch smoke and the `.dmg`
  run on a Mac with `tools/ci/macos_package.sh <bundle-dir> <output-dir> <target>
  <daemon-bundle>`. The arm64 daemon bundle is verified and placed under
  `Contents/Resources/daemon-bundles/aarch64-apple-darwin` before app signing.

The smoke has no `--version` flag to call: it launches the app twice with an isolated
`HOME` and passes when the app creates `<app_data_dir>/state.sqlite3` and stays running.

## CI

`.github/workflows/desktop-bundles.yml` runs on `workflow_dispatch` and on `v*` tags.
Each target uploads a `gitvane-<target>` workflow artifact. Without secrets, macOS
bundles are ad-hoc signed and not notarized; `signing.txt` records the mode.

Secrets, referenced by name: `APPLE_CERTIFICATE`, `APPLE_CERTIFICATE_PASSWORD`,
`APPLE_SIGNING_IDENTITY`, `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID`,
`TS_OAUTH_CLIENT_ID`, `TS_OAUTH_SECRET`.

The `publish` job runs only for a tag ref dispatched with `publish: true`,
in the `release` environment. It requires every Apple secret, notarized macOS bundles,
and matching revisions and checksums, then creates a **draft** GitHub Release. Nothing
is published automatically; a maintainer publishes the draft.
