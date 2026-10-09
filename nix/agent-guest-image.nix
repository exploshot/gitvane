{ pkgs, pkgsUnstable, rustToolchain, system, nixpkgsRevision }:

let
  lib = pkgs.lib;
  busybox = pkgs.busybox;
  cc = pkgs.stdenv.cc;
  git = pkgs.gitMinimal;
  nodejs = pkgs.nodejs_22;
  python3 = pkgs.python3;
  previewUid = 1000;
  previewGid = 1000;
  previewScratchMode = "0700";
  temporaryMode = "1777";
  claudeCode = pkgsUnstable.claude-code;
  codex = pkgsUnstable.codex;
  commandPackages = {
    busybox = busybox;
    claude-code = claudeCode;
    codex = codex;
    gitvane-egress = egressClient;
    git = git;
    gitvane-task-service = taskService;
    nodejs = nodejs;
    python3 = python3;
    rust-toolchain = rustToolchain;
  };
  guestCommands = builtins.fromJSON (builtins.readFile ./guest-commands.json);
  doorbellCommands = builtins.filter (command: command ? doorbell_prefix) guestCommands;
  doorbellCommand = if builtins.length doorbellCommands == 1 then builtins.head doorbellCommands else throw "expected one inbox doorbell command";
  commandHeader = pkgs.writeText "gitvane-guest-commands.h" (
    "static const char *const commands[] = { 0, "
    + lib.concatMapStringsSep ", " (command: builtins.toJSON command.path) guestCommands
    + " };\n#define INBOX_DOORBELL_PROGRAM ${builtins.toJSON doorbellCommand.path}\n#define INBOX_DOORBELL_COMMAND ${builtins.toJSON doorbellCommand.doorbell_prefix}\n#define PREVIEW_UID ${toString previewUid}\n#define PREVIEW_GID ${toString previewGid}\n#define PREVIEW_OWNER \"${toString previewUid}:${toString previewGid}\"\n"
  );
  mcpRelay = pkgs.pkgsStatic.stdenv.mkDerivation {
    pname = "gitvane-mcp-relay";
    version = "1";
    dontUnpack = true;
    buildPhase = ''
      $CC -O2 -Wall -Wextra -Werror -static -include ${./guest-inbox.h} ${./guest-mcp-relay.c} -o gitvane-mcp-relay
    '';
    installPhase = ''
      mkdir -p "$out/bin"
      cp gitvane-mcp-relay "$out/bin/"
    '';
  };
  taskService = pkgs.pkgsStatic.stdenv.mkDerivation {
    pname = "gitvane-task-service";
    version = "1";
    dontUnpack = true;
    buildPhase = ''
      $CC -O2 -Wall -Wextra -Werror -static -D_GNU_SOURCE -include ${commandHeader} -include ${./guest-input.h} -include ${./guest-inbox.h} -include ${./guest-sha256.h} -include ${./guest-profile-control.h} ${./guest-task-service.c} -o gitvane-task-service
      $CC -O2 -Wall -Wextra -Werror -static ${./guest-preview-proxy.c} -o gitvane-preview-proxy
    '';
    installPhase = ''
      mkdir -p "$out/bin"
      cp gitvane-task-service "$out/bin/"
      cp gitvane-preview-proxy "$out/bin/"
    '';
  };
  egressClient = pkgs.writeShellScriptBin "gitvane-egress" ''
    exec /bin/python3 /etc/gitvane/egress.py request "$@"
  '';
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
      FUSE_FS = yes;
      VIRTIO_FS = yes;
      VIRTIO_MMIO = yes;
      VIRTIO_PCI = yes;
      VSOCKETS = yes;
      VIRTIO_VSOCKETS = yes;
      CGROUPS = yes;
      CGROUP_PIDS = yes;
      MEMCG = yes;
    } // lib.optionalAttrs (system == "x86_64-linux") {
      PVH = yes;
    };
  };
  kernelImage =
    if system == "x86_64-linux" then "${kernel.dev}/vmlinux" else "${kernel}/Image";
  filesystemUuid = "8c564dfb-f19d-4ea1-9c39-72c95a2c1e2d";
  sourceDateEpoch = "1";
  filesystemBlockBytes = 4096;
  filesystemHeadroomBytes = 134217728;
  inodeHeadroom = 4096;
  runtimes = [
    { name = "busybox"; package = busybox; }
    { name = "cc"; package = cc; }
    { name = "e2fsprogs"; package = pkgs.e2fsprogs; }
    { name = "git"; package = git; }
    { name = "nodejs"; package = nodejs; }
    { name = "python3"; package = python3; }
    { name = "rust-toolchain"; package = rustToolchain; }
    { name = "claude-code"; package = claudeCode; }
    { name = "codex"; package = codex; }
    { name = "gitvane-mcp-relay"; package = mcpRelay; }
    { name = "gitvane-task-service"; package = taskService; }
    { name = "gitvane-egress"; package = egressClient; version = "1"; }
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
      version = runtime.version or runtime.package.version;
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
    ${busybox}/bin/mkdir -p /sys/fs/cgroup
    ${busybox}/bin/mount -t cgroup2 none /sys/fs/cgroup
    printf '+pids +memory' > /sys/fs/cgroup/cgroup.subtree_control
    ${busybox}/bin/mount -t devtmpfs devtmpfs /dev
    ${busybox}/bin/ip link set lo up
    ${pkgs.e2fsprogs}/bin/mkfs.ext4 -F -q /dev/vdb
    ${busybox}/bin/mount -t ext4 /dev/vdb /scratch
    ${busybox}/bin/chown ${toString previewUid}:${toString previewGid} /scratch
    ${busybox}/bin/chmod ${previewScratchMode} /scratch
    ${busybox}/bin/mount -t tmpfs tmpfs /run
    ${busybox}/bin/mount -t tmpfs tmpfs /tmp
    ${busybox}/bin/chmod ${temporaryMode} /tmp
    ${busybox}/bin/mkdir -p /run/gitvane
    ${busybox}/bin/mount -t virtiofs gitvane-worktree /worktree
    export HOME=/run/gitvane
    export PATH=/bin
    exec ${busybox}/bin/init
  '';
in
pkgs.stdenvNoCC.mkDerivation {
    pname = "gitvane-agent-guest-image";
    version = "1";
    dontUnpack = true;
    nativeBuildInputs = [ pkgs.e2fsprogs pkgs.fakeroot pkgs.gzip pkgs.libfaketime pkgs.proot pkgs.python3 ];
    buildPhase = ''
      export LC_ALL=C
      for option in CGROUPS CGROUP_PIDS MEMCG DEVTMPFS EXT4_FS FUSE_FS PCI PROC_FS SYSFS TMPFS VIRTIO VIRTIO_BLK VIRTIO_CONSOLE VIRTIO_FS VIRTIO_MMIO VIRTIO_PCI VSOCKETS VIRTIO_VSOCKETS; do
        grep -qx "CONFIG_$option=y" ${kernel.configfile}
      done
      ${lib.optionalString (system == "x86_64-linux") ''grep -qx "CONFIG_PVH=y" ${kernel.configfile}''}
      python3 - ${manifest} ${kernelImage} <<'PY' > guest-manifest.json
import hashlib
import json
import pathlib
import sys

manifest = json.loads(pathlib.Path(sys.argv[1]).read_text())
with pathlib.Path(sys.argv[2]).open('rb') as kernel_artifact:
    manifest['kernelSha256'] = hashlib.file_digest(kernel_artifact, 'sha256').hexdigest()
print(json.dumps(manifest, sort_keys=True, separators=(',', ':')))
PY
      mkdir -p root/nix/store root/bin root/sbin root/etc/gitvane root/proc root/sys root/dev root/run root/tmp root/worktree root/scratch
      LC_ALL=C sort ${closure}/store-paths | while IFS= read -r storePath; do
        cp -a --no-preserve=ownership "$storePath" root/nix/store/
      done
      cp guest-manifest.json root/etc/gitvane/guest-manifest.json
      cp ${./guest-egress.py} root/etc/gitvane/egress.py
      cp ${./egress-timeouts.json} root/etc/gitvane/egress-timeouts.json
      cp ${init} root/init
      chmod 0555 root/init
      printf '::once:/bin/python3 /etc/gitvane/egress.py service\n::once:/bin/gitvane-task-service\n::once:/bin/gitvane-preview-proxy\n' > root/etc/inittab
      ln -s /init root/sbin/init
      ln -s ${busybox}/bin/chown root/bin/chown
      ${lib.concatMapStringsSep "\n      " (command:
        "ln -s ${commandPackages.${command.package}}/${command.target} root${command.path}"
      ) guestCommands}
      ln -s ${mcpRelay}/bin/gitvane-mcp-relay root/bin/gitvane-mcp-relay
      ln -s ${taskService}/bin/gitvane-task-service root/bin/gitvane-task-service
      ln -s ${taskService}/bin/gitvane-preview-proxy root/bin/gitvane-preview-proxy
      ln -s ${rustToolchain}/bin/cargo-clippy root/bin/cargo-clippy
      ln -s ${rustToolchain}/bin/clippy-driver root/bin/clippy-driver
      ln -s ${rustToolchain}/bin/rustc root/bin/rustc
      ln -s ${cc}/bin/cc root/bin/cc
      find root -exec touch -h -d @${sourceDateEpoch} {} +
      bytes=$(du -sb root | cut -f1)
      blocks=$(( (bytes + ${toString filesystemHeadroomBytes} + ${toString (filesystemBlockBytes - 1)}) / ${toString filesystemBlockBytes} ))
      inodes=$(find root | wc -l)
      inodes=$(( inodes + ${toString inodeHeadroom} ))
      truncate -s "$((blocks * ${toString filesystemBlockBytes}))" rootfs.img
      export SOURCE_DATE_EPOCH=${sourceDateEpoch}
      export E2FSPROGS_FAKE_TIME=${sourceDateEpoch}
      faketime -f '1970-01-01 00:00:01' fakeroot sh -ec '
        chown -hR 0:0 root
        mkfs.ext4 -F -q -b ${toString filesystemBlockBytes} -m 0 \
          -N "$1" -L gitvane-root -U ${filesystemUuid} \
          -E hash_seed=${filesystemUuid},lazy_itable_init=0,lazy_journal_init=0 \
          -O "^has_journal,^metadata_csum_seed" -d root rootfs.img
        tune2fs -O read-only rootfs.img
      ' sh "$inodes"
      dumpe2fs -h rootfs.img 2>/dev/null | grep -E '^Filesystem features:' | grep -qw read-only
      debugfs -R 'cat /etc/gitvane/guest-manifest.json' rootfs.img > extracted-manifest.json
      cmp guest-manifest.json extracted-manifest.json
      ${busybox}/bin/sh ${./guest-lint-smoke.sh} rootfs.img
      gzip -n -9 -c rootfs.img > rootfs.img.gz
      python3 - "$(stat -c %s rootfs.img)" "$(stat -c %s rootfs.img.gz)" <<'PY' > size-report.json
import json
import sys

raw, shipped = map(int, sys.argv[1:])
print(json.dumps({'rootfsBytes': raw, 'shippedBytes': shipped}, sort_keys=True))
PY
    '';
    installPhase = ''
      mkdir -p "$out"
      cp ${kernelImage} "$out/kernel"
      cp rootfs.img.gz "$out/rootfs.img.gz"
      cp size-report.json "$out/size-report.json"
      python3 - "$out" guest-manifest.json rootfs.img <<'PY'
import hashlib
import json
import pathlib
import sys

destination = pathlib.Path(sys.argv[1])
manifest = json.loads(pathlib.Path(sys.argv[2]).read_text())
with pathlib.Path(sys.argv[3]).open('rb') as artifact:
    manifest['rootfsUncompressedSha256'] = hashlib.file_digest(artifact, 'sha256').hexdigest()
manifest['rootfsUncompressedBytes'] = pathlib.Path(sys.argv[3]).stat().st_size
with (destination / 'rootfs.img.gz').open('rb') as artifact:
    manifest['rootfsSha256'] = hashlib.file_digest(artifact, 'sha256').hexdigest()
(destination / 'manifest.json').write_text(json.dumps(manifest, sort_keys=True, separators=(',', ':')) + '\n')
PY
    '';
  }
