# Install GitVane for testing

This page covers the CI-built desktop bundles. To build from source, use the developer path in [`README.md`](../README.md#getting-started).

## Where the bundles come from

The `Desktop bundles` workflow ([`.github/workflows/desktop-bundles.yml`](../.github/workflows/desktop-bundles.yml)) runs on `workflow_dispatch` and on pushes of `v*` tags. It has three jobs that each produce one bundle directory:

| Job | Target | Files in the directory |
| --- | --- | --- |
| `linux` | `x86_64-unknown-linux-gnu` | `*.deb`, `*.AppImage`, `SHA256SUMS`, `source-revision.txt` |
| `linux` | `aarch64-unknown-linux-gnu` | `*.deb`, `*.AppImage`, `SHA256SUMS`, `source-revision.txt` |
| `macos` | `aarch64-apple-darwin` | `GitVane_<version>_aarch64-apple-darwin.dmg`, `GitVane_<version>_aarch64-apple-darwin.app.zip`, `signing.txt`, `SHA256SUMS`, `source-revision.txt` |

Linux file names follow the Tauri bundler pattern; the workflow selects them by extension. There is no public download page. The workflow does not upload GitHub Actions artifacts. Each bundle directory is stored in the tailnet registry `registry.example`, repository `gitvane-bundles`, tag `<commit-sha>-<target>`.

Get a local checkout of this GitVane repository at the workflow run's source commit. Ask a repository maintainer for access and the full 40-character commit SHA if needed. The checkout supplies [`tools/ci/macos_sdk_artifact.py`](../tools/ci/macos_sdk_artifact.py). Connect to the tailnet and run this from the checkout root with `python3`, using the target from the table above:

```sh
python3 tools/ci/macos_sdk_artifact.py fetch --repository gitvane-bundles --tag <commit-sha>-<target> --directory <empty-directory>
```

`<commit-sha>` is the full 40-character commit shown by the workflow run. Verify the download: `cd <directory> && sha256sum -c SHA256SUMS` on Linux, `shasum -a 256 -c SHA256SUMS` on macOS. `source-revision.txt` holds the commit the bundle was built from.

A draft GitHub Release with all six installers exists only when the `publish` job ran: a `workflow_dispatch` with `publish` enabled on a `v*` tag ref, with the Apple signing secrets configured. A draft is visible to repository maintainers only. Do not assume a release exists for a given tag.

## Linux

Targets: x86_64 and aarch64. Use the `.deb` on Debian or Ubuntu; use the `.AppImage` elsewhere.

### Prerequisites

| Requirement | Why |
| --- | --- |
| WebKitGTK 4.1 and GTK 3 | The Tauri webview. `apt` pulls them in when installing the `.deb`; the CI smoke job installs the `.deb` with `apt-get install` and no explicit WebKit package. |
| `desktop-file-utils`, `xdg-utils` | Declared `depends` of the deb and rpm bundles (`src-tauri/tauri.conf.json`). |
| A running Secret Service on the session D-Bus, such as `gnome-keyring`, with an unlocked login keyring | Provider tokens use the `keyring` crate's `sync-secret-service` backend (`Cargo.toml`). **Unverified platform guidance:** configure a Secret Service and unlock its keyring before provider sign-in, especially on minimal, SSH-only or VM images. |
| FUSE 2 (`libfuse2`) for the AppImage | **Unverified platform guidance:** direct AppImage execution may require FUSE 2. If it fails because FUSE is missing, run `./<file>.AppImage --appimage-extract` and start `squashfs-root/AppRun`. |
| A graphical session (X11 or Wayland) | The app is a desktop window. |

### Install the deb

```sh
sudo apt install ./<file>.deb
```

The package installs `/usr/bin/ngg` (the desktop app, also in the application menu as GitVane), `/usr/bin/gv` (the CLI), the `cloud-hypervisor` and `virtiofsd` sidecars, and the musl `gitvane-daemon` bundles for both architectures under the application resource directory. It also installs the AppArmor profile `/etc/apparmor.d/gitvane`. Its post-install script attempts to load it when AppArmor is enabled and `apparmor_parser` is available. A load failure does not abort installation. The AppImage does not install the profile.

### Run the AppImage

```sh
chmod +x <file>.AppImage
./<file>.AppImage
```

### First launch

Start GitVane from the application menu or run `ngg` (deb). Open a repository from the dashboard. On a fresh profile there are no accounts; local Git workflows work without one.

## macOS

Target: Apple silicon only (`aarch64-apple-darwin`), macOS 11.0 or later. Intel Macs are not built.

1. Fetch the bundle directory, then read `signing.txt`: `unsigned`, `signed` or `notarized`.
2. Open the `.dmg` and drag `GitVane.app` to `/Applications`, or unzip the `.app.zip`.
3. Start the app.

**Unverified platform guidance:** a `notarized` bundle should open without a Gatekeeper override. For `unsigned` or `signed`, macOS may refuse to open the app. Open System Settings, Privacy & Security, and choose Open Anyway after the first refusal; or clear the quarantine flag:

```sh
xattr -dr com.apple.quarantine /Applications/GitVane.app
```

Launching the macOS bundle is not covered by CI: the app launch smoke is deferred to NGG-2071 (`tools/ci/desktop-bundles.md`). Report any launch failure with the contents of `signing.txt` and `source-revision.txt`.

**Unverified platform guidance:** the first provider sign-in may ask for keychain access. An "Always Allow" grant can be tied to the app's code identity, so a differently signed bundle may ask again.

## Add a provider account

1. Open Settings and choose **Git host accounts** (the Pull requests view also offers **Connect account**).
2. Choose **Sign in with GitHub** (device code flow) or **Sign in with GitLab** (browser flow).
3. Approve in the browser. The tokens go to the OS keychain; the frontend never sees them.

CI-built bundles use the compiled-in registered OAuth clients for GitHub.com and GitLab.com. The GitLab callback uses the `dev.gitvane.app://oauth/gitlab` deep link, which is registered by the installed bundle, so use the installed deb or `.app` rather than a bare binary. Registration, client IDs and callback behaviour: [`provider-oauth-onboarding.md`](provider-oauth-onboarding.md) ([native callback and lifecycle](provider-oauth-onboarding.md#native-callback-and-lifecycle)).

## Related

- [`tools/ci/desktop-bundles.md`](../tools/ci/desktop-bundles.md): bundle targets, signing and release rules
- [`crates/cli/README.md`](../crates/cli/README.md): the `gv` CLI shipped in the deb
- [`crates/daemon/README.md`](../crates/daemon/README.md): `gitvane-daemon`
