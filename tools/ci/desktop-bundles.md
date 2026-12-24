# Desktop bundles (GPUI)

`make gpui-bundle GPUI_BUNDLE_TARGET=linux` or
`make gpui-bundle GPUI_BUNDLE_TARGET=macos` (clean tree) exports to
`dist/gpui-bundle-<target>`; `.github/workflows/desktop-bundles.yml` runs both
on the configured self-hosted runner and can draft a release (tag ref, `publish` input).

- linux: `Ci.gpuiLinuxDeb` packs `gitvane-gpui`, desktop entry, icons and the
  AppArmor profile into a `.deb`, installs it in a clean `ubuntu:24.04`, checks
  files and `ldd`, and requires a headless launch to survive 15 s (timeout exit 124) without a panic.
- macos: `Ci.gpuiMacosBundle` signs `GitVane.app` with pinned `rcodesign`.
  `APPLE_CERTIFICATE` and `APPLE_CERTIFICATE_PASSWORD` give a Developer ID
  signature; `APPLE_APP_STORE_CONNECT_API_KEY` also notarizes and staples.
  `APPLE_CERTIFICATE` is the base64 of the `.p12`;
  `APPLE_APP_STORE_CONNECT_API_KEY` is the JSON written by
  `rcodesign encode-app-store-connect-api-key` (issuer, key id, base64 key).
  The signer needs a linux/arm64 or linux/amd64 engine (the pinned rcodesign builds).
  Without them the app is ad-hoc signed. `signing.txt` is `adhoc`, `signed` or
  `notarized`. The release job (`release_draft.py`) requires `notarized` for a tag
  without a suffix; a `-beta.N` or `-rc.N` tag takes any of them and becomes a
  pre-release. The tag without `v` and suffix must be the version in `Cargo.toml`. The validator checks
  `Info.plist` fields, executable, `gv`, icon and signature seal. The app, `gv` and the
  macOS daemon are signed with `tools/macos-entitlements.plist`; without it no microVM starts.
  `gv` and `gitvane-structural-helper` lie next to the app executable in
  `Contents/MacOS`; link `gv` from a directory on `PATH` to use it.
- The `.deb` carries neither `gv` nor the daemon bundles: Debian already has a
  package that owns `/usr/bin/gv`, and `gv` needs `gitvane-daemon` to host runs.
- No AppImage, no DMG; the macOS artifact is `GitVane.app.zip`.
