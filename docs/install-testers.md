# Install GitVane for testing

This page covers the GPUI app release output. To build from source, use the developer path in [`README.md`](../README.md#getting-started).

There is no downloadable installer yet. No workflow publishes bundles, a registry tag or a release. Signed and installable bundles (`.dmg`, `.deb`, AppImage, notarization) are open work: NGG-3645.

## Where the output comes from

The Dagger functions `gpuiMacosReleaseBinary` and `gpuiLinuxReleaseBinary` (`ci/src/index.ts`) build `crates/gitvane-gpui` with the `runtime-shaders` feature. Run them from a checkout through Make:

| Command | Target | Output directory | Contents |
| --- | --- | --- | --- |
| `make gpui-macos-binary` | `aarch64-apple-darwin` (needs `MACOS_SDK` or `xcrun`) | `dist/gpui-macos/` | `gitvane-gpui`, `GitVane.app/`, `cli/` (`gv` for `make install-cli-from-app`), `gitvane-gpui.sha256`, `build-metadata.json`, `source-revision.txt` |
| `make gpui-linux-binary` | `x86_64-unknown-linux-gnu` (x86_64 Linux engine host) | `dist/gpui-linux/` | `gitvane-gpui`, `share/applications/gitvane.desktop`, `share/icons/hicolor/<size>/apps/dev.gitvane.app.png`, `gitvane-gpui.sha256`, `build-metadata.json`, `source-revision.txt` |

Verify the binary: `sha256sum -c gitvane-gpui.sha256` on Linux, `shasum -a 256 -c gitvane-gpui.sha256` on macOS. `source-revision.txt` holds the commit the output was built from. Icons come from `packaging/icons`.

## Linux

Target: x86_64. No aarch64 GPUI output exists.

### Prerequisites

| Requirement | Why |
| --- | --- |
| A graphical session (X11 or Wayland) | The app is a native GPUI window; no webview or WebKitGTK is involved. |
| A running Secret Service on the session D-Bus, such as `gnome-keyring`, with an unlocked login keyring | Provider tokens use the `keyring` crate's `sync-secret-service` backend (`Cargo.toml`). **Unverified platform guidance:** configure a Secret Service and unlock its keyring before provider sign-in, especially on minimal, SSH-only or VM images. |

### Install

Copy `gitvane-gpui` to a directory on `PATH`, and copy `share/` into `~/.local/share/` (or `/usr/local/share/`) to get the application-menu entry and icon. The desktop entry runs `gitvane-gpui` (`packaging/linux/gitvane.desktop`).

### Build from source

`nix run .#gitvane-gpui` compiles the package first. Measured on an 8 vCPU, 16 GiB x86_64 VM without swap, using `--cores 4 --max-jobs 1` (NGG-2925):

| Resource | First build |
| --- | --- |
| RAM | 8.6 GiB peak |
| Disk | 10 GiB |
| Time | 45 min |

Later runs of the same version reuse the built store path. On Linux, Crane builds and caches Rust dependencies separately for the desktop app and static daemon. The first build can take a while. Updates that only change application code or Cargo `[[test]]` declarations reuse those dependencies while they remain in the Nix store. Changes to Cargo manifests, the lockfile, vendored code, toolchains or build flags can trigger a fresh dependency build.

No NixOS configuration changes are required. If you run garbage collection frequently, you can keep both caches by running these commands from the GitVane checkout and retaining the resulting symlinks. Run them again after dependency changes to point the links at the new builds.

```sh
nix build .#gitvane-gpui-deps --out-link "$HOME/gitvane-gpui-deps"
nix build .#gitvane-daemon-deps --out-link "$HOME/gitvane-daemon-deps"
```

### AppArmor

The profile `packaging/linux/apparmor/gitvane` and its post-install script exist in the tree. The script attempts to load it when AppArmor is enabled and `apparmor_parser` is available. A load failure does not abort installation. The current GPUI output does not install the profile, and no package runs the script (NGG-3645).

### First launch

Start GitVane from the application menu or run `gitvane-gpui`. Open a repository from the dashboard. On a fresh profile there are no accounts; local Git workflows work without one.

## macOS

Target: Apple silicon only (`aarch64-apple-darwin`), macOS 11.0 or later. Intel Macs are not built.

1. Run `make gpui-macos-binary`.
2. Copy `dist/gpui-macos/GitVane.app` to `/Applications`.
3. Start the app.

The output is not signed or notarized by the Make target. **Unverified platform guidance:** macOS may refuse to open it. Open System Settings, Privacy & Security, and choose Open Anyway after the first refusal; or clear the quarantine flag:

```sh
xattr -dr com.apple.quarantine /Applications/GitVane.app
```

No CI job launches the macOS app. Report any launch failure with the contents of `build-metadata.json` and `source-revision.txt`.

**Unverified platform guidance:** the first provider sign-in may ask for keychain access. An "Always Allow" grant can be tied to the app's code identity, so a differently signed build may ask again.

## Add a provider account

1. Open Settings and use the accounts card (the Pull requests view also offers **Connect account**).
2. Choose **Sign in with GitHub** (device code flow) or **Sign in with GitLab** (browser flow).
3. Approve in the browser. The tokens go to the OS keychain; the UI never shows them.

Builds use the compiled-in registered OAuth clients for GitHub.com and GitLab.com. The GitLab browser callback uses the `dev.gitvane.app://oauth/gitlab` redirect; the GPUI bundle declares no URL scheme handler, so that callback is not verified for the app output. Registration, client IDs and callback behaviour: NGG-A-75 (native callback and lifecycle).

## Related

- [`crates/cli/README.md`](../crates/cli/README.md): the `gv` CLI
- [`crates/daemon/README.md`](../crates/daemon/README.md): `gitvane-daemon`
