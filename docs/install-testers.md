# Install GitVane for testing

Build commands run through Make on the configured Dagger engine. See
[`README.md`](../README.md#getting-started) for the development shell setup.
Desktop exports need a clean working tree so they can record the source commit.

## Packages

| Command | Target | Output |
| --- | --- | --- |
| `make gpui-bundle GPUI_BUNDLE_TARGET=linux` | x86_64 Linux | `dist/gpui-bundle-linux/gitvane_<version>_amd64.deb` |
| `make gpui-bundle GPUI_BUNDLE_TARGET=macos` | Apple silicon, macOS 11.0 or later | `dist/gpui-bundle-macos/GitVane.dmg` |

Each output directory includes `SHA256SUMS` and `source-revision.txt`. Verify
checksums from that directory with `sha256sum -c SHA256SUMS` on Linux or
`shasum -a 256 -c SHA256SUMS` on macOS.

The desktop workflow in `.github/workflows/desktop-bundles.yml` builds both
packages on `v*` tags or manual dispatch and stores them in the configured
registry. A manual dispatch on a tag with `publish` enabled can create a draft
GitHub release. The tag has to name the version in `Cargo.toml`. A tag like
`v0.1.0-beta.1` or `v0.1.0-rc.1` makes a pre-release, whose macOS app may come
without Apple's paid signature. A tag like `v0.1.0` requires a notarized macOS
bundle. This describes the workflow, not the availability of a published release. AppImage packaging is not
implemented.

### Linux

The package is built and its installation checked in Ubuntu 24.04. Install the
local `.deb` with your package manager, for example from its output directory:

```sh
sudo apt install ./gitvane_*_amd64.deb
```

All test versions of `0.1.0` carry the package version `0.1.0`. If `apt` says that
the newest version is already installed, add `--reinstall`.

A graphical X11 or Wayland session is needed. Provider tokens use the `keyring`
crate's Secret Service backend. Configure a Secret Service on the session D-Bus,
such as `gnome-keyring`, and unlock its keyring before signing in. Session setup
has to be checked on the target machine.

The package installs the app, desktop entry, icons and AppArmor profile from
`packaging/linux/`. Its post-install script attempts to load the profile when
AppArmor is enabled and `apparmor_parser` is available. A profile load failure
does not abort installation. The package does not include `gv` or daemon bundles;
build those separately if needed.

### macOS

The macOS build needs `MACOS_SDK` pointing to a complete SDK directory, or
`xcrun` from the Xcode command line tools.

1. Open `GitVane.dmg`.
2. Drag `GitVane.app` onto the `Applications` folder next to it.
3. Start GitVane from Applications, then eject the `GitVane` disk.

`signing.txt` in the output directory says `adhoc`, `signed` or `notarized`.
Without signing secrets the bundle is ad-hoc signed. `APPLE_CERTIFICATE` and
`APPLE_CERTIFICATE_PASSWORD` select certificate signing;
`APPLE_APP_STORE_CONNECT_API_KEY` additionally enables notarization and stapling.
See [`tools/ci/desktop-bundles.md`](../tools/ci/desktop-bundles.md) for the formats.

macOS 15 and later block an app without a notarization at its first start. Compare the checksum
of the download first. Try to start the app once, then choose **Open Anyway** in
System Settings > Privacy & Security. Only do this for a download from our own
releases. Test versions may ask for the keychain again after an update.

Gatekeeper and keychain prompts must be checked on the target Mac. The workflow
does not launch the macOS app.

The app contains `gv` and `gitvane-structural-helper` in `Contents/MacOS`, and
daemon bundles in `Contents/Resources/daemon-bundles/`.

## Unpackaged output

The Dagger functions `gpuiMacosReleaseBinary` and `gpuiLinuxReleaseBinary` in
`ci/src/index.ts` build `crates/gitvane-gpui` with `runtime-shaders`.

| Command | Target | Output directory | Contents |
| --- | --- | --- | --- |
| `make gpui-macos-binary` | `aarch64-apple-darwin` | `dist/gpui-macos/` | `gitvane-gpui`, `GitVane.app/`, `cli/`, checksum, metadata and source revision |
| `make gpui-linux-binary` | `x86_64-unknown-linux-gnu`, requires an x86_64 Linux engine | `dist/gpui-linux/` | `gitvane-gpui`, `share/`, checksum, metadata and source revision |

Verify `gitvane-gpui.sha256` with `sha256sum -c` or `shasum -a 256 -c` from the
output directory. `build-metadata.json` and `source-revision.txt` identify the
build. Icons come from `packaging/icons`.

On Linux, copy the executable to a directory on `PATH` and `share/` into
`~/.local/share/` or `/usr/local/share/`. This output does not install AppArmor.
On macOS, copy `GitVane.app` into `/Applications`. This target does not sign or
notarize the app. `make install-cli-from-app` installs the pair from
`dist/gpui-macos/cli/` to `CLI_INSTALL_DIR` (default `~/.local/bin`).

## Nix package

`nix run .#gitvane-gpui` builds and runs the desktop package. Linux dependency
artifacts are cached separately for the app and daemon. A first build needs time,
disk space and memory; no resource budget is established here. Changes to
manifests, the lockfile, vendored code, toolchains or flags can rebuild dependencies.

To keep the dependency artifacts through garbage collection, retain these links
and rebuild them after dependency changes:

```sh
mkdir -p dist
nix build .#gitvane-gpui-deps --out-link ./dist/gitvane-gpui-deps
nix build .#gitvane-daemon-deps --out-link ./dist/gitvane-daemon-deps
```

## First launch and accounts

Run `gitvane-gpui` or use the application menu. Open a repository from the
dashboard. Local Git operations do not need a provider account.

Settings offers GitHub device-code sign-in, GitLab browser sign-in and token
connections for supported hosts. The builds use compiled-in OAuth client
configuration for GitHub.com and GitLab.com. GitLab's callback is
`dev.gitvane.app://oauth/gitlab`; `packaging/macos/Info.plist.template` declares
no URL scheme handler, so that callback still needs app integration. Tokens are
stored in the OS keychain.

Report launch failures with `build-metadata.json` and `source-revision.txt` from
the unpackaged output when available.

## Related

- [`crates/cli/README.md`](../crates/cli/README.md): `gv`
- [`crates/daemon/README.md`](../crates/daemon/README.md): `gitvane-daemon`
- [`companion/ios/README.md`](../companion/ios/README.md): the iPhone app
