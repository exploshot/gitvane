# Desktop bundles (GPUI)

`make gpui-bundle GPUI_BUNDLE_TARGET=linux` or
`make gpui-bundle GPUI_BUNDLE_TARGET=macos` (clean tree) exports to
`dist/gpui-bundle-<target>`; `.github/workflows/desktop-bundles.yml` runs both
on the configured self-hosted runner and can draft a release (tag ref, `publish` input).

The workflow builds five parts. Three jobs start together: `macos-app` (app,
`gv`, macOS daemon) and `linux-app` (app, `cloud-hypervisor`, `virtiofsd`) each
on a `linux/amd64` lease, and `macos-daemons-aarch64` then `linux-cli` (static
`gv` and `gitvane-structural-helper`) one after the other on the `linux/arm64`
engine, each with its own lease. `macos-daemons-x86_64` follows `linux-app` and
takes its `linux/amd64` slot. Each daemon part builds its target natively;
`make gpui-bundle GPUI_BUNDLE_TARGET=macos-daemons` still builds both in one
call. The `macos` job copies the aarch64 bundle into the x86_64 part.

The `macos` and `linux` jobs run on `linux/amd64`, fetch their parts by
manifest digest and check their source revision. `macos` assembles and signs,
running the daemon checks on the platform the daemon part names; signing secrets
reach only that job. `linux` packages (`GPUI_BUNDLE_APP`, `GPUI_BUNDLE_CLI`,
`GPUI_BUNDLE_DAEMONS`) without compiling; `publish` fetches both bundles by
digest. Without `GPUI_BUNDLE_APP`, `GPUI_BUNDLE_DAEMONS` and, for `linux`,
`GPUI_BUNDLE_CLI` the `macos` or `linux` target builds everything in one call.

A tag build passes `GITVANE_RELEASE_TAG` (`--release-tag`) into the binaries;
only such a build asks for newer releases. The same tag sets the version that
`gv --version` and About show and the `.deb` package version (`ci/src/deb-version.ts`),
so every job that packages has to pass it.

- linux: `Ci.gpuiLinuxDeb` takes the app, `gitvane-lore` and a static musl
  `gv` with `gitvane-structural-helper`, then writes three files: the `.deb` (app,
  `gv`, helper, `cloud-hypervisor` and `virtiofsd`, desktop entry, icons,
  AppArmor profile),
  `gitvane-linux-x86_64.tar.gz` (`bin/`, `lib/` and `share/`) and
  `gitvane-cli-linux-x86_64.tar.gz` (`gv`, helper, licences). The `.deb` is
  installed in a clean `ubuntu:24.04`, the app archive in Fedora, the `gv`
  archive in Alpine; the app has to survive a 15 s headless launch (timeout exit
  124) without a panic and `gv` has to read a new repository.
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
  `gv`, `gitvane-structural-helper` and `gitvane-lore` lie next to the app executable in
  `Contents/MacOS`; link `gv` from a directory on `PATH` to use it.
- `gitvane-lore` changes Lore repositories. It is built in its own workspace
  (`crates/engine/lore-helper`) for glibc, in the `macos-app` and `linux-app`
  parts; in the `gv` archive it needs glibc 2.36 or newer, `gv` itself does not.
  `LORE_HELPER_LICENSES` beside the other notices carries the licence texts.
- The `.deb` conflicts with the Debian package `gv` (a PostScript viewer), which
  owns `/usr/bin/gv`. The `.deb` and the app archive carry the x86_64 musl
  daemon in `lib/GitVane/daemon-bundles/`, taken from the `macos-daemons` part;
  agent runs need it. `gv` looks for it at `../lib/GitVane/daemon-bundles/`
  `x86_64-unknown-linux-musl/gitvane-daemon` and `manifest.json` beside it,
  seen from its own folder, or under `GITVANE_RESOURCE_DIR`; the `gv` archive
  has none.
- The macOS artifact is `GitVane.dmg` (volume `GitVane`: the app and a link to
  `/Applications`, no background picture or icon positions, those need a
  `.DS_Store`). `gpui_macos_dmg.py` writes an HFS+ hybrid with `xorrisofs`
  (Debian package, GPL-3+, build tool only), keeps only the HFS+ volume, zeroes
  Finder information and unused blocks, sets the file dates and packs it as a
  zlib disk image. `dmg_read.py` reads it back, refuses Finder information
  (`codesign --strict` rejects it) and compares names, modes, links and hashes
  with the app folder. `SOURCE_DATE_EPOCH` is the commit time, the volume serial
  comes from the source revision. The image itself is not signed; the app in it
  is. From an existing app folder `make gpui-macos-dmg GPUI_APP=<path>/GitVane.app`
  exports `dist/gpui-macos-dmg`.
- No AppImage.
