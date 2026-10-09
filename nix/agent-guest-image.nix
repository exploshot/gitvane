{ pkgs, pkgsUnstable, rustToolchain, system, nixpkgsRevision }:

let
  lib = pkgs.lib;
  busybox = pkgs.busybox.override {
    extraConfig = ''
      CONFIG_INIT y
      CONFIG_FEATURE_USE_INITTAB y
    '';
  };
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
  kernelCommonConfig = pkgs.writeText "gitvane-guest-kernel-common.config" ''
    CONFIG_64BIT=y
    CONFIG_PRINTK=y
    CONFIG_TTY=y
    CONFIG_UNIX98_PTYS=y
    CONFIG_BLK_DEV=y
    CONFIG_BLOCK=y
    CONFIG_EXT4_FS=y
    CONFIG_DEVTMPFS=y
    CONFIG_PROC_FS=y
    CONFIG_SYSFS=y
    CONFIG_SHMEM=y
    CONFIG_TMPFS=y
    CONFIG_FUSE_FS=y
    CONFIG_VIRTIO_FS=y
    CONFIG_PCI=y
    CONFIG_VIRTIO_MENU=y
    CONFIG_VIRTIO=y
    CONFIG_VIRTIO_BLK=y
    CONFIG_VIRTIO_CONSOLE=y
    CONFIG_VIRTIO_MMIO=y
    CONFIG_VIRTIO_PCI=y
    CONFIG_HW_RANDOM=y
    CONFIG_HW_RANDOM_VIRTIO=y
    CONFIG_VSOCKETS=y
    CONFIG_VIRTIO_VSOCKETS=y
    CONFIG_CGROUPS=y
    CONFIG_CGROUP_PIDS=y
    CONFIG_MEMCG=y
    CONFIG_BINFMT_ELF=y
    CONFIG_BINFMT_SCRIPT=y
    CONFIG_NET=y
    CONFIG_UNIX=y
    CONFIG_INET=y
    CONFIG_NETDEVICES=y
    CONFIG_FUTEX=y
    CONFIG_EPOLL=y
    CONFIG_EVENTFD=y
    CONFIG_TIMERFD=y
    CONFIG_SIGNALFD=y
    CONFIG_INOTIFY_USER=y
    CONFIG_MEMFD_CREATE=y
    CONFIG_FILE_LOCKING=y
    CONFIG_MULTIUSER=y
    CONFIG_POSIX_TIMERS=y
    # CONFIG_MODULES is not set
  '';
  kernelArchConfig = pkgs.writeText "gitvane-guest-kernel-arch.config" (
    if system == "x86_64-linux" then ''
      CONFIG_HYPERVISOR_GUEST=y
      CONFIG_PVH=y
      CONFIG_SERIAL_8250=y
      CONFIG_SERIAL_8250_CONSOLE=y
    '' else ''
      CONFIG_OF=y
      CONFIG_ARM_GIC=y
      CONFIG_ARM_GIC_V3=y
      CONFIG_ARM_PSCI_FW=y
      CONFIG_PCI_HOST_GENERIC=y
      CONFIG_SERIAL_AMBA_PL011=y
      CONFIG_SERIAL_AMBA_PL011_CONSOLE=y
    ''
  );
  kernelConfig = pkgs.stdenvNoCC.mkDerivation {
    name = "gitvane-guest-kernel.config";
    src = pkgs.linux.src;
    depsBuildBuild = [ pkgs.buildPackages.stdenv.cc pkgs.buildPackages.bison pkgs.buildPackages.flex ];
    postPatch = ''
      patchShebangs scripts/
    '';
    buildPhase = ''
      make ARCH=${pkgs.stdenv.hostPlatform.linuxArch} HOSTCC=${pkgs.buildPackages.stdenv.cc.targetPrefix}gcc allnoconfig
      for fragment in ${kernelCommonConfig} ${kernelArchConfig}; do
        while IFS= read -r option; do
          case "$option" in
            CONFIG_*=y)
              name="''${option#CONFIG_}"
              scripts/config --file .config --enable "''${name%=y}"
              ;;
          esac
        done < "$fragment"
      done
      scripts/config --file .config --disable MODULES
      make ARCH=${pkgs.stdenv.hostPlatform.linuxArch} HOSTCC=${pkgs.buildPackages.stdenv.cc.targetPrefix}gcc olddefconfig
      for fragment in ${kernelCommonConfig} ${kernelArchConfig}; do
        while IFS= read -r option; do
          case "$option" in
            CONFIG_*=y)
              if ! grep -Fqx "$option" .config; then
                name="''${option%%=*}"
                printf 'kernel config dropped %s; resolved entry: ' "$option" >&2
                grep -E "^$name=|^# $name is not set$" .config >&2 || printf 'absent\n' >&2
                exit 1
              fi
              ;;
          esac
        done < "$fragment"
      done
      if ! grep -Fqx '# CONFIG_MODULES is not set' .config; then
        printf 'kernel config did not disable CONFIG_MODULES\n' >&2
        exit 1
      fi
    '';
    installPhase = ''
      cp .config "$out"
    '';
  };
  kernelBase = pkgs.linuxManualConfig {
    inherit (pkgs.linux) version src modDirVersion;
    configfile = kernelConfig;
    config = { CONFIG_MODULES = "n"; };
  };
  kernel = kernelBase.overrideAttrs (previous: {
    postInstall = (previous.postInstall or "") + lib.optionalString (system == "x86_64-linux") ''
      cp vmlinux "$out/vmlinux"
    '';
  });
  kernelImage =
    if system == "x86_64-linux" then "${kernel}/vmlinux" else "${kernel}/Image";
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
    stage=devtmpfs
    trap 'status=$?; if [ "$status" -ne 0 ]; then printf "gitvane-init: failed at %s (exit %s)\n" "$stage" "$status" >&2; fi' EXIT
    ${busybox}/bin/mount -t devtmpfs devtmpfs /dev
    exec </dev/console >/dev/console 2>&1
    step() {
      stage="$1"
      printf 'gitvane-init: %s\n' "$stage"
    }
    step devtmpfs
    step proc
    ${busybox}/bin/mount -t proc proc /proc
    step root-read-only
    ${busybox}/bin/mount -o remount,ro /
    step sysfs
    ${busybox}/bin/mount -t sysfs sysfs /sys
    step cgroup
    ${busybox}/bin/mkdir -p /sys/fs/cgroup
    ${busybox}/bin/mount -t cgroup2 none /sys/fs/cgroup
    printf '+pids +memory' > /sys/fs/cgroup/cgroup.subtree_control
    step loopback
    ${busybox}/bin/ip link set lo up
    step scratch-format
    ${pkgs.e2fsprogs}/bin/mkfs.ext4 -F -q /dev/vdb
    step scratch-mount
    ${busybox}/bin/mount -t ext4 /dev/vdb /scratch
    step scratch-permissions
    ${busybox}/bin/chown ${toString previewUid}:${toString previewGid} /scratch
    ${busybox}/bin/chmod ${previewScratchMode} /scratch
    step run-tmpfs
    ${busybox}/bin/mount -t tmpfs tmpfs /run
    step tmp-tmpfs
    ${busybox}/bin/mount -t tmpfs tmpfs /tmp
    ${busybox}/bin/chmod ${temporaryMode} /tmp
    step runtime-directory
    ${busybox}/bin/mkdir -p /run/gitvane
    step worktree-virtiofs
    ${busybox}/bin/mount -t virtiofs gitvane-worktree /worktree
    export HOME=/run/gitvane
    export PATH=/bin
    step services
    exec ${busybox}/sbin/init
  '';
  startService = pkgs.writeScript "gitvane-start-service" ''
    #!${busybox}/bin/sh
    name="$1"
    shift
    exec >/dev/console 2>&1
    printf 'gitvane-service: %s start\n' "$name"
    "$@"
    status=$?
    if [ "$status" -eq 0 ]; then
      printf 'gitvane-service: %s exit %s\n' "$name" "$status"
    else
      printf 'gitvane-service: %s failure %s\n' "$name" "$status"
    fi
    exit "$status"
  '';
in
pkgs.stdenvNoCC.mkDerivation {
    pname = "gitvane-agent-guest-image";
    version = "1";
    dontUnpack = true;
    nativeBuildInputs = [ pkgs.e2fsprogs pkgs.fakeroot pkgs.gzip pkgs.libfaketime pkgs.proot pkgs.python3 ];
    buildPhase = ''
      export LC_ALL=C
      for option in CGROUPS CGROUP_PIDS MEMCG DEVTMPFS EXT4_FS FUSE_FS HW_RANDOM HW_RANDOM_VIRTIO PCI PROC_FS SYSFS TMPFS VIRTIO VIRTIO_BLK VIRTIO_CONSOLE VIRTIO_FS VIRTIO_MENU VIRTIO_MMIO VIRTIO_PCI VSOCKETS VIRTIO_VSOCKETS; do
        grep -qx "CONFIG_$option=y" ${kernel.configfile}
      done
      grep -qx '# CONFIG_MODULES is not set' ${kernel.configfile}
      ${lib.optionalString (system == "x86_64-linux") ''grep -qx "CONFIG_HYPERVISOR_GUEST=y" ${kernel.configfile}''}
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
      cp ${startService} root/etc/gitvane/start-service
      chmod 0555 root/etc/gitvane/start-service
      cat > root/etc/inittab <<'EOF'
::once:/etc/gitvane/start-service egress /bin/python3 /etc/gitvane/egress.py service
::once:/etc/gitvane/start-service task /bin/gitvane-task-service
::once:/etc/gitvane/start-service preview /bin/gitvane-preview-proxy
EOF
      test -x root${busybox}/sbin/init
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
      debugfs -R 'cat /etc/inittab' rootfs.img > extracted-inittab
      cmp root/etc/inittab extracted-inittab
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
