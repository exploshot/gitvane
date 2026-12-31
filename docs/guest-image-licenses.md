# GitVane guest image: licences and sources

The guest image is the Linux system GitVane boots its agent microVMs from. It
holds free and open source software only. Anthropic's Claude Code and Google's
Antigravity are not in it: the image holds a small launcher for each, and
GitVane downloads the program from its publisher onto your computer.

## Sources

Packages are built from nixpkgs, unchanged unless noted:

| Source | Revision | Address |
|---|---|---|
| nixpkgs | `cf5e76507c6e23b59f7e0ffcc7baa2a39ddd8442` | https://github.com/NixOS/nixpkgs/archive/cf5e76507c6e23b59f7e0ffcc7baa2a39ddd8442.tar.gz |
| nixpkgs-unstable (Codex) | `7a0f122f5090cf4c2ade2a13a0e229d4e19ba71f` | https://github.com/NixOS/nixpkgs/archive/7a0f122f5090cf4c2ade2a13a0e229d4e19ba71f.tar.gz |

The base image records its nixpkgs revision as `nixpkgsRevision` in
`manifest.json`. Each package's build recipe in nixpkgs names its upstream
source address and patches; `nix-build <nixpkgs tarball> -A <name>.src` fetches
that source. Copies are also kept at https://tarballs.nixos.org.

GitVane's own guest programs, the kernel configuration and the image recipe are
in `nix/` of https://github.com/exploshot/gitvane.

## Base image

| Component | Version | Licence | Source |
|---|---|---|---|
| Linux kernel | 6.18.54 | GPL-2.0-only | https://cdn.kernel.org/pub/linux/kernel/v6.x/linux-6.18.54.tar.xz, configuration in `kernel.config` |
| Bash | 5.3 | GPL-3.0-or-later | https://ftpmirror.gnu.org/bash/bash-5.3.tar.gz |
| BusyBox | 1.37.0 | GPL-2.0-only | https://busybox.net/downloads/busybox-1.37.0.tar.bz2, with `CONFIG_INIT` and `CONFIG_FEATURE_USE_INITTAB` |
| coreutils | 9.11 | GPL-3.0-or-later | https://ftpmirror.gnu.org/coreutils/coreutils-9.11.tar.xz |
| e2fsprogs | 1.47.4 | GPL-2.0, LGPL-2.0, BSD-3-Clause, MIT | https://cdn.kernel.org/pub/linux/kernel/people/tytso/e2fsprogs/v1.47.4/e2fsprogs-1.47.4.tar.xz |
| Git | 2.54.0 | GPL-2.0 | https://www.kernel.org/pub/software/scm/git/git-2.54.0.tar.xz |
| glibc | 2.42 | LGPL-2.1-or-later | https://ftpmirror.gnu.org/glibc/glibc-2.42.tar.xz |
| OpenSSL | 3.6.4 | Apache-2.0 | https://github.com/openssl/openssl/releases/download/openssl-3.6.4/openssl-3.6.4.tar.gz |
| Node.js | 22.23.3 | MIT | https://nodejs.org/dist/v22.23.3/node-v22.23.3.tar.xz |
| npm | with Node.js 22.23.3 | Artistic-2.0 | the Node.js source |
| Python | 3.13.15 | Python-2.0 | https://www.python.org/ftp/python/3.13.15/Python-3.13.15.tar.xz |
| pip | 25.3 | MIT | https://github.com/pypa/pip/archive/refs/tags/25.3.tar.gz |
| crun | 1.27.1 | GPL-2.0-or-later, its library LGPL-2.1-or-later | https://github.com/containers/crun, without systemd, CRIU and eBPF |
| GitVane guest programs | 1 | Apache-2.0 | `nix/` |

Libraries these pull in:

- GPL-3.0-or-later: gdbm 1.26, gnugrep 3.12, gnused 4.10,
  readline 8.3
- GPL-2.0-or-later: acl 2.4.0, attr 2.6.0, gettext 1.0, xz 5.8.4,
  keyutils 1.6.3
- GPL and LGPL: util-linux 2.42.3, gmp 6.3.0, libidn2 2.3.8
- GPL-3.0 with the GCC Runtime Library Exception: libgcc, libstdc++ 15.3.0
- LGPL-3.0-or-later: libunistring 1.4.2
- Apache-2.0: ada 3.4.4, simdjson 4.6.4, simdutf 6.5.0 and 9.0.0 (also MIT)
- LGPL-2.1: libseccomp 2.6.1, for crun
- ISC: yajl 2.1.0; BSD-3-Clause: libcap 2.77, both for crun
- MPL-2.0: CA certificates 3.126, publicsuffix-list
- MIT, BSD, zlib, curl, public domain and similar permissive licences: brotli,
  bzip2, c-ares, curl, expat, icu (Unicode-3.0), krb5, libarchive, libev,
  libffi, libpsl, libssh2, libuv, libxml2, llhttp, mailcap, mpdecimal, ncurses,
  nghttp2, nghttp3, ngtcp2, pcre2, sqlite, tzdata, uvwasi, zlib, zlib-ng, zstd

## Layers

A layer holds only what the base image does not have.

| Layer | Component | Version | Licence |
|---|---|---|---|
| codex | Codex, https://github.com/openai/codex | 0.157.0 | Apache-2.0 |
| codex | ripgrep | 15.2.0 | Unlicense or MIT |
| codex | bubblewrap | 0.12.0 | LGPL-2.1-or-later |
| codex | libcap, libselinux | 2.78, 3.10 | BSD-3-Clause, public domain |
| claude-code | GitVane launcher only | 2.1.352 | Apache-2.0 |
| rust-toolchain | Rust (official binaries), https://static.rust-lang.org/dist | 1.98.0 | MIT or Apache-2.0, LLVM: Apache-2.0 with LLVM exception |
| rust-toolchain | GCC, binutils | 15.3.0, 2.46 | GPL-3.0-or-later |
| rust-toolchain | gmp, mpfr, libmpc, isl | 6.3.0, 4.2.2, 1.4.0, 0.20 | LGPL, isl also MIT |
| rust-toolchain | Linux headers | 6.18.7 | GPL-2.0 with syscall exception |
| nix-builder | Nix | 2.34.8 | LGPL-2.1-or-later |
| nix-builder | squashfs-tools | 4.7.5 | GPL-2.0-or-later |
| nix-builder | Buildah, https://github.com/containers/buildah, with OpenPGP in Go and without btrfs | 1.43.1 | Apache-2.0, modules under BSD, MIT, ISC and MPL-2.0 |
| nix-builder | Go runtime, iana-etc | 1.26.7, 20251215 | BSD-3-Clause, MIT |
| nix-builder | libgit2 | 1.9.7 | GPL-2.0 with linking exception |
| nix-builder | lzo, lz4 | 2.10, 1.10.0 | GPL-2.0-or-later, BSD-2-Clause |
| nix-builder | libseccomp, editline, boehm-gc, hwloc, boost | | LGPL-2.1, BSD, Boehm-GC, BSD-3-Clause, BSL-1.0 |
| nix-builder | AWS C libraries, s2n-tls, oneTBB | | Apache-2.0 |
| nix-builder | libsodium, libblake3, libcpuid, lowdown | | ISC, Apache-2.0 or CC0, BSD, ISC |
| nix-builder | nixpkgs itself | revision above | MIT |
| antigravity | GitVane launcher only | 1.6.2 | Apache-2.0 |

## Licence texts and source archives

Every part of the image in the public package carries `licenses.tar.gz`: the
licence and notice files of the components listed here, taken from their
sources, with the texts of the Rust crates built into Codex and ripgrep and of
musl, which GitVane's guest programs link statically. `COMPONENTS` inside it
names the components. A missing text stops the publishing run.

The same package holds the artifact `sources`, file
`gitvane-guest-sources.tar` (about 0.8 GB): the exact source archives and
patches of the GPL and LGPL components and of Buildah with its modules, as the pinned nixpkgs revisions fetch
them by hash, both nixpkgs trees, GitVane's `nix/` recipe and the same licence
texts, and the sources of crates whose licence asks for them. It is what
`nix/guest-image-sources.nix` builds. `sources` is that of the newest image;
`sources-<commit>` keeps it for the image built from that commit.

```
oras pull ghcr.io/exploshot/gitvane-guest:sources
```

## Claude Code inside a guest

The launcher copies the program from a read-only disk to the guest's scratch
disk before it starts it. The copy belongs to the same guest user that runs the
agent, because the agent's task has no mount capability and only the base image
could give it a read-only mount. The copy is made afresh at every start and the
effect of changing it stays inside that guest.
