{ pkgs, pkgsUnstable, system, nixpkgsRevision }:

let
  lib = pkgs.lib;
  busybox = pkgs.busybox;
  git = pkgs.git;
  nodejs = pkgs.nodejs_22;
  python3 = pkgs.python3;
  claudeCode = pkgsUnstable.claude-code;
  codex = pkgsUnstable.codex;
  kernel = pkgs.linux.override {
    structuredExtraConfig = with lib.kernel; {
      DEVTMPFS = yes;
      EXT4_FS = yes;
      PCI = yes;
      PROC_FS = yes;
      SYSFS = yes;
      TMPFS = yes;
      VIRTIO = yes;
      VIRTIO_BLK = yes;
      VIRTIO_CONSOLE = yes;
      VIRTIO_MMIO = yes;
      VIRTIO_PCI = yes;
      VSOCKETS = yes;
      VIRTIO_VSOCKETS = yes;
    } // lib.optionalAttrs (system == "x86_64-linux") {
      PVH = yes;
    };
  };
  kernelImage =
    if system == "x86_64-linux" then "${kernel.dev}/vmlinux" else "${kernel}/Image";
  filesystemUuid = "8c564dfb-f19d-4ea1-9c39-72c95a2c1e2d";
  sourceDateEpoch = "1";
  runtimes = [
    { name = "busybox"; package = busybox; }
    { name = "git"; package = git; }
    { name = "nodejs"; package = nodejs; }
    { name = "python3"; package = python3; }
    { name = "claude-code"; package = claudeCode; }
    { name = "codex"; package = codex; }
  ];
  manifest = pkgs.writeText "guest-manifest.json" (builtins.toJSON {
    arch = system;
    kernel = {
      version = kernel.version;
      storePath = toString kernel;
    };
    nixpkgsRevision = nixpkgsRevision;
    packages = map (runtime: {
      inherit (runtime) name;
      version = runtime.package.version;
      storePath = toString runtime.package;
    }) runtimes;
  });
  closure = pkgs.buildPackages.closureInfo {
    rootPaths = map (runtime: runtime.package) runtimes;
  };
  init = pkgs.writeScript "gitvane-guest-init" ''
    #!${busybox}/bin/sh
    set -eu
    ${busybox}/bin/mount -o remount,ro /
    ${busybox}/bin/mount -t proc proc /proc
    ${busybox}/bin/mount -t sysfs sysfs /sys
    ${busybox}/bin/mount -t devtmpfs devtmpfs /dev
    ${busybox}/bin/mount -t tmpfs tmpfs /run
    ${busybox}/bin/mount -t tmpfs tmpfs /tmp
    ${busybox}/bin/mkdir -p /run/gitvane
    export HOME=/run/gitvane
    export PATH=/bin
    while [ ! -x /run/gitvane/vsock-relay ]; do
      ${busybox}/bin/sleep 1
    done
    exec /run/gitvane/vsock-relay
  '';
  rootfs = pkgs.stdenvNoCC.mkDerivation {
    pname = "gitvane-agent-rootfs";
    version = "1";
    dontUnpack = true;
    nativeBuildInputs = [ pkgs.e2fsprogs pkgs.fakeroot pkgs.libfaketime ];
    buildPhase = ''
      mkdir -p root/nix/store root/bin root/etc/gitvane root/proc root/sys root/dev root/run root/tmp
      LC_ALL=C sort ${closure}/store-paths | while IFS= read -r storePath; do
        cp -a "$storePath" root/nix/store/
      done
      cp ${manifest} root/etc/gitvane/guest-manifest.json
      cp ${init} root/init
      chmod 0555 root/init
      ln -s ${busybox}/bin/sh root/bin/sh
      ln -s ${git}/bin/git root/bin/git
      ln -s ${nodejs}/bin/node root/bin/node
      ln -s ${python3}/bin/python3 root/bin/python3
      ln -s ${claudeCode}/bin/claude root/bin/claude
      ln -s ${codex}/bin/codex root/bin/codex
      find root -exec touch -h -d @${sourceDateEpoch} {} +
      bytes=$(du -sb root | cut -f1)
      blocks=$(( (bytes * 2 + 134217728 + 4095) / 4096 ))
      inodes=$(find root | wc -l)
      inodes=$(( inodes * 2 + 4096 ))
      truncate -s "$((blocks * 4096))" rootfs.img
      export SOURCE_DATE_EPOCH=${sourceDateEpoch}
      export E2FSPROGS_FAKE_TIME=${sourceDateEpoch}
      faketime -f '1970-01-01 00:00:01' fakeroot mkfs.ext4 -F -q -b 4096 -m 0 \
        -N "$inodes" -L gitvane-root -U ${filesystemUuid} \
        -E hash_seed=${filesystemUuid},lazy_itable_init=0,lazy_journal_init=0 \
        -O '^has_journal,^metadata_csum_seed' -d root rootfs.img
    '';
    installPhase = ''
      cp rootfs.img "$out"
    '';
  };
in
pkgs.runCommand "gitvane-agent-guest-image-${system}" { } ''
  mkdir -p "$out"
  cp ${kernelImage} "$out/kernel"
  cp ${rootfs} "$out/rootfs.img"
  cp ${manifest} "$out/manifest.json"
''
