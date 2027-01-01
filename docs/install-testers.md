# Install GitVane for testing

Build commands run through Make on the configured Dagger engine. See
[`README.md`](../README.md#getting-started) for the development shell setup.
Desktop exports need a clean working tree so they can record the source commit.

## Packages

| Command | Target | Output |
| --- | --- | --- |
| `make gpui-bundle GPUI_BUNDLE_TARGET=linux` | x86_64 Linux | `dist/gpui-bundle-linux/`: `gitvane_<version>_amd64.deb`, `gitvane-linux-x86_64.tar.gz`, `gitvane-cli-linux-x86_64.tar.gz` |
| `make gpui-bundle GPUI_BUNDLE_TARGET=macos` | Apple silicon, macOS 13.0 or later | `dist/gpui-bundle-macos/GitVane.dmg` |

Each output directory includes `SHA256SUMS` and `source-revision.txt`. Verify
checksums from that directory with `sha256sum -c SHA256SUMS` on Linux or
`shasum -a 256 -c SHA256SUMS` on macOS.

Released packages are on the
[releases page](https://github.com/exploshot/gitvane/releases); how they are
made is in [`maintaining.md`](maintaining.md#releases-and-backports). There is
no AppImage. GitVane does not need the `git` program; your own hooks,
filters and credential helpers may.

### Linux

| Distribution | File | Install |
| --- | --- | --- |
| Debian, Ubuntu | `gitvane_<version>_amd64.deb` | `sudo apt install ./gitvane_*_amd64.deb` |
| Arch, Fedora, openSUSE | `gitvane-linux-x86_64.tar.gz` | packages below, then `tar -xzf gitvane-linux-x86_64.tar.gz -C ~/.local` |
| NixOS | none | `nix profile install github:exploshot/gitvane#gitvane-gpui` |
| any, `gv` only | `gitvane-cli-linux-x86_64.tar.gz` | `tar -xzf gitvane-cli-linux-x86_64.tar.gz -C ~/.local` |

Check the download first, in the folder where you saved it and `SHA256SUMS`:

```sh
grep <file name> SHA256SUMS | sha256sum -c -
```

Packages for the archive with the app:

```sh
# Arch
sudo pacman -Syu --needed ca-certificates openssh xdg-utils fontconfig freetype2 alsa-lib libxkbcommon libxkbcommon-x11 wayland openssl zlib vulkan-icd-loader libx11 libxcb libglvnd
# Fedora
sudo dnf install ca-certificates openssh-clients xdg-utils fontconfig freetype alsa-lib libxkbcommon libxkbcommon-x11 libwayland-client vulkan-loader libX11-xcb libxcb libglvnd-egl libglvnd-glx
# Fedora 45 and newer, which ship OpenSSL 4, in addition
sudo dnf install openssl3-libs
# openSUSE, names not tested
sudo zypper install ca-certificates openssh-clients xdg-utils fontconfig libfreetype6 libasound2 libopenssl3 libz1 libxkbcommon0 libxkbcommon-x11-0 libwayland-client0 libvulkan1 libX11-xcb1 libxcb1 libglvnd
```

The app is built on Debian 12, so it needs glibc 2.36 or newer;
`share/doc/gitvane/system-requirements.txt` in the archive states the exact
version and the linked libraries of that build. `gv` is statically linked.

The `.deb` is built and its installation checked in Ubuntu 24.04, the app
archive in Fedora and the `gv` archive in Alpine. The package version follows
the release tag (`1:0.1.0~beta.12` for `v0.1.0-beta.12`), so installing a newer
file upgrades; the file name carries the tag without the `v`. A build without a
tag is `1:0~dev`, below every release. The package conflicts with the Debian
package `gv`, a PostScript viewer; `apt` removes it when you install.

A graphical X11 or Wayland session is needed. Provider tokens use the `keyring`
crate's Secret Service backend. Configure a Secret Service on the session D-Bus,
such as `gnome-keyring`, and unlock its keyring before signing in. Session setup
has to be checked on the target machine.

The package installs the app, `gv`, `gitvane-structural-helper`, `gitvane-lore`
(changes Lore repositories, experimental), desktop entry, icons and the AppArmor profile from `packaging/linux/`. Its post-install script
attempts to load the profile when AppArmor 4 or newer is enabled and
`apparmor_parser` is available, and removing the package unloads it. The profile is a conffile: your
changes are asked about on upgrade, and a file that was there before the package
owned it is kept as `gitvane.dpkg-old`. A profile load failure does not abort installation. The file confines
`cloud-hypervisor` and `virtiofsd` in `/usr/lib/GitVane/sidecars`, and neither
the app nor `gv`.

The `.deb` and the app archive bring `cloud-hypervisor` and `virtiofsd` in
`lib/GitVane/sidecars`; the `gv` archive does not. Both also bring
`gitvane-daemon`, which holds agent runs, in
`lib/GitVane/daemon-bundles/x86_64-unknown-linux-musl`; `gv` from its own
archive cannot start agent runs unless that folder lies beside it in
`../lib/GitVane` or under `GITVANE_RESOURCE_DIR`. GitVane uses the programs only when
root or you own them and every folder above them, and no one else can write
there; `chmod -R go-w` on the unpacked folder removes that permission. The
checksums in `manifest.json` find damaged or mixed files. In your own folder they
do not stop a program that runs as you, which could also replace the app.

A run in a virtual machine starts only when one of these holds:

- AppArmor is on and both programs run under their enforced GitVane profiles.
  Only the `.deb` sets this up, and it needs AppArmor 4 or newer.
- AppArmor is off and the kernel offers Landlock as of Linux 6.2 (Fedora, Arch,
  NixOS). `cloud-hypervisor` then runs with Landlock and seccomp. These runs
  always boot from the start, without a stored snapshot.

In both cases `virtiofsd` has to be in its own namespaces with seccomp, and the
app must not run as root.

To uninstall: `sudo apt remove gitvane` (`purge` also removes the profile
file); for an archive, `tar -tzf <archive> | (cd ~/.local && xargs rm -f --)`
and then remove the empty `lib/GitVane` and `share/doc/gitvane` folders;
`nix profile remove gitvane-gpui` for Nix. Settings and records stay in
`~/.local/share/dev.gitvane.app`.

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

macOS 15 and later block an app without a notarization. Compare the checksum
of the download first. Try to start the app once, then choose **Open Anyway** in
System Settings > Privacy & Security; macOS asks for this again after every
update you install by hand. Only do this for a download from our own releases. Test versions may ask
for the keychain again after an update.

Gatekeeper and keychain prompts must be checked on the target Mac. The workflow
does not launch the macOS app.

The app contains `gv`, `gitvane-structural-helper` and `gitvane-lore` in `Contents/MacOS`, and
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
