# Guest layer device contract

The base artifact contains `kernel`, `rootfs.squashfs`, `manifest.json`, and `size-report.json`. The kernel boots the SquashFS base directly from `/dev/vda`. `/dev/vdb` is the writable scratch disk.

Each optional artifact contains `layer.squashfs`, `manifest.json`, and `size-report.json`. The base manifest's `layerDevices` and `layers` entries define the device, mount point, version, SHA-256 digest, and byte sizes:

| Device | Layer | Guest mount point |
| --- | --- | --- |
| `/dev/vdc` | `codex` | `/run/gitvane/layers/codex` |
| `/dev/vdd` | `claude-code` | `/run/gitvane/layers/claude-code` |
| `/dev/vde` | `rust-toolchain` | `/run/gitvane/layers/rust-toolchain` |
| `/dev/vdf` | `nix-builder` | `/run/gitvane/layers/nix-builder` |
| `/dev/vdg` | user layer | `/run/gitvane/layers/user` |
| `/dev/vdh` | `antigravity` | `/run/gitvane/layers/antigravity` |
| `/dev/vdi` | Claude Code or Antigravity, raw file from the host | read by the launcher in the layer of that tool |
| `/dev/vdj` | account disk of one tool, writable ext4 | `/run/gitvane/claude`, `/run/gitvane/codex` or `/run/gitvane/antigravity-home`, in the task of that tool only |

The `claude-code` and `antigravity` layers hold only a launcher, because Anthropic and Google do not allow redistributing their programs. It copies the program from `/dev/vdi`, which the host supplies from the publisher's own download with a pinned hash, to the scratch disk and starts it unmodified. The base image links the glibc loader at its standard path so that it can start.

`/dev/vdj` exists only when a person signed the tool in inside the machine. `accountDisk` in the base manifest is the version of this contract. The disk is formatted at first boot, locked against every other user, and mounted by the task service only in the mount namespace of a `/bin/claude`, `/bin/codex` or `/bin/agy` task. That task starts through `account-launch.py`, which first deletes everything on the disk except the credential the tool wrote itself (`.credentials.json`, `auth.json`, Antigravity's token and its `-session` marker) and its session files, then sets the environment and starts the program. Without the disk, as with an API key, Claude Code and Codex start directly. Antigravity still starts through `account-launch.py`, which writes `modelProvider` to its settings when the task carries `GEMINI_API_KEY`; the value there is a placeholder, and `keyedPrograms` in the base manifest is the version of this contract.

The launcher points the program at the tunnel port of `gitvane-egress` and at the public certificate roots, so the program speaks TLS with its publisher itself. The guest passes each `CONNECT` on port 443 to the host, which admits only the exact hosts listed in `crates/providers/src/egress.rs`. GitVane sees the host name, not the content.

`claude auth login` and `codex login --device-auth` run in a pseudo-terminal. The launcher passes their text on without escape sequences and hands a pasted code to the program. It keeps the code nowhere and masks it in the output.

Codex starts commands for the model, so its launcher sets a permission profile that denies `auth.json` and `sessions`. The profile only reads unless the host sends `GITVANE_CODEX_FILES=write`; without it web search is off too. Before every run it has the installed Codex enforce the same profile on a throwaway folder and refuses the run when the sandboxed command reaches a marker there directly, through a link, `..` or `/proc`.

`/dev/vdb` is the scratch disk. Its root belongs to root and holds `store-upper`, `store-work` and `nix-var`, which back `/nix/store` and `/nix/var`, and the folder `scratch`, which is all that `/scratch` shows and the only part user 1000 owns. Init unmounts the root of the disk before the first task starts. A used disk whose root belongs to another user stops the boot at `scratch-owner`. The host keys every kept scratch disk by the digest of the base image, so a disk of an earlier image is never attached and its setup runs again.

The attachment contract requires the host to verify each digest and map each disk read-only. A trailing device may be absent. To keep later layers on their assigned devices, the host attaches the verified base SquashFS read-only in each missing earlier slot. Init mounts each present disk as SquashFS and exposes its `/nix/store` entries through the scratch-backed store overlay. Base command links point into the layer mount points; layer links point to package paths inside the mounted store. The base image contains no optional package store paths. A command supplied by an absent layer receives the task service's `UNA1` reply, which the host maps to `GuestLayerUnavailable`.

The base manifest lists `nix-builder` in `layerDevices` and declares `/dev/vdg` separately as `userLayerDevice`. A user layer is local, unverified, and excluded from the signed artifact set. The host checks its local digest before every attach. Init mounts it read-only with `nosuid,nodev`, exposes store entries only when no base or signed layer entry exists, and searches `/bin` before its command links.

## Services beside a preview

`previewServices` in the base manifest is the version of this contract. Nothing of it runs until the host asks.

`/bin/gitvane-layer-build --name NAME --nixpkgs-revision REVISION --images A,B` unpacks the OCI layouts `/worktree/images/A` and `/worktree/images/B` with Buildah into one `layer.squashfs` that holds `services/A/rootfs` and `services/B/rootfs`. The builder downloads nothing; the host supplies the layouts and checks their digests. Every owner is shifted by 100000, so no file belongs to a user of the guest. The host attaches the result as `/dev/vdg` in place of the user layer.

The host connects to the task port between two tasks and sends one frame: `GVS1` followed by the plan as JSON. The task service answers `BUS1` while a task or another set of services runs and `LCH1` when it cannot start. Otherwise it starts `/etc/gitvane/services.py` in the group `gitvane-services`, whose process and memory limits hold for all services together. One set of services runs per boot. The supervisor then sends JSON frames: `{"service","state"}` with `starting`, `running`, `ready`, `completed`, `restarting`, `failed` or `stopped`, and `{"service","log"}`. The frame `{"action":"stop"}` stops the services in reverse order, writes their data to disk and is answered with `{"state":"stopped"}`. A lost connection ends them at once.

Each service runs under crun with its own network, process, mount, IPC and host name spaces. Its users are mapped to 100000 and above, it gains no privileges, and it cannot open vsock connections, mount or create user namespaces. A bridge without a way out connects the services; published ports are relayed to `127.0.0.1` of the guest. Named volumes stay in `/scratch/services`, the other files of a container do not outlive its start.

A task with workspace flag 5 is a preview task on an overlay: `/run/gitvane/workspace` shows the shared files, copied afresh at every boot, below the changes kept in `/scratch/preview-upper`. `GITVANE_PREVIEW_DIRECTORY` names the folder the task starts in. Flag 1 keeps the copy in `/scratch`.

`/bin/gitvane-layer-build --name NAME --nixpkgs-revision REVISION --packages ATTR,ATTR` builds package attributes from the base-pinned nixpkgs source. `--flake-ref nixpkgs#ATTR` is accepted in place of `--packages`. The builder writes `layer.squashfs` and `manifest.json` to a private `/worktree` share supplied by the host. The manifest records its digest, byte sizes, package paths, and `nixpkgsRevision`; the layer remains unverified. The builder uses the guest's allowlisted cache proxy for `cache.nixos.org` and can fail when a cache object exceeds the egress response limit.
