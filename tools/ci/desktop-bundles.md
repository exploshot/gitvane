# Desktop bundles (GPUI)

`make gpui-bundle GPUI_BUNDLE_TARGET=linux|macos` (clean tree) exports to
`dist/gpui-bundle-<target>`; `.github/workflows/desktop-bundles.yml` runs both
on `arc-next-git-gui` and at most drafts a release (tag ref, `publish` input).

- linux: `Ci.gpuiLinuxDeb` packs `gitvane-gpui`, desktop entry, icons and the
  AppArmor profile into a `.deb`, installs it in a clean `ubuntu:24.04`, checks
  files and `ldd`, and requires a headless launch to exit non-zero with a message.
- macos: `Ci.gpuiMacosBundle` signs `GitVane.app` with pinned `rcodesign`.
  `APPLE_CERTIFICATE` and `APPLE_CERTIFICATE_PASSWORD` give a Developer ID
  signature; `APPLE_APP_STORE_CONNECT_API_KEY` also notarizes and staples.
  Without them the app is ad-hoc signed. `signing.txt` is `adhoc`, `signed` or
  `notarized`; the release job requires `notarized`. The validator checks
  `Info.plist` fields, executable, icon and signature seal.
- No AppImage, no DMG; the macOS artifact is `GitVane.app.zip`.
