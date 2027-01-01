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
  guestCommandPath = "/bin:${lib.makeBinPath [ pkgs.coreutils busybox git ]}:/run/gitvane/layers/user/bin";
  nodejs = pkgs.nodejs-slim_22;
  python3 = pkgs.python3.buildEnv.override {
    extraLibs = [ pkgs.python3.pkgs.pip ];
    permitUserSite = true;
  };
  nix = pkgs.nix;
  squashfsTools = pkgs.squashfsTools;
  crun = (pkgs.crun.override { withLibkrun = false; }).overrideAttrs (previous: {
    buildInputs = [ pkgs.libcap pkgs.libseccomp pkgs.yajl ];
    configureFlags = [ "--disable-systemd" "--disable-criu" "--disable-bpf" ];
    env = removeAttrs previous.env [ "NIX_LDFLAGS" ];
    doCheck = false;
  });
  buildah = pkgs.buildah-unwrapped.overrideAttrs (previous: {
    buildInputs = [ pkgs.libseccomp ];
    env = (previous.env or { }) // {
      TAGS = "seccomp containers_image_openpgp exclude_graphdriver_btrfs";
    };
  });
  # Buildah insists on a netavark file even to unpack an image; it never runs it.
  noNetworkHelpers = pkgs.runCommand "gitvane-no-network-helpers" { } ''
    mkdir "$out"
    ln -s ${busybox}/bin/false "$out/netavark"
  '';
  containersConfig = pkgs.writeText "gitvane-containers.conf" ''
    [engine]
    helper_binaries_dir = ["${noNetworkHelpers}"]
  '';
  guestLayerBuildScript = pkgs.writeTextDir "guest-layer-build.py" (builtins.readFile ./guest-layer-build.py);
  guestLayerBuild = pkgs.writeShellScriptBin "gitvane-layer-build" ''
    export GITVANE_NIXPKGS_SOURCE=${pkgs.path}
    export GITVANE_NIXPKGS_REVISION=${nixpkgsRevision}
    export GITVANE_BUILDAH=${buildah}/bin/buildah
    export GITVANE_MKFS=${pkgs.e2fsprogs}/bin/mkfs.ext4
    export CONTAINERS_CONF=${containersConfig}
    export NIX_CONFIG="experimental-features = nix-command flakes
    sandbox = false
    build-users-group =
    substitute = true
    download-attempts = 5
    substituters = http://127.0.0.1:43175/package/cache.nixos.org"
    exec ${python3}/bin/python3 ${guestLayerBuildScript}/guest-layer-build.py "$@"
  '';
  previewUid = 1000;
  previewGid = 1000;
  previewScratchMode = "0700";
  temporaryMode = "1777";
  scratchDeviceUid = 65534;
  scratchDeviceGid = 65534;
  scratchDeviceMode = "0000";
  scratchMagicOffset = 1080;
  scratchMagicHex = "53ef";
  worktreeMountAttempts = 1200;
  worktreeMountRetryDelay = "0.1";
  codex = pkgsUnstable.codex;
  accountDiskContract = 1;
  keyedProgramsContract = 1;
  previewServicesContract = 2;
  accountHomes = [ "/run/gitvane/claude" "/run/gitvane/codex" "/run/gitvane/antigravity-home" ];
  antigravityHome = lib.last accountHomes;
  # Google's terms forbid shipping agy, the host supplies it
  antigravity = pkgs.writeScriptBin "agy" ''
    #!${busybox}/bin/sh
    set -e
    program=/nix/var/gitvane/antigravity
    empty=/run/gitvane/antigravity
    mkdir -p "$program" "$empty"
    cp /dev/vdi "$program/antigravity.$$"
    chmod 0500 "$program/antigravity.$$"
    mv -f "$program/antigravity.$$" "$program/antigravity"
    cd "$empty"
    exec "$program/antigravity" "$@"
  '';
  glibcLoader =
    if system == "x86_64-linux" then { directory = "lib64"; name = "ld-linux-x86-64.so.2"; }
    else { directory = "lib"; name = "ld-linux-aarch64.so.1"; };
  commandPackages = {
    antigravity = antigravity;
    bash = pkgs.bash;
    busybox = busybox;
    cc = cc;
    codex = codex;
    gitvane-egress = egressClient;
    git = git;
    gitvane-task-service = taskService;
    nodejs = nodejs;
    npm = nodejs.npm;
    nix = nix;
    mksquashfs = squashfsTools;
    gitvane-layer-build = guestLayerBuild;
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
    + "#define GUEST_COMMAND_PATH ${builtins.toJSON guestCommandPath}\n"
  );
  mcpRelay = pkgs.pkgsStatic.stdenv.mkDerivation {
    pname = "gitvane-mcp-relay";
    version = "1";
    dontUnpack = true;
    buildPhase = ''
      $CC -O2 -Wall -Wextra -Werror -static -include ${./guest-inbox.h} -include ${./guest-mcp-channel.h} ${./guest-mcp-relay.c} -o gitvane-mcp-relay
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
      $CC -O2 -Wall -Wextra -Werror -static -D_GNU_SOURCE -include ${commandHeader} -include ${./guest-input.h} -include ${./guest-inbox.h} -include ${./guest-mcp-channel.h} -include ${./guest-sha256.h} -include ${./guest-profile-control.h} -include ${./guest-shell.h} -include ${./guest-services.h} ${./guest-task-service.c} -o gitvane-task-service
      $CC -O2 -Wall -Wextra -Werror -static ${./guest-preview-proxy.c} -o gitvane-preview-proxy
    '';
    installPhase = ''
      mkdir -p "$out/bin"
      cp gitvane-task-service "$out/bin/"
      cp gitvane-preview-proxy "$out/bin/"
    '';
  };
  egressCertificateConfig = pkgs.writeText "gitvane-egress-openssl.cnf" ''
    [req]
    distinguished_name = egress_name
    [egress_name]
    [egress_ca]
    basicConstraints = critical,CA:TRUE,pathlen:0
    keyUsage = critical,keyCertSign
    subjectKeyIdentifier = hash
    [egress_leaf]
    basicConstraints = critical,CA:FALSE
    keyUsage = critical,digitalSignature
    extendedKeyUsage = serverAuth
    subjectAltName = IP:127.0.0.1
    subjectKeyIdentifier = hash
    authorityKeyIdentifier = keyid
    [egress_registry]
    basicConstraints = critical,CA:FALSE
    keyUsage = critical,digitalSignature
    extendedKeyUsage = serverAuth
    subjectKeyIdentifier = hash
    authorityKeyIdentifier = keyid
  '';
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
    CONFIG_ADVISE_SYSCALLS=y
    CONFIG_MISC_FILESYSTEMS=y
    CONFIG_SQUASHFS=y
    CONFIG_SQUASHFS_XZ=y
    CONFIG_SQUASHFS_ZSTD=y
    CONFIG_OVERLAY_FS=y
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
    CONFIG_NAMESPACES=y
    CONFIG_USER_NS=y
    CONFIG_PID_NS=y
    CONFIG_UTS_NS=y
    CONFIG_NET_NS=y
    CONFIG_SYSVIPC=y
    CONFIG_POSIX_MQUEUE=y
    CONFIG_IPC_NS=y
    CONFIG_SECCOMP=y
    CONFIG_SECCOMP_FILTER=y
    CONFIG_IKCONFIG=y
    CONFIG_BINFMT_ELF=y
    CONFIG_BINFMT_SCRIPT=y
    CONFIG_NET=y
    CONFIG_UNIX=y
    CONFIG_INET=y
    CONFIG_NETDEVICES=y
    CONFIG_NET_CORE=y
    CONFIG_VETH=y
    CONFIG_BRIDGE=y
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
      CONFIG_PARAVIRT=y
      CONFIG_KVM_GUEST=y
      CONFIG_PVH=y
      CONFIG_ACPI=y
      CONFIG_HOTPLUG_PCI=y
      CONFIG_HOTPLUG_PCI_ACPI=y
      CONFIG_PCI_MSI=y
      CONFIG_SMP=y
      CONFIG_SERIAL_8250=y
      CONFIG_SERIAL_8250_CONSOLE=y
    '' else ''
      CONFIG_OF=y
      CONFIG_ARM_GIC=y
      CONFIG_ARM_GIC_V3=y
      CONFIG_ARM_GIC_V3_ITS=y
      CONFIG_ARM_PSCI_FW=y
      CONFIG_PCI_MSI=y
      CONFIG_SMP=y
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
    config = { CONFIG_MODULES = "n"; CONFIG_NAMESPACES = "y"; CONFIG_IKCONFIG = "y"; };
  };
  kernel = kernelBase.overrideAttrs (previous: {
    postInstall = (previous.postInstall or "") + lib.optionalString (system == "x86_64-linux") ''
      cp vmlinux "$out/vmlinux"
    '';
  });
  kernelImage =
    if system == "x86_64-linux" then "${kernel}/vmlinux" else "${kernel}/Image";
  sourceDateEpoch = "1";
  baseRuntimes = [
    { name = "bash"; package = pkgs.bash; }
    { name = "busybox"; package = busybox; }
    { name = "coreutils"; package = pkgs.coreutils; }
    { name = "e2fsprogs"; package = pkgs.e2fsprogs; }
    { name = "git"; package = git; }
    { name = "openssl"; package = pkgs.openssl; }
    { name = "nodejs"; package = nodejs; }
    { name = "npm"; package = nodejs.npm; }
    { name = "python3"; package = python3; version = pkgs.python3.version; }
    { name = "gitvane-mcp-relay"; package = mcpRelay; }
    { name = "gitvane-task-service"; package = taskService; }
    { name = "gitvane-egress"; package = egressClient; version = "1"; }
    { name = "crun"; package = crun; }
  ];
  layerRuntimes = [
    { name = "codex"; package = codex; device = "/dev/vdc"; }
    { name = "claude-code"; device = "/dev/vdd"; }
    { name = "rust-toolchain"; package = rustToolchain; extraPackages = [ cc ]; device = "/dev/vde"; }
    { name = "nix-builder"; package = nix; extraPackages = [ squashfsTools guestLayerBuild pkgs.path ]; device = "/dev/vdf"; }
    { name = "antigravity"; package = antigravity; version = "1.6.2"; device = "/dev/vdh"; }
  ];
  # Anthropic's program may not be passed on, the host supplies it
  packagedLayers = builtins.filter (runtime: runtime ? package) layerRuntimes;
  baseManifest = pkgs.writeText "guest-base-manifest.json" (builtins.toJSON {
    arch = system;
    format = "squashfs";
    accountDisk = accountDiskContract;
    keyedPrograms = keyedProgramsContract;
    previewServices = previewServicesContract;
    kernel = {
      version = kernel.version;
      storePath = toString kernel;
    };
    nixpkgsRevision = nixpkgsRevision;
    packages = map (runtime: {
      inherit (runtime) name;
      version = runtime.version or runtime.package.version;
      storePath = toString runtime.package;
    }) baseRuntimes;
    layerDevices = map (runtime: {
      inherit (runtime) name device;
      mountPoint = "/run/gitvane/layers/${runtime.name}";
    }) layerRuntimes;
    userLayerDevice = {
      name = "user";
      device = "/dev/vdg";
      mountPoint = "/run/gitvane/layers/user";
    };
  });
  baseClosure = pkgs.buildPackages.closureInfo {
    rootPaths = map (runtime: runtime.package) baseRuntimes ++ [ init runtimeMount workspaceMount startService pkgs.cacert ];
  };
  layerClosures = map (runtime: {
    inherit (runtime) name;
    closure = pkgs.buildPackages.closureInfo {
      rootPaths = [ runtime.package ] ++ (runtime.extraPackages or [ ]);
    };
  }) packagedLayers;
  runtimeMount = pkgs.writeScript "gitvane-runtime-mount" ''
    #!${busybox}/bin/sh
    set -eu
    stage=scratch-detect
    trap 'status=$?; if [ "$status" -ne 0 ]; then printf "gitvane-runtime: failed at %s (exit %s)\n" "$stage" "$status" >&2; fi' EXIT
    step() { stage="$1"; printf 'gitvane-runtime: %s\n' "$stage"; }
    bind_store_path() {
      target=/nix/store/''${1##*/}
      [ ! -L "$target" ] || return 0
      # a used scratch disk keeps the empty mount points of its earlier boot
      if [ -d "$1" ]; then
        [ ! -e "$target" ] || { [ -d "$target" ] && [ -z "$(${busybox}/bin/ls -A "$target")" ]; } || return 0
        ${busybox}/bin/mkdir -p "$target"
      else
        [ ! -e "$target" ] || { [ -f "$target" ] && [ ! -s "$target" ]; } || return 0
        ${busybox}/bin/touch "$target"
      fi
      ${busybox}/bin/mount --bind "$1" "$target"
      ${busybox}/bin/mount -o "remount,bind,$2" "$target"
    }
    scratchMagic=$(${busybox}/bin/dd if=/dev/vdb bs=1 skip=${toString scratchMagicOffset} count=2 2>/dev/null | ${busybox}/bin/od -An -tx1 | ${busybox}/bin/tr -d '[:space:]')
    if [ "$scratchMagic" = "${scratchMagicHex}" ]; then
      step scratch-restore
    else
      step scratch-format
      ${pkgs.e2fsprogs}/bin/mkfs.ext4 -F -q /dev/vdb
      step scratch-sync
      ${busybox}/bin/sync
    fi
    step scratch-mount
    scratchDisk=/run/gitvane/scratch-disk
    ${busybox}/bin/mkdir -p "$scratchDisk"
    ${busybox}/bin/mount -t ext4 /dev/vdb "$scratchDisk"
    step scratch-owner
    # whoever owns the root of the disk could have replaced the store on it
    [ "$(${busybox}/bin/stat -c %u "$scratchDisk")" = 0 ]
    ${busybox}/bin/mkdir -p "$scratchDisk/scratch"
    ${busybox}/bin/mount --bind "$scratchDisk/scratch" /scratch
    step scratch-permissions
    ${busybox}/bin/chown ${toString scratchDeviceUid}:${toString scratchDeviceGid} /dev/vdb
    ${busybox}/bin/chmod ${scratchDeviceMode} /dev/vdb
    ${busybox}/bin/chown ${toString previewUid}:${toString previewGid} /scratch
    ${busybox}/bin/chmod ${previewScratchMode} /scratch
    step store-directories
    ${busybox}/bin/mkdir -p /run/gitvane/base-store "$scratchDisk/store-upper" "$scratchDisk/store-work" "$scratchDisk/nix-var"
    step store-var-bind
    ${busybox}/bin/mount --bind "$scratchDisk/nix-var" /nix/var
    step store-base-bind
    ${busybox}/bin/mount --bind /nix/store /run/gitvane/base-store
    step store-overlay
    ${busybox}/bin/mount -t overlay overlay -o "lowerdir=/run/gitvane/base-store,upperdir=$scratchDisk/store-upper,workdir=$scratchDisk/store-work" /nix/store
    step scratch-hide
    ${busybox}/bin/umount "$scratchDisk"
    step optional-layers
    ${lib.concatMapStringsSep "\n    " (runtime: ''
      if [ -b ${runtime.device} ]; then
        mountPoint=/run/gitvane/layers/${runtime.name}
        ${busybox}/bin/mkdir -p "$mountPoint"
        ${busybox}/bin/mount -t squashfs -o ro ${runtime.device} "$mountPoint"
        for storePath in "$mountPoint"/nix/store/*; do
          [ -e "$storePath" ] || continue
          bind_store_path "$storePath" ro
        done
      fi
    '') layerRuntimes}
    step user-layer
    if [ -b /dev/vdg ]; then
      userMount=/run/gitvane/layers/user
      ${busybox}/bin/mkdir -p "$userMount"
      ${busybox}/bin/mount -t squashfs -o ro,nosuid,nodev /dev/vdg "$userMount"
      for storePath in "$userMount"/nix/store/*; do
        [ -d "$storePath" ] || [ -f "$storePath" ] || continue
        [ ! -L "$storePath" ] || continue
        bind_store_path "$storePath" ro,nosuid,nodev
      done
    fi
    step account
    ${busybox}/bin/mkdir -p ${antigravityHome}
    ${busybox}/bin/chmod 0700 ${antigravityHome}
    if [ -b /dev/vdj ]; then
      for home in ${lib.concatStringsSep " " accountHomes}; do
        ${busybox}/bin/mkdir -p "$home"
        ${busybox}/bin/chmod 0700 "$home"
      done
      accountMagic=$(${busybox}/bin/dd if=/dev/vdj bs=1 skip=${toString scratchMagicOffset} count=2 2>/dev/null | ${busybox}/bin/od -An -tx1 | ${busybox}/bin/tr -d '[:space:]')
      if [ "$accountMagic" != "${scratchMagicHex}" ]; then
        ${pkgs.e2fsprogs}/bin/mkfs.ext4 -F -q /dev/vdj
        ${busybox}/bin/sync
      fi
      ${busybox}/bin/chown ${toString scratchDeviceUid}:${toString scratchDeviceGid} /dev/vdj
      ${busybox}/bin/chmod ${scratchDeviceMode} /dev/vdj
    fi
    step store-registration
    if [ -x /bin/nix-store ]; then
      ${busybox}/bin/mkdir -p /nix/var/nix
      /bin/nix-store --load-db < /etc/gitvane/store-registration
      ${lib.concatMapStringsSep "\n      " (runtime: ''
        if [ -f /run/gitvane/layers/${runtime.name}/etc/gitvane/store-registration ]; then
          /bin/nix-store --load-db < /run/gitvane/layers/${runtime.name}/etc/gitvane/store-registration
        fi
      '') layerRuntimes}
    fi
    step ready
    ${busybox}/bin/touch /run/gitvane/runtime-ready
  '';
  workspaceMount = pkgs.writeScript "gitvane-workspace-mount" ''
    #!${busybox}/bin/sh
    set -eu
    export PATH=${busybox}/bin
    source=/scratch/preview-source
    upper=/scratch/preview-upper
    work=/scratch/preview-work
    rm -rf "$source" "$work"
    for directory in "$source" "$upper" "$work"; do
      [ ! -L "$directory" ]
      mkdir -p "$directory"
    done
    cp -a /worktree/. "$source"
    # services run as other users and read mounted files
    chmod -R go+rX "$source"
    chown -R ${toString previewUid}:${toString previewGid} "$source"
    chown ${toString previewUid}:${toString previewGid} "$upper"
    # a restored state must not hide what this revision ships
    ( cd "$upper"
      find . ! -type d -exec sh -c \
      'for path; do if [ -e "$0/$path" ] || [ -L "$0/$path" ]; then rm -f "$path"; fi; done' \
      "$source" {} +
      find . -depth -type d -exec sh -c \
      'for path; do if [ -d "$0/$path" ] && [ ! -L "$0/$path" ]; then
         setfattr -n trusted.overlay.opaque -v n "$path"
       elif [ -e "$0/$path" ] || [ -L "$0/$path" ]; then rm -rf "$path"; fi; done' \
      "$source" {} + )
    mkdir -p /run/gitvane/workspace
    mount -t overlay overlay -o nosuid,nodev,lowerdir="$source",upperdir="$upper",workdir="$work" /run/gitvane/workspace
    touch /run/gitvane/workspace-ready
  '';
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
    step devpts
    ${busybox}/bin/mkdir -p /dev/pts
    ${busybox}/bin/mount -t devpts -o nosuid,noexec,mode=0620,ptmxmode=0666 devpts /dev/pts
    step loopback
    ${busybox}/bin/ip link set lo up
    step run-tmpfs
    ${busybox}/bin/mount -t tmpfs tmpfs /run
    step tmp-tmpfs
    ${busybox}/bin/mount -t tmpfs tmpfs /tmp
    ${busybox}/bin/chmod ${temporaryMode} /tmp
    step runtime-directory
    ${busybox}/bin/mkdir -p /run/gitvane
    step egress-certificate
    ${pkgs.openssl}/bin/openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -sha256 -nodes -batch \
      -config ${egressCertificateConfig} -extensions egress_ca \
      -keyout /run/gitvane/egress-ca-key.pem -out /run/gitvane/egress-ca.pem \
      -days 36500 -subj /CN=gitvane-egress-ca >/dev/null
    ${pkgs.openssl}/bin/openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -sha256 -nodes -batch \
      -config ${egressCertificateConfig} -extensions egress_leaf \
      -CA /run/gitvane/egress-ca.pem -CAkey /run/gitvane/egress-ca-key.pem \
      -keyout /run/gitvane/egress-key.pem -out /run/gitvane/egress-cert.pem \
      -days 36500 -subj /CN=gitvane-egress >/dev/null
    ${busybox}/bin/chmod 0400 /run/gitvane/egress-ca-key.pem /run/gitvane/egress-key.pem
    ${busybox}/bin/chmod 0444 /run/gitvane/egress-cert.pem /run/gitvane/egress-ca.pem
    step worktree-virtiofs
    printf 'gitvane-init: awaiting worktree virtiofs\n'
    attempt=0
    until ${busybox}/bin/mount -t virtiofs gitvane-worktree /worktree 2>/dev/null; do
      attempt=$((attempt + 1))
      if [ "$attempt" -ge ${toString worktreeMountAttempts} ]; then
        ${busybox}/bin/mount -t virtiofs gitvane-worktree /worktree && break
        exit 1
      fi
      ${busybox}/bin/sleep ${worktreeMountRetryDelay}
    done
    export HOME=/run/gitvane
    export PATH=/bin:/run/gitvane/layers/user/bin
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
  version = "2";
  dontUnpack = true;
  nativeBuildInputs = [ pkgs.squashfsTools pkgs.python3 pkgs.proot ];
  buildPhase = ''
    export LC_ALL=C
    for fragment in ${kernelCommonConfig} ${kernelArchConfig}; do
      while IFS= read -r option; do
        case "$option" in
          CONFIG_*=y|'# CONFIG_'*' is not set') grep -Fqx "$option" ${kernel.configfile} ;;
        esac
      done < "$fragment"
    done
    mkdir -p root/nix/store root/nix/var root/bin root/sbin root/etc/gitvane root/proc root/sys root/dev root/run root/tmp root/worktree root/scratch layers
    LC_ALL=C sort ${baseClosure}/store-paths | while IFS= read -r storePath; do
      cp -a --no-preserve=ownership "$storePath" root/nix/store/
    done
    test ! -e root${codex}
    test ! -e root${antigravity}
    test ! -e root${rustToolchain}
    test ! -e root${cc}
    test ! -e root${nix}
    test ! -e root${squashfsTools}
    test ! -e root${buildah}
    cp ${./guest-egress.py} root/etc/gitvane/egress.py
    cp ${./guest-services.py} root/etc/gitvane/services.py
    cp ${./guest-account-launch.py} root/etc/gitvane/account-launch.py
    chmod 0444 root/etc/gitvane/account-launch.py
    cp ${./guest-docker.py} root/bin/docker
    chmod 0555 root/bin/docker
    ln -s ${pkgs.openssl}/bin/openssl root/bin/openssl
    ln -s ${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt root/etc/gitvane/ca-bundle.crt
    cp ${./guest-conflict-bundle-reader.py} root/etc/gitvane/conflict-bundle-reader.py
    chmod 0444 root/etc/gitvane/conflict-bundle-reader.py
    cp ${baseClosure}/registration root/etc/gitvane/store-registration
    cp ${./egress-timeouts.json} root/etc/gitvane/egress-timeouts.json
    cp ${egressCertificateConfig} root/etc/gitvane/egress-openssl.cnf
    ln -s ${pkgs.openssl}/bin/openssl root/etc/gitvane/openssl
    cp ${init} root/init
    chmod 0555 root/init
    cp ${runtimeMount} root/etc/gitvane/runtime-mount
    chmod 0555 root/etc/gitvane/runtime-mount
    cp ${workspaceMount} root/etc/gitvane/workspace-mount
    chmod 0555 root/etc/gitvane/workspace-mount
    cp ${startService} root/etc/gitvane/start-service
    chmod 0555 root/etc/gitvane/start-service
    cat > root/etc/inittab <<'INITTAB'
::once:/etc/gitvane/start-service egress /bin/python3 /etc/gitvane/egress.py service
::once:/etc/gitvane/start-service task /bin/gitvane-task-service
::once:/etc/gitvane/start-service preview /bin/gitvane-preview-proxy
INITTAB
    references=$(grep -Eoh '/nix/store/[a-z0-9]{32}-[A-Za-z0-9+._?=-]+' root/init root/etc/gitvane/runtime-mount root/etc/gitvane/workspace-mount root/etc/gitvane/start-service root/etc/inittab | LC_ALL=C sort -u)
    referenceCount=$(printf '%s\n' "$references" | sed '/^$/d' | wc -l)
    if [ "$referenceCount" -lt 4 ]; then
      printf 'expected at least 4 guest script store references; found %s\n' "$referenceCount" >&2
      exit 1
    fi
    for storePath in $references; do
      if [ ! -e "root$storePath" ] || ! grep -Fqx "$storePath" ${baseClosure}/store-paths; then
        printf 'guest script store reference missing from base closure: %s\n' "$storePath" >&2
        exit 1
      fi
    done
    test -x root${busybox}/sbin/init
    ln -s /init root/sbin/init
    mkdir -p root/${glibcLoader.directory}
    test -x ${pkgs.glibc}/lib/${glibcLoader.name}
    grep -Fqx ${pkgs.glibc} ${baseClosure}/store-paths
    ln -s ${pkgs.glibc}/lib/${glibcLoader.name} root/${glibcLoader.directory}/${glibcLoader.name}
    ln -s ${busybox}/bin/chown root/bin/chown
    ln -s ${crun}/bin/crun root/bin/crun
    mkdir -p root/usr/bin
    ln -s ${busybox}/bin/env root/usr/bin/env
    printf '127.0.0.1 localhost\n' > root/etc/hosts
    printf 'root:x:0:0::/root:/bin/sh\n' > root/etc/passwd
    printf 'root:x:0:\n' > root/etc/group
    ${lib.concatMapStringsSep "\n    " (command:
      if command.layer == "base" then
        "ln -s ${commandPackages.${command.package}}/${command.target} root${command.path}"
      else
        "ln -s /run/gitvane/layers/${command.layer}${command.path} root${command.path}"
    ) guestCommands}
    ln -s ${mcpRelay}/bin/gitvane-mcp-relay root/bin/gitvane-mcp-relay
    ln -s ${taskService}/bin/gitvane-task-service root/bin/gitvane-task-service
    ln -s ${taskService}/bin/gitvane-preview-proxy root/bin/gitvane-preview-proxy
    ${lib.concatMapStringsSep "\n    " (runtime:
      let selected = builtins.head (builtins.filter (entry: entry.name == runtime.name) layerClosures);
      in ''
        mkdir -p layers/${runtime.name}/root/nix/store layers/${runtime.name}/root/bin layers/${runtime.name}/root/etc/gitvane
        cp ${selected.closure}/registration layers/${runtime.name}/root/etc/gitvane/store-registration
        LC_ALL=C sort ${selected.closure}/store-paths | while IFS= read -r storePath; do
          if [ ! -e "root/nix/store/''${storePath##*/}" ]; then
            cp -a --no-preserve=ownership "$storePath" layers/${runtime.name}/root/nix/store/
          fi
        done
        ${lib.concatMapStringsSep "\n        " (command:
          "ln -s ${commandPackages.${command.package}}/${command.target} layers/${runtime.name}/root${command.path}"
        ) (builtins.filter (command: command.layer == runtime.name) guestCommands)}
        find layers/${runtime.name}/root -exec touch -h -d @${sourceDateEpoch} {} +
        env -u SOURCE_DATE_EPOCH mksquashfs layers/${runtime.name}/root layers/${runtime.name}/layer.squashfs -noappend -comp xz -all-root -no-xattrs -all-time ${sourceDateEpoch} -mkfs-time ${sourceDateEpoch} -quiet
        python3 - '${runtime.name}' '${runtime.version or runtime.package.version}' '${runtime.device}' layers/${runtime.name} '${nixpkgsRevision}' '${toString runtime.package}' ${lib.concatMapStringsSep " " (package: "'${toString package}'") (runtime.extraPackages or [ ])} <<'PY' > layers/${runtime.name}/manifest.json
import hashlib
import json
import pathlib
import sys

name, version, device, directory, revision = sys.argv[1:6]
path = pathlib.Path(directory)
image = path / 'layer.squashfs'
with image.open('rb') as artifact:
    digest = hashlib.file_digest(artifact, 'sha256').hexdigest()
entries = {entry.lstat().st_ino: entry for entry in [path / 'root', *(path / 'root').rglob('*')]}.values()
uncompressed = sum(4096 if entry.is_dir() and not entry.is_symlink() else entry.lstat().st_size for entry in entries)
manifest = {'name': name, 'version': version, 'sha256': digest,
            'uncompressedBytes': uncompressed, 'shippedBytes': image.stat().st_size,
            'mountPoint': f'/run/gitvane/layers/{name}', 'device': device,
            'format': 'squashfs', 'packages': sys.argv[6:]}
if name == 'nix-builder':
    manifest['nixpkgsRevision'] = revision
print(json.dumps(manifest, sort_keys=True, separators=(',', ':')))
PY
      '') packagedLayers}
    python3 ${./guest-claude-layer.py} ${system} layers/claude-code ${sourceDateEpoch} ${../docs/guest-image-licenses.md}
    python3 - ${baseManifest} ${kernelImage} layers <<'PY' > guest-manifest.json
import hashlib
import json
import pathlib
import sys

manifest = json.loads(pathlib.Path(sys.argv[1]).read_text())
with pathlib.Path(sys.argv[2]).open('rb') as kernel_artifact:
    manifest['kernelSha256'] = hashlib.file_digest(kernel_artifact, 'sha256').hexdigest()
manifest['kernelBytes'] = pathlib.Path(sys.argv[2]).stat().st_size
manifest['layers'] = []
for path in sorted(pathlib.Path(sys.argv[3]).glob('*/manifest.json')):
    layer = json.loads(path.read_text())
    del layer['packages']
    manifest['layers'].append(layer)
print(json.dumps(manifest, sort_keys=True, separators=(',', ':')))
PY
    cp guest-manifest.json root/etc/gitvane/guest-manifest.json
    find root -exec touch -h -d @${sourceDateEpoch} {} +
    env -u SOURCE_DATE_EPOCH mksquashfs root rootfs.squashfs -noappend -comp xz -all-root -no-xattrs -all-time ${sourceDateEpoch} -mkfs-time ${sourceDateEpoch} -quiet
    unsquashfs -cat rootfs.squashfs etc/gitvane/guest-manifest.json > extracted-manifest.json
    cmp guest-manifest.json extracted-manifest.json
    unsquashfs -cat rootfs.squashfs etc/inittab > extracted-inittab
    cmp root/etc/inittab extracted-inittab
    mkdir -p smoke-root
    cp -a root/. smoke-root/
    mkdir -p smoke-root/run/gitvane/layers/codex smoke-root/run/gitvane/layers/claude-code smoke-root/run/gitvane/layers/rust-toolchain smoke-root/run/gitvane/layers/nix-builder smoke-root/run/gitvane/layers/antigravity
    for layer in layers/*/root/nix/store/*; do
      if [ -e "$layer" ] && [ ! -e "smoke-root/nix/store/''${layer##*/}" ]; then
        cp -a "$layer" smoke-root/nix/store/
      fi
    done
    ${busybox}/bin/sh ${./guest-lint-smoke.sh} '${guestCommandPath}' ${./tests/guest-path.sh}
    python3 - root rootfs.squashfs <<'PY' > size-report.json
import json
import pathlib
import subprocess
import sys

uncompressed = int(subprocess.check_output(['du', '-sb', sys.argv[1]]).split()[0])
shipped = pathlib.Path(sys.argv[2]).stat().st_size
print(json.dumps({'rootfsBytes': uncompressed, 'shippedBytes': shipped}, sort_keys=True))
PY
  '';
  installPhase = ''
    mkdir -p "$out/base" "$out/layers"
    cp ${kernelImage} "$out/base/kernel"
    cp ${kernel.configfile} "$out/base/kernel.config"
    cat ${kernelCommonConfig} ${kernelArchConfig} > "$out/base/kernel.required.config"
    python3 ${./verify-guest-kernel.py} "$out/base/kernel" "$out/base/kernel.config" "$out/base/kernel.required.config"
    cp rootfs.squashfs "$out/base/rootfs.squashfs"
    cp size-report.json "$out/base/size-report.json"
    for layer in layers/*; do
      mkdir -p "$out/$layer"
      cp "$layer/layer.squashfs" "$layer/manifest.json" "$out/$layer/"
    done
    python3 - "$out/base" guest-manifest.json size-report.json <<'PY'
import hashlib
import json
import pathlib
import sys

destination = pathlib.Path(sys.argv[1])
manifest = json.loads(pathlib.Path(sys.argv[2]).read_text())
report = json.loads(pathlib.Path(sys.argv[3]).read_text())
with (destination / 'rootfs.squashfs').open('rb') as artifact:
    manifest['rootfsSha256'] = hashlib.file_digest(artifact, 'sha256').hexdigest()
manifest['rootfsUncompressedBytes'] = report['rootfsBytes']
manifest['rootfsShippedBytes'] = report['shippedBytes']
(destination / 'manifest.json').write_text(json.dumps(manifest, sort_keys=True, separators=(',', ':')) + '\n')
PY
    python3 ${./verify-guest-kernel.py} "$out/base/kernel" "$out/base/kernel.config" "$out/base/kernel.required.config" "$out/base/manifest.json"
  '';
}
