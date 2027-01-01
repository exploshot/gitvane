# GitVane

GitVane is a native desktop Git client with pull request review built in. It runs on your computer, works on your local repositories and has `gv`, a command-line client on the same core.

## Status

GitVane is pre-release: the packages are `0.1.0` beta versions. Test builds are for trying the app, not for work on code you cannot afford to lose. Expect changes to settings, file formats and commands before 1.0.

**Works now:** local Git workflows (commit graph, history search, staging of files, hunks and lines, branches, tags, stashes, remotes, submodules, worktrees, interactive rebase, conflict resolution, recovery after an interrupted operation), a built-in terminal, Git LFS without the `git-lfs` program, opening pull requests from the app, pull request review on GitHub, GitLab and Forgejo, stacks, dependency insights and `gv`.

**Not there yet:**

- Windows: no build.
- macOS: Apple silicon only, and the app is not signed by Apple (see below).
- Linux: x86_64 only, as a Debian `.deb` or a `.tar.gz`; there is no AppImage and no distribution repository.
- Updates: only macOS installs them from the app. Releases are not signed yet.
- Git LFS with a custom transfer program, SSH-only transfer or a Negotiate or NTLM sign-in works only through your own `pre-push` hook that calls `git lfs`.
- Hosted sign-in and remote repositories over SSH are not yet checked against every host in a release test.
- GitLab browser sign-in on macOS needs an app link handler that the macOS bundle does not declare yet. Use a token there.
- Agents are experimental and change often. A microVM needs hardware virtualization.
- The iPhone companion in `companion/ios` is source code. It is not part of the packages.

## Install

Packages are on the [releases page](https://github.com/exploshot/gitvane/releases). To build them from source, see [`docs/install-testers.md`](docs/install-testers.md).

Every release has a `SHA256SUMS` file. Check the download before you open it, in the folder where you saved it:

```sh
grep <file name> SHA256SUMS | sha256sum -c -  # Linux
shasum -a 256 -c --ignore-missing SHA256SUMS  # macOS
```

### macOS

Requires Apple silicon and macOS 13.0 or later.

The app has an ad hoc signature only, not one from Apple, so macOS 15 and later block it:

1. Open `GitVane.dmg` and drag `GitVane.app` to `Applications`.
2. Try to start GitVane once and close the message.
3. Open **System Settings**, **Privacy & Security**, and choose **Open Anyway** for GitVane. Confirm, then start it again.

macOS asks for this again after every update you install by hand. Do it only for a download you have checked with `SHA256SUMS`.

The app carries the `gv` command line tool. **Settings**, **About and storage**, **Set up gv** links it into your terminal's path.

### Linux

The app requires x86_64, glibc 2.36 or newer, a graphical session and a Secret Service on the session D-Bus (for example `gnome-keyring`) for stored sign-in tokens. `gv` alone runs on every x86_64 Linux.

Download the file for your distribution and `SHA256SUMS` from the newest entry on the [releases page](https://github.com/exploshot/gitvane/releases) into one folder, then run the commands there.

The `.deb` and the app archive bring `cloud-hypervisor` and `virtiofsd`, the `gv` archive does not. Agents in a virtual machine need read and write access to `/dev/kvm`. Where AppArmor is on, install the `.deb`: it brings the profiles for the two programs and needs AppArmor 4 or newer. Without AppArmor the app archive works too, on Linux 6.2 or newer with Landlock.

#### Debian and Ubuntu

```sh
grep amd64.deb SHA256SUMS | sha256sum -c -
sudo apt install ./gitvane_*_amd64.deb
```

The package installs the app and `gv`. Installing a newer file the same way upgrades it. It conflicts with the package `gv`, a PostScript viewer, which `apt` removes; use the archive below to keep the viewer. Tested on Ubuntu 24.04.

#### Arch

```sh
sudo pacman -Syu --needed ca-certificates openssh xdg-utils fontconfig freetype2 alsa-lib openssl zlib libxkbcommon libxkbcommon-x11 wayland vulkan-icd-loader libx11 libxcb libglvnd
grep gitvane-linux-x86_64 SHA256SUMS | sha256sum -c -
mkdir -p ~/.local && tar -xzf gitvane-linux-x86_64.tar.gz -C ~/.local
```

#### Fedora and openSUSE

Fedora:

```sh
sudo dnf install ca-certificates openssh-clients xdg-utils fontconfig freetype alsa-lib libxkbcommon libxkbcommon-x11 libwayland-client vulkan-loader libX11-xcb libxcb libglvnd-egl libglvnd-glx
```

Fedora 45 and newer ship OpenSSL 4; the app also needs `sudo dnf install openssl3-libs` there.

openSUSE (these package names are not tested):

```sh
sudo zypper install ca-certificates openssh-clients xdg-utils fontconfig libfreetype6 libasound2 libopenssl3 libz1 libxkbcommon0 libxkbcommon-x11-0 libwayland-client0 libvulkan1 libX11-xcb1 libxcb1 libglvnd
```

Then:

```sh
grep gitvane-linux-x86_64 SHA256SUMS | sha256sum -c -
mkdir -p ~/.local && tar -xzf gitvane-linux-x86_64.tar.gz -C ~/.local
```

The archive holds `bin/`, `lib/` and `share/`; GitVane uses the programs in `lib/` only when you or root own them and the folders above them, and no one else can write there. For all users, unpack it with `sudo tar -xzf gitvane-linux-x86_64.tar.gz -C /usr/local`. `~/.local/bin` has to be on your `PATH`. A Vulkan driver for your graphics card is needed.

#### Only `gv`

```sh
grep gitvane-cli-linux-x86_64 SHA256SUMS | sha256sum -c -
mkdir -p ~/.local && tar -xzf gitvane-cli-linux-x86_64.tar.gz -C ~/.local
gv --version
```

`gv` is statically linked and needs no packages.

#### Uninstall

- `.deb`: `sudo apt remove gitvane`; `sudo apt purge gitvane` also removes the AppArmor profile file.
- App archive, with the downloaded file at hand:

  ```sh
  tar -tzf gitvane-linux-x86_64.tar.gz | (cd ~/.local && xargs rm -f --)
  rm -r ~/.local/lib/GitVane ~/.local/share/doc/gitvane
  ```

- `gv` archive: the same with `gitvane-cli-linux-x86_64.tar.gz`, without `lib/GitVane`.
- Nix profile: `nix profile remove gitvane-gpui`.

For `/usr/local`, use that folder instead of `~/.local`, with `sudo`. Your settings and records stay in `~/.local/share/dev.gitvane.app`.

### NixOS and Nix

The flake in this repository builds the desktop app and `gv` on Linux. It needs Nix 2.27 or later with flakes enabled:

```sh
nix run github:exploshot/gitvane#gitvane-gpui
nix profile install github:exploshot/gitvane#gitvane-gpui
```

The first command starts the app, the second installs it together with `gv`. The first build takes a long time and a lot of disk space. The `gv` archive above also works on NixOS.

### Updates

A release build asks GitHub for the public release list shortly after start and once a day. When there is a newer version, it shows a small note at the bottom of the window. The request carries no account and nothing about you or your computer. You can switch it off in the settings. Nothing is downloaded or installed until you choose it.

Choose stable or beta in the settings, or with `gv version --channel stable` or `--channel beta`. Beta also offers pre-releases. A lower version is never offered.

- **macOS:** **Install and restart** downloads the new version over HTTPS, checks it against `SHA256SUMS`, replaces the app and starts it again. It keeps the previous app and copies your GitVane settings and records first. The release is not signed yet, so macOS does not check the update itself and asks for keychain access again. The app has to be in a folder you may change, such as `Applications`.
- **Linux, NixOS and Nix:** GitVane only tells you. Install the new `.deb` over the old one, unpack the new archive over the old one from the release page, or run the Nix command it shows.

A newer version may upgrade GitVane's data folder. An older one cannot open it afterwards.

## Privacy

- No telemetry, usage data or crash reports are collected.
- Repositories, caches and settings stay on your computer.
- Provider tokens are stored in the keychain of your operating system.
- GitVane contacts the remotes of your repositories and their LFS storage, the hosts you connect (GitHub, GitLab, Forgejo, YouTrack, Jira Cloud), their picture hosts (Gravatar for GitLab and Forgejo), the model service or agent account you set up, GitHub for the version check, update downloads and the agent machine images, and the relay of a shared space. Dependencies are checked on your computer against a public advisory list, which GitVane downloads and keeps up to date; package names are sent to package registries only when you set advisory lookups to online.
- Feedback is sent only when you send it, to our help desk. You choose the fields and attachments. Logs are redacted and previewed before they leave your computer.

## Shared spaces (optional)

A shared space lets people share branch reviews, local pull request reviews and programmes, end to end encrypted. Shared spaces are invitation only at present. The app works fully without one: no space, no account and no service from us is needed for the features above. New devices can read a space's history. Removing a device does not erase what that device already received.

## Report a problem

- **Bugs and ideas:** open a [GitHub issue](https://github.com/exploshot/gitvane/issues), or choose **Send feedback** in the app. Feedback goes to our help desk and can include a screenshot and redacted logs. If you send it anonymously, we cannot reply to you.
- **Security problems:** do not open a public issue. Follow [`SECURITY.md`](SECURITY.md) and use private vulnerability reporting.

Before 1.0, only the newest version gets fixes.

## Contribute

Read [`CONTRIBUTING.md`](CONTRIBUTING.md). Every commit needs a `Signed-off-by` line (`git commit -s`) under the [Developer Certificate of Origin](https://developercertificate.org/). Checks of an outside pull request start only after a maintainer approves them, so they can take a while.

## Getting started

To build the test packages, follow [`docs/install-testers.md`](docs/install-testers.md). The rest of this section is for developers.

Enter the Nix development shell with `nix develop`, or run `direnv allow` once. It provides the pinned Rust toolchain and Dagger. Builds and tests run in Dagger, so Docker must be running; copy `.env.dagger.example` to `.env.dagger` to use another engine.

The gate checks `crates/webview-wpe` only when `GITVANE_NIX_CACHE_URL` and `GITVANE_NIX_CACHE_KEY` (environment or `.env.dagger`) name a Nix cache that holds WPE WebKit and its public key; without it the lane is skipped. `make nix-cache-fetch` tries the cache alone. To build from source by hand, leave the setting unset and run `make nix-package NIX_PACKAGE=webview-wpe NIX_PACKAGE_ARCH=x86_64-linux`; on an Apple silicon engine leave `NIX_PACKAGE_ARCH` out.

```sh
make gpui-macos-binary   # desktop app, into dist/gpui-macos/
make gpui-linux-binary   # desktop app, into dist/gpui-linux/
make build-cli           # gv, into dist/cli/<target>/
make build-daemon        # gitvane-daemon, into dist/daemon-bundles/<target>/
make gpui-bundle GPUI_BUNDLE_TARGET=linux  # Debian package, into dist/gpui-bundle-linux/
```

Desktop and daemon exports require a clean working tree to record their source commit. The macOS build needs the macOS SDK, which comes with the Xcode command line tools. Build commands and output checks are defined in `Makefile` and `ci/src/index.ts`.

## Repository layout

| Path | Content |
| --- | --- |
| `crates/gitvane-gpui` | Desktop app |
| `crates/cli`, `crates/daemon`, `crates/daemon-binding` | `gv`, the headless daemon and its client |
| `crates/workspace-runtime`, `crates/gitvane-core` | Operations shared by the app, `gv` and the daemon |
| `crates/engine/git` | All Git reads and writes |
| `crates/engine/jujutsu` | Reads and writes of Jujutsu repositories |
| `crates/engine/lore` | Reads of Lore repositories |
| `crates/engine/shared` | What the engines have in common, text comparison included, without libgit2 |
| `crates/providers` | GitHub, GitLab, Forgejo and issue tracker access, sign-in |
| `crates/providers/remote` | SSH bootstrap, daemon staging and remote transport |
| `crates/companion-client`, `crates/companion-client-ffi` | Companion protocol client and UniFFI bindings for Swift |
| `companion/ios` | SwiftUI iPhone app and preview host; it uses the Rust client, built with `make companion-ios-lib` |
| `crates/store` | Local caches and durable data |
| `crates/agents`, `crates/agent-mcp` | Agent isolation, leases and the MCP tool server |
| `crates/texts` | Language files, typed text keys and the checks on them |
| `crates/review-analysis`, `crates/dependency-insights`, `crates/team-docs` | Review order, dependency analysis, shared documents |
| `crates/shared-types`, `crates/shared-errors`, `crates/test-support` | Shared types, errors and test helpers |
| `ci`, `tools`, `nix`, `packaging` | Build, checks and packaging |

More: [`gv`](crates/cli/README.md), [`gitvane-daemon`](crates/daemon/README.md), [working on the code](AGENTS.md), [maintaining](docs/maintaining.md), [agents](docs/agents.md), [security](SECURITY.md).

## License

Apache-2.0, see [`LICENSE`](LICENSE). Licenses of the dependencies are in [`THIRD_PARTY_NOTICES.txt`](THIRD_PARTY_NOTICES.txt). Licenses and sources of the microVM guest image are in [`docs/guest-image-licenses.md`](docs/guest-image-licenses.md).
